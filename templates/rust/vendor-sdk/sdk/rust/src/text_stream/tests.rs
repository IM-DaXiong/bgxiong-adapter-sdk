use super::*;
use alloc::vec;

#[test]
fn sse_arbitrary_bytes_bom_cr_and_multiline() {
    let input = "\u{feff}: hello\r\n\r\nevent: delta\rdata: 东\r\ndata: 西\n\n";
    for size in 1..=input.len() {
        let mut f = Frames::default();
        let mut records = Vec::new();
        for bytes in input.as_bytes().chunks(size) {
            f.push(bytes, 256, |s| {
                records.push(s.to_string());
                Ok(())
            })
            .unwrap();
        }
        assert_eq!(records, vec!["东\n西"]);
    }
}

#[test]
fn chat_after_finish_usage_and_tool_fragments() {
    let mut s = chat::Chat::default();
    let mut chunk = |delta: Value, reason: Value| {
        s.event(
            &json!({"id":"x","model":"m",
        "choices":[{"index":0,"delta":delta,"finish_reason":reason}]})
            .to_string(),
        )
        .unwrap()
    };
    assert_eq!(
        chunk(
            json!({"role":"assistant","reasoning_content":"秘密"}),
            Value::Null
        ),
        None
    );
    assert_eq!(chunk(json!({"content":"正文","tool_calls":[{"index":0,"id":"c","type":"function","function":{"name":"save","arguments":"{\"v\":"}}]}),Value::Null).as_deref(),Some("正文"));
    chunk(
        json!({"tool_calls":[{"index":0,"function":{"arguments":"2}"}}]}),
        json!("tool_calls"),
    );
    s.event(r#"{"choices":[],"usage":{"completion_tokens":20}}"#)
        .unwrap();
    s.event("[DONE]").unwrap();
    assert!(s.event("[DONE]").is_err());
    let r = s.finish().unwrap();
    assert_eq!(r["usage"]["completion_tokens"], 20);
    assert_eq!(
        r.pointer("/choices/0/message/tool_calls/0/function/arguments")
            .unwrap(),
        "{\"v\":2}"
    );
}
#[test]
fn messages_reasoning_only_and_missing_end() {
    let mut s = messages::Messages::default();
    assert!(s.event(r#"{"type":"message_stop"}"#).is_err());
    for event in [
        json!({"type":"message_start","message":{"id":"i","model":"m","usage":{"input_tokens":12}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"想"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"message_delta","delta":{"stop_reason":"max_tokens"},"usage":{"output_tokens":32768}}),
        json!({"type":"message_stop"}),
    ] {
        assert!(s.event(&event.to_string()).unwrap().is_none());
    }
    let v = s.finish().unwrap();
    assert_eq!(v["content"][0]["thinking"], "想");
    assert_eq!(v["usage"], json!({"input_tokens":12,"output_tokens":32768}));
    assert!(chat::Chat::default().finish().is_err());
    assert!(messages::Messages::default().finish().is_err());
}
