use super::*;
use alloc::vec;

#[derive(Default)]
struct Tool {
    id: String,
    name: String,
    arguments: String,
}

#[derive(Default)]
pub(super) struct Chat {
    model: Option<String>,
    id: Option<String>,
    answer: String,
    reasoning: String,
    tools: Vec<Tool>,
    usage: Value,
    reason: Option<String>,
    done: bool,
}

fn identity(target: &mut Option<String>, field: Option<&Value>) -> Result<(), HostError> {
    if let Some(field) = field.filter(|v| !v.is_null()) {
        let value = field.as_str().ok_or_else(invalid)?;
        if target.as_deref().is_some_and(|old| old != value) {
            return Err(invalid());
        }
        if target.is_none() {
            *target = Some(value.to_string());
        }
    }
    Ok(())
}

impl Chat {
    pub(super) fn event(&mut self, data: &str) -> Result<Option<String>, HostError> {
        if self.done {
            return Err(invalid());
        }
        if data == "[DONE]" {
            if self.reason.is_none() {
                return Err(invalid());
            }
            self.done = true;
            return Ok(None);
        }
        let v: Value = serde_json::from_str(data).map_err(|_| invalid())?;
        if !v["error"].is_null() {
            return Err(invalid());
        }
        identity(&mut self.id, v.get("id"))?;
        identity(&mut self.model, v.get("model"))?;
        if !v["usage"].is_null() {
            self.usage = v["usage"].clone();
        }
        let choices = v["choices"].as_array().ok_or_else(invalid)?;
        if choices.is_empty() && !v["usage"].is_null() {
            return Ok(None);
        }
        if choices.len() != 1 || self.reason.is_some() {
            return Err(invalid());
        }
        let choice = &choices[0];
        if choice["index"].as_u64() != Some(0) {
            return Err(invalid());
        }
        let d = &choice["delta"];
        if !d["role"].is_null() && d["role"] != "assistant" {
            return Err(invalid());
        }
        append(&mut self.answer, d.get("content"))?;
        append(&mut self.reasoning, d.get("reasoning_content"))?;
        if let Some(tools) = d.get("tool_calls").filter(|v| !v.is_null()) {
            for delta in tools.as_array().ok_or_else(invalid)? {
                let i = delta["index"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or_else(invalid)?;
                if i == self.tools.len() {
                    self.tools.push(Tool::default());
                }
                let tool = self.tools.get_mut(i).ok_or_else(invalid)?;
                if !delta["type"].is_null() && delta["type"] != "function" {
                    return Err(invalid());
                }
                append(&mut tool.id, delta.get("id"))?;
                append(&mut tool.name, delta["function"].get("name"))?;
                append(&mut tool.arguments, delta["function"].get("arguments"))?;
            }
        }
        identity(&mut self.reason, choice.get("finish_reason"))?;
        Ok(d["content"].as_str().map(ToString::to_string))
    }

    pub(super) fn finish(self) -> Result<Value, HostError> {
        if !self.done {
            return Err(invalid());
        }
        let mut message = json!({"role":"assistant","content":self.answer});
        if !self.reasoning.is_empty() {
            message["reasoning_content"] = json!(self.reasoning);
        }
        if !self.tools.is_empty() {
            let mut tools = vec![];
            for tool in self.tools {
                if tool.id.is_empty() || tool.name.is_empty() {
                    return Err(invalid());
                }
                tools.push(json!({"id":tool.id,"type":"function","function":{"name":tool.name,"arguments":tool.arguments}}));
            }
            message["tool_calls"] = Value::Array(tools);
        }
        Ok(json!({"model":self.model,"id":self.id,"usage":self.usage,
            "choices":[{"index":0,"finish_reason":self.reason,"message":message}]}))
    }
}
