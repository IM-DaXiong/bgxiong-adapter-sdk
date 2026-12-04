use super::*;

#[derive(Default)]
pub(super) struct Messages {
    message: Value,
    blocks: Vec<Value>,
    current: Option<Value>,
    field: String,
    signature: String,
    done: bool,
    stopping: bool,
}

impl Messages {
    pub(super) fn event(&mut self, data: &str) -> Result<Option<String>, HostError> {
        let v: Value = serde_json::from_str(data).map_err(|_| invalid())?;
        let kind = v["type"].as_str().ok_or_else(invalid)?;
        if kind == "ping" {
            return Ok(None);
        }
        if self.done {
            return Err(invalid());
        }
        if kind == "message_start" && self.message.is_null() {
            if !v["message"].is_object() {
                return Err(invalid());
            }
            self.message = v["message"].clone();
            return Ok(None);
        }
        if self.message.is_null() {
            return Err(invalid());
        }
        if kind.starts_with("content_block_")
            && (self.stopping || v["index"].as_u64() != Some(self.blocks.len() as u64))
        {
            return Err(invalid());
        }
        match kind {
            "content_block_start" if self.current.is_none() => {
                let block = &v["content_block"];
                let field = match block["type"].as_str() {
                    Some("text") => block["text"].as_str(),
                    Some("thinking") => block["thinking"].as_str(),
                    Some("tool_use" | "redacted_thinking") => Some(""),
                    _ => None,
                }
                .ok_or_else(invalid)?;
                self.field = field.into();
                self.signature = block["signature"].as_str().unwrap_or_default().into();
                self.current = Some(block.clone());
                if block["type"] == "text" && !field.is_empty() {
                    return Ok(Some(field.into()));
                }
            }
            "content_block_delta" => {
                let block = self.current.as_ref().ok_or_else(invalid)?;
                let delta = &v["delta"];
                let (target, key) = match (block["type"].as_str(), delta["type"].as_str()) {
                    (Some("text"), Some("text_delta")) => (&mut self.field, "text"),
                    (Some("thinking"), Some("thinking_delta")) => (&mut self.field, "thinking"),
                    (Some("thinking"), Some("signature_delta")) => {
                        (&mut self.signature, "signature")
                    }
                    (Some("tool_use"), Some("input_json_delta")) => {
                        (&mut self.field, "partial_json")
                    }
                    _ => return Err(invalid()),
                };
                let part = delta[key].as_str().ok_or_else(invalid)?;
                target.push_str(part);
                if key == "text" {
                    return Ok(Some(part.into()));
                }
            }
            "content_block_stop" => {
                let mut block = self.current.take().ok_or_else(invalid)?;
                match block["type"].as_str() {
                    Some("text") => block["text"] = json!(core::mem::take(&mut self.field)),
                    Some("thinking") => {
                        block["thinking"] = json!(core::mem::take(&mut self.field));
                        if !self.signature.is_empty() {
                            block["signature"] = json!(core::mem::take(&mut self.signature));
                        }
                    }
                    Some("tool_use") if !self.field.is_empty() => {
                        block["input"] =
                            serde_json::from_str(&self.field).map_err(|_| invalid())?;
                        self.field.clear();
                    }
                    _ => {}
                }
                self.blocks.push(block);
            }
            "message_delta" if self.current.is_none() && !self.stopping => {
                self.message["stop_reason"] = v["delta"]
                    .get("stop_reason")
                    .filter(|v| v.is_string())
                    .ok_or_else(invalid)?
                    .clone();
                self.message["stop_sequence"] = v["delta"]["stop_sequence"].clone();
                if let Some(usage) = v["usage"].as_object() {
                    for (k, value) in usage {
                        self.message["usage"][k] = value.clone();
                    }
                }
                self.stopping = true;
            }
            "message_stop" if self.stopping => self.done = true,
            _ => return Err(invalid()),
        }
        Ok(None)
    }
    pub(super) fn finish(mut self) -> Result<Value, HostError> {
        if !self.done {
            return Err(invalid());
        }
        self.message["content"] = Value::Array(self.blocks);
        Ok(self.message)
    }
}
