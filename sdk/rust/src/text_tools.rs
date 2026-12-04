//! Vendor-independent author helpers for the optional text-tools-v1 profile.
use alloc::{
    collections::BTreeSet,
    format,
    string::{String, ToString},
    vec::Vec,
};
use serde_json::{json, Value};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Wire {
    Anthropic,
    OpenAi,
}

fn string<'a>(value: &'a Value, key: &str) -> Result<&'a str, String> {
    value[key]
        .as_str()
        .ok_or_else(|| format!("expected string field {key}"))
}

fn nonempty<'a>(value: &'a Value, key: &str) -> Result<&'a str, String> {
    let text = string(value, key)?;
    if text.trim().is_empty() {
        return Err(format!("empty {key}"));
    }
    Ok(text)
}

fn rows<'a>(value: &'a Value, key: &str) -> Result<&'a Vec<Value>, String> {
    value[key]
        .as_array()
        .ok_or_else(|| format!("expected array field {key}"))
}

fn image_url(block: &Value) -> Result<Value, String> {
    let source = &block["source"];
    let url = match string(source, "type")? {
        "url" => nonempty(source, "url")?.to_string(),
        "base64" => format!(
            "data:{};base64,{}",
            nonempty(source, "media_type")?,
            nonempty(source, "data")?
        ),
        _ => return Err("unsupported image source".into()),
    };
    Ok(json!({"type":"image_url","image_url":{"url":url}}))
}

fn openai_messages(message: &Value, output: &mut Vec<Value>) -> Result<(), String> {
    let role = string(message, "role")?;
    if !matches!(role, "assistant" | "user") {
        return Err("unexpected history role".into());
    }
    if let Some(content) = message["content"].as_str() {
        let mut row = json!({"role":role,"content":content});
        if let Some(reasoning) = message["reasoning_content"].as_str() {
            row["reasoning_content"] = json!(reasoning);
        }
        output.push(row);
        return Ok(());
    }
    let mut parts = Vec::new();
    let mut calls = Vec::new();
    let mut reasoning = String::new();
    for block in rows(message, "content")? {
        match (role, string(block, "type")?) {
            (_, "text") => parts.push(json!({"type":"text","text":string(block,"text")?})),
            ("user", "image") => parts.push(image_url(block)?),
            ("assistant", "thinking") => reasoning.push_str(string(block, "thinking")?),
            ("assistant", "tool_use") => {
                let args = block.get("input").ok_or("missing tool input")?;
                calls.push(
                    json!({"id":nonempty(block,"id")?,"type":"function","function":{
                    "name":nonempty(block,"name")?,"arguments":args.to_string()}}),
                );
            }
            ("user", "tool_result") => {
                let id = nonempty(block, "tool_use_id")?;
                let mut text = Vec::new();
                if let Some(content) = block["content"].as_str() {
                    text.push(content);
                } else {
                    for part in rows(block, "content")? {
                        match string(part, "type")? {
                            "text" => text.push(string(part, "text")?),
                            "image" => {
                                parts.push(json!({"type":"text","text":format!("Image from tool result {id}")}));
                                parts.push(image_url(part)?);
                            }
                            _ => return Err("unsupported tool result block".into()),
                        }
                    }
                }
                let joined = text.join("\n");
                let content = if block["is_error"] == true {
                    json!({"is_error":true,"content":joined}).to_string()
                } else {
                    joined
                };
                output.push(json!({"role":"tool","tool_call_id":id,"content":content}));
            }
            _ => return Err("unsupported history block for selected protocol".into()),
        }
    }
    if role == "assistant" {
        let content = parts
            .iter()
            .map(|part| string(part, "text"))
            .collect::<Result<Vec<_>, _>>()?
            .join("");
        let mut row =
            json!({"role":role,"content":if content.is_empty(){Value::Null}else{json!(content)}});
        if !calls.is_empty() {
            row["tool_calls"] = json!(calls);
        }
        if let Some(text) = message["reasoning_content"].as_str() {
            row["reasoning_content"] = json!(text);
        } else if !reasoning.is_empty() {
            row["reasoning_content"] = json!(reasoning);
        }
        output.push(row);
    } else if !parts.is_empty() {
        output.push(json!({"role":role,"content":parts}));
    }
    Ok(())
}

