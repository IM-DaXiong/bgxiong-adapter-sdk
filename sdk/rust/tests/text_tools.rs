use bgx_adapter_v2_sdk::text_tools::{reply, request, Wire};
use serde_json::json;

#[test]
fn prepare_and_invoke_share_body_and_result_identity() {
    let tool =
        json!({"name":"read","description":"look up a record","input_schema":{"type":"object"}});
    let mut turn = json!({"profile":"text-tools-v1","action":"prepare","system":"answer","tools":[tool],"maxTokens":1024,
        "messages":[{"role":"user","content":"read"},{"role":"assistant","reasoning_content":"why","content":[{"type":"tool_use","id":"a","name":"read","input":{"n":1}}]},
        {"role":"user","content":[{"type":"tool_result","tool_use_id":"a","content":[{"type":"text","text":"found"},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"QQ=="}}]}]}]});
    for wire in [Wire::OpenAi, Wire::Anthropic] {
        turn["action"] = json!("prepare");
        let body = request(wire, "test", &turn).unwrap();
        turn["action"] = json!("invoke");
        assert_eq!(
            request(wire, "test", &turn).unwrap().to_string(),
            body.to_string()
        );
        assert_eq!(body["max_tokens"], 1024);
        if wire == Wire::OpenAi {
            assert_eq!(body["messages"][2]["reasoning_content"], "why");
            assert_eq!(
                body["messages"][2]["tool_calls"][0]["function"]["arguments"],
                r#"{"n":1}"#
            );
            assert_eq!(body["messages"][3]["tool_call_id"], "a");
            assert_eq!(
                body["messages"][4]["content"][1]["image_url"]["url"],
                "data:image/png;base64,QQ=="
            );
        } else {
            assert_eq!(body["messages"][2], turn["messages"][2]);
        }
    }
}
#[test]
fn native_calls_preserve_order_usage_and_truncation() {
    let mut raw = json!({"usage":{"prompt_tokens":42},"choices":[{"finish_reason":"tool_calls","message":{"reasoning_content":"why","content":null,"tool_calls":[
        {"id":"a","type":"function","function":{"name":"read","arguments":"{}"}},
        {"id":"b","type":"function","function":{"name":"read","arguments":"{"}}]}}]});
    let parsed = reply(Wire::OpenAi, &raw).unwrap();
    assert_eq!(parsed["content"][0]["id"], "a");
    assert_eq!(parsed["content"][1]["input"], "{");
    assert_eq!(parsed["reasoning_content"], "why");
    assert_eq!(parsed["usage"], raw["usage"]);
    raw["choices"][0]["finish_reason"] = json!("length");
    assert_eq!(reply(Wire::OpenAi, &raw).unwrap()["content"], json!([]));
    raw["choices"][0]["finish_reason"] = json!("content_filter");
    assert!(reply(Wire::OpenAi, &raw).is_err());
    let reply_body = json!({"content":[{"type":"thinking","signature":"signed","thinking":"why"},{"type":"text","text":"hello"}],"stop_reason":"end_turn"});
    assert_eq!(reply(Wire::Anthropic, &reply_body).unwrap(), reply_body);
}
#[test]
fn only_declared_media_blocks_can_be_read() {
    let image = json!({"type":"image","source":{"type":"media","mediaId":"allowed"}});
    let mut turn = json!({"messages":[{"role":"user","content":[image,{"type":"tool_result","tool_use_id":"a","content":[image]}]},
        {"role":"assistant","content":[{"type":"tool_use","name":"do","id":"a","input":{"image":image}}]}]});
    let mut reads = Vec::new();
    bgx_adapter_v2_sdk::text_tools::resolve_media(&mut turn, |kind, id| {
        assert_eq!(kind, "image");
        reads.push(id.to_owned());
        Ok(json!({"type":"base64","media_type":"image/png","data":"Zg=="}))
    })
    .unwrap();
    assert_eq!(reads, ["allowed", "allowed"]);
    assert_eq!(
        turn["messages"][0]["content"][1]["content"][0]["source"]["data"],
        "Zg=="
    );
    assert_eq!(turn["messages"][1]["content"][0]["input"]["image"], image);
}
#[test]
fn serialized_turn_keeps_extensions_inside_tool_arguments() {
    let inner = json!({"system":"","messages":[{"role":"user","content":"hi"}],"tools":[{"name":"read","description":"read","input_schema":{"type":"object","properties":{"nested":{"type":"array","items":{"type":"number"}}}}}]});
    let mut record =
        json!({"profile":"text-tools-v1","action":"measure","turnJson":inner.to_string()});
    let decoded = bgx_adapter_v2_sdk::text_tools::decode_turn(&record).unwrap();
    assert_eq!(
        request(Wire::OpenAi, "model", &decoded).unwrap()["tools"][0]["function"]["parameters"],
        inner["tools"][0]["input_schema"]
    );
    record["turnJson"] = json!(r#"{"action":"invoke"}"#);
    assert!(bgx_adapter_v2_sdk::text_tools::decode_turn(&record).is_err());
}
#[test]
fn leased_and_url_video_survive_tool_results() {
    let mut turn = json!({"profile":"text-tools-v1","action":"measure","system":"","tools":[],
        "messages":[{"role":"user","content":[{"type":"video","fps":2,"source":{"type":"url","url":"https://media.example/clip.mp4"}},
        {"type":"tool_result","tool_use_id":"c","content":[{"type":"video","source":{"type":"media","mediaId":"clip"}}]}]}]});
    bgx_adapter_v2_sdk::text_tools::resolve_media(&mut turn, |kind, id| {
        assert_eq!((kind, id), ("video", "clip"));
        Ok(json!({"type":"base64","media_type":"video/mp4","data":"AA=="}))
    })
    .unwrap();
    let open = request(Wire::OpenAi, "model", &turn).unwrap();
    assert_eq!(
        open["messages"][1]["content"][0]["video_url"]["url"],
        "https://media.example/clip.mp4"
    );
    assert_eq!(open["messages"][1]["content"][0]["fps"], 2);
    assert_eq!(
        open["messages"][1]["content"][2]["video_url"]["url"],
        "data:video/mp4;base64,AA=="
    );
    let anthropic = request(Wire::Anthropic, "model", &turn).unwrap();
    assert_eq!(
        anthropic["messages"][0]["content"][1]["content"][0]["source"]["media_type"],
        "video/mp4"
    );
}
