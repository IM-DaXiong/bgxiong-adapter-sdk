//! Shared, single-request SSE transport for text and tool turns.
use crate::{
    host::{self, HostError},
    text_tools::Wire,
    Host, Invocation,
};
use alloc::{
    string::{String, ToString},
    vec::Vec,
};
use serde_json::{json, Value};

mod chat;
mod messages;
#[cfg(test)]
mod tests;

pub fn configure(wire: Wire, body: &mut Value) {
    body["stream"] = json!(true);
    if wire == Wire::OpenAi {
        body["stream_options"] = json!({"include_usage":true});
    }
}

pub struct Reply {
    pub status: u64,
    pub headers: Value,
    pub body: Value,
}

fn invalid() -> HostError {
    host::invalid_wire("Incomplete or malformed upstream text stream")
}

fn append(target: &mut String, delta: Option<&Value>) -> Result<(), HostError> {
    if let Some(value) = delta.filter(|v| !v.is_null()) {
        target.push_str(value.as_str().ok_or_else(invalid)?);
    }
    Ok(())
}

#[derive(Default)]
struct Frames {
    line: Vec<u8>,
    data: String,
    cr: bool,
    first: bool,
}

impl Frames {
    fn push(
        &mut self,
        bytes: &[u8],
        limit: usize,
        mut frame: impl FnMut(&str) -> Result<(), HostError>,
    ) -> Result<(), HostError> {
        for &byte in bytes {
            if self.cr && byte == b'\n' {
                self.cr = false;
                continue;
            }
            self.cr = byte == b'\r';
            if byte != b'\r' && byte != b'\n' {
                if self.line.len() + self.data.len() >= limit {
                    return Err(invalid());
                }
                self.line.push(byte);
                continue;
            }
            let line = core::str::from_utf8(&self.line).map_err(|_| invalid())?;
            let line = if self.first {
                line
            } else {
                self.first = true;
                line.trim_start_matches('\u{feff}')
            };
            if line.is_empty() {
                if !self.data.is_empty() {
                    self.data.pop();
                    frame(&self.data)?;
                    self.data.clear();
                }
            } else {
                let (key, value) = line.split_once(':').unwrap_or((line, ""));
                if key == "data" {
                    self.data.push_str(value.strip_prefix(' ').unwrap_or(value));
                    self.data.push('\n');
                }
            }
            self.line.clear();
        }
        Ok(())
    }
}

enum Assembly {
    Chat(chat::Chat),
    Messages(messages::Messages),
}

impl Assembly {
    fn event(&mut self, data: &str) -> Result<Option<String>, HostError> {
        match self {
            Self::Chat(chat) => chat.event(data),
            Self::Messages(messages) => messages.event(data),
        }
    }
    fn finish(self) -> Result<Value, HostError> {
        match self {
            Self::Chat(chat) => chat.finish(),
            Self::Messages(messages) => messages.finish(),
        }
    }
}

/// Uses the caller's managed HTTP plan verbatim, including credentials, media and deadline.
pub fn receive(
    wire: Wire,
    host: &mut dyn Host,
    request: &Invocation,
    args: &Value,
) -> Result<Reply, HostError> {
    let limit = args
        .pointer("/plan/sink/maxBytes")
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|n| *n > 0)
        .ok_or_else(invalid)?;
    let opened: Value = host::call(host, "host-http-stream.open", args)?;
    let id = opened["streamId"].as_str().ok_or_else(invalid)?;
    let result = (|| {
        let status = opened["status"].as_u64().ok_or_else(invalid)?;
        let success = (200..300).contains(&status);
        let mut assembler = match wire {
            Wire::OpenAi => Assembly::Chat(Default::default()),
            Wire::Anthropic => Assembly::Messages(Default::default()),
        };
        let mut frames = Frames::default();
        let mut error_body = Vec::new();
        let mut sequence = 0u64;
        loop {
            let piece: Value = host::call(
                host,
                "host-http-stream.read",
                &json!({"streamId":id,"maxBytes":65536}),
            )?;
            let bytes: Vec<u8> =
                serde_json::from_value(piece["bytes"].clone()).map_err(|_| invalid())?;
            let eof = piece["eof"].as_bool().ok_or_else(invalid)?;
            if success {
                let mut answer = String::new();
                frames.push(&bytes, limit, |frame| {
                    if let Some(delta) = assembler.event(frame)? {
                        answer.push_str(&delta);
                    }
                    Ok(())
                })?;
                if !answer.is_empty() {
                    sequence += 1;
                    let _: Value = host::call(
                        host,
                        "host-stream.emit-event",
                        &json!({"event":{
                            "requestId": request.r#request_id, "sequence":sequence,"type":"text_delta",
                            "payload":{"channel":"answer","text":answer}
                        }}),
                    )?;
                }
            } else {
                if error_body.len().saturating_add(bytes.len()) > limit {
                    return Err(invalid());
                }
                error_body.extend(bytes);
            }
            if eof {
                break;
            }
        }
        let body = if success {
            if !frames.line.is_empty() || !frames.data.is_empty() {
                return Err(invalid());
            }
            assembler.finish()?
        } else {
            serde_json::from_slice(&error_body).unwrap_or(Value::Null)
        };
        Ok(Reply {
            status,
            headers: opened["headers"].clone(),
            body,
        })
    })();
    let closed: Result<Value, _> =
        host::call(host, "host-http-stream.close", &json!({"streamId":id}));
    let reply = result?;
    closed?;
    Ok(reply)
}
