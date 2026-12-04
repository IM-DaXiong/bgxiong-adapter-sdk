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

fn media_url(block: &Value) -> Result<Value, String> {
    let source = &block["source"];
    let url = match string(source, "type")? {
        "url" => nonempty(source, "url")?.to_string(),
        "base64" => format!(
            "data:{};base64,{}",
            nonempty(source, "media_type")?,
            nonempty(source, "data")?
        ),
        _ => return Err("unsupported media source".into()),
    };
    let field = match string(block, "type")? {
        "image" => "image_url",
        "video" => "video_url",
        _ => return Err("unknown media kind".into()),
    };
    let mut part = json!({"type":field});
    part[field] = json!({"url":url});
    if field == "video_url" {
        if let Some(fps) = block.get("fps") {
            part["fps"] = fps.clone();
        }
    }
    Ok(part)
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
            ("user", "image" | "video") => parts.push(media_url(block)?),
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
                            kind @ ("image" | "video") => {
                                parts.push(json!({"type":"text","text":format!("{kind} from tool result {id}")}));
                                parts.push(media_url(part)?);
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
/// Resolve the declared media blocks only. Tool arguments are data and can contain
/// lookalike field names; those must never acquire media authority.
pub fn resolve_media(
    turn: &mut Value,
    mut read: impl FnMut(&str, &str) -> Result<Value, String>,
) -> Result<(), String> {
    fn resolve(
        block: &mut Value,
        read: &mut impl FnMut(&str, &str) -> Result<Value, String>,
    ) -> Result<(), String> {
        let kind = string(block, "type")?;
        if matches!(kind, "image" | "video") && block["source"]["type"] == "media" {
            let source = read(kind, nonempty(&block["source"], "mediaId")?)?;
            if source["type"] != "base64"
                || !nonempty(&source, "media_type")?
                    .split_once('/')
                    .is_some_and(|(prefix, subtype)| prefix == kind && !subtype.is_empty())
            {
                return Err("expected matching base64 content from declared media".into());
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
/// Decode the closed IPC record. Arbitrary tool parameter schemas stay in the
/// JSON document so existing v2 schema validators can install this operation.
pub fn decode_turn(record: &Value) -> Result<Value, String> {
    let fields = record.as_object().ok_or("expected agentTurn object")?;
    if fields.len() != 3
        || record["profile"] != "text-tools-v1"
        || !matches!(
            record["action"].as_str(),
            Some("prepare" | "measure" | "invoke")
        )
    {
        return Err("invalid text-tools-v1 record".into());
    }
    let mut turn: Value =
        serde_json::from_str(string(record, "turnJson")?).map_err(|_| "invalid turnJson")?;
    let payload = turn
        .as_object_mut()
        .ok_or("turnJson must encode an object")?;
    if !payload
        .keys()
        .all(|k| matches!(k.as_str(), "system" | "messages" | "tools" | "maxTokens"))
    {
        return Err("unexpected turnJson field".into());
    }
    payload.insert("profile".into(), record["profile"].clone());
    payload.insert("action".into(), record["action"].clone());
    Ok(turn)
}