/// Builds the body shared by measurement and execution. A package can subsequently
/// apply model-specific options before serializing it once.
pub fn request(wire: Wire, model: &str, turn: &Value) -> Result<Value, String> {
    if turn["profile"] != "text-tools-v1"
        || !matches!(
            turn["action"].as_str(),
            Some("prepare" | "invoke" | "measure")
        )
    {
        return Err("unsupported agent turn".into());
    }
    if model.trim().is_empty() {
        return Err("model required".into());
    }
    let system = string(turn, "system")?;
    let history = rows(turn, "messages")?;
    if history.is_empty() {
        return Err("empty history".into());
    }
    let mut tools = Vec::new();
    let mut names = BTreeSet::new();
    for spec in rows(turn, "tools")? {
        let name = nonempty(spec, "name")?;
        if !names.insert(name) || !spec["input_schema"].is_object() {
            return Err("invalid tool definition".into());
        }
        let description = string(spec, "description")?;
        tools.push(match wire {
            Wire::Anthropic => json!({"name":name,"description":description,"input_schema":spec["input_schema"]}),
            Wire::OpenAi => json!({"type":"function","function":{"name":name,"description":description,"parameters":spec["input_schema"]}}),
        });
    }
    let mut messages = Vec::new();
    let mut body = json!({"model":model,"stream":false});
    if wire == Wire::OpenAi && !system.is_empty() {
        messages.push(json!({"role":"system","content":system}));
    }
    for message in history {
        match wire {
            Wire::OpenAi => openai_messages(message, &mut messages)?,
            Wire::Anthropic => {
                let role = string(message, "role")?;
                if !matches!(role, "assistant" | "user")
                    || !(message["content"].is_string() || message["content"].is_array())
                {
                    return Err("invalid history message".into());
                }
                messages.push(json!({"role":role,"content":message["content"]}));
            }
        }
    }
    if wire == Wire::Anthropic && !system.is_empty() {
        body["system"] = json!(system);
    }
    body["messages"] = json!(messages);
    if !tools.is_empty() {
        body["tools"] = json!(tools);
        body["tool_choice"] = match wire {
            Wire::Anthropic => json!({"type":"auto"}),
            Wire::OpenAi => json!("auto"),
        };
    }
    if let Some(limit) = turn.get("maxTokens") {
        let n = limit
            .as_u64()
            .filter(|n| *n > 0)
            .ok_or("invalid maxTokens")?;
        body["max_tokens"] = json!(n);
    }
    Ok(body)
}

/// Only native tool-call fields are decoded. Prose remains prose.
pub fn reply(wire: Wire, raw: &Value) -> Result<Value, String> {
    if wire == Wire::Anthropic {
        rows(raw, "content")?;
        nonempty(raw, "stop_reason")?;
        return Ok(raw.clone());
    }
    let choices = rows(raw, "choices")?;
    if choices.len() != 1 {
        return Err("expected one completion choice".into());
    }
    let choice = &choices[0];
    let message = &choice["message"];
    if !message.is_object() {
        return Err("missing completion message".into());
    }
    let stop = match string(choice, "finish_reason")? {
        "tool_calls" => "tool_use",
        "stop" => "end_turn",
        "length" => "max_tokens",
        _ => return Err("completion ended without an accepted result".into()),
    };
    let mut blocks = Vec::new();
    if let Some(text) = message["content"].as_str() {
        if !text.is_empty() {
            blocks.push(json!({"type":"text","text":text}));
        }
    } else if !message["content"].is_null() {
        return Err("unsupported completion content".into());
    }
    // Incomplete arguments on a truncated turn cannot be dispatched.
    if stop != "max_tokens" {
        let mut ids = BTreeSet::new();
        if let Some(calls) = message.get("tool_calls").filter(|calls| !calls.is_null()) {
            for call in calls.as_array().ok_or("invalid tool_calls")? {
                if stop != "tool_use" || call["type"] != "function" {
                    return Err("unexpected tool call".into());
                }
                let id = nonempty(call, "id")?;
                if !ids.insert(id) {
                    return Err("duplicate tool call id".into());
                }
                let function = &call["function"];
                let encoded = string(function, "arguments")?;
                // Preserve malformed arguments as a string for host pre-execution rejection.
                let input: Value = serde_json::from_str(encoded).unwrap_or_else(|_| json!(encoded));
                blocks.push(json!({"type":"tool_use","id":id,"name":nonempty(function,"name")?,"input":input}));
            }
        }
        if stop == "tool_use" && ids.is_empty() {
            return Err("tool_calls finish missing calls".into());
        }
    }
    let mut turn = json!({"role":"assistant","content":blocks,"stop_reason":stop});
    if let Some(usage) = raw.get("usage") {
        turn["usage"] = usage.clone();
    }
    if let Some(reasoning) = message["reasoning_content"].as_str() {
        turn["reasoning_content"] = json!(reasoning);
    }
    Ok(turn)
}
// Resolve the declared image blocks only. Tool arguments are data and can contain
// lookalike field names; those must never acquire media authority.
pub fn resolve_images(
    turn: &mut Value,
    mut read: impl FnMut(&str) -> Result<Value, String>,
) -> Result<(), String> {
    fn resolve(
        block: &mut Value,
        read: &mut impl FnMut(&str) -> Result<Value, String>,
    ) -> Result<(), String> {
        if block["type"] == "image" && block["source"]["type"] == "media" {
            let source = read(nonempty(&block["source"], "mediaId")?)?;
            if source["type"] != "base64" || !nonempty(&source, "media_type")?.starts_with("image/")
            {
                return Err("expected base64 image from declared media".into());
            }
            nonempty(&source, "data")?;
            block["source"] = source;
        }
        Ok(())
    }
    let messages = turn["messages"].as_array_mut().ok_or("expected messages")?;
    for message in messages {
        for block in message["content"].as_array_mut().into_iter().flatten() {
            if block["type"] == "tool_result" {
                for part in block["content"].as_array_mut().into_iter().flatten() {
                    resolve(part, &mut read)?;
                }
            } else {
                resolve(block, &mut read)?;
            }
        }
    }
    Ok(())
}
