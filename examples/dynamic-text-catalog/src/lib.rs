#![cfg_attr(target_arch = "wasm32", no_std)]
extern crate alloc;

use alloc::{format, string::String, vec::Vec};
use bgx_adapter_v2_sdk::{guest, host, Adapter, Host, Invocation, Response};
use serde_json::{json, Value};

fn http_get(host: &mut dyn Host, config: &Value, path: &str) -> Result<Value, &'static str> {
    let origin = config["endpointBaseUrl"].as_str().ok_or("INVALID_CONFIGURATION")?;
    let credential = config["credentialRef"].as_str().unwrap_or("author-key");
    let response: Value = host::call(
        host,
        "host-http.execute",
        &json!({
            "plan": {
                "method": "GET",
                "url": format!("{origin}{path}"),
                "headers": [],
                "generatedHeaders": [{"name":"Authorization","kind":"bearer","targetField":"Authorization"}],
                "body": {"kind":"none"},
                "sink": {"kind":"buffer","maxBytes": 262144},
                "timeoutMs": 15000
            },
            "credential": credential
        }),
    )
    .map_err(|_| "ACCEPTANCE_UNKNOWN")?;
    let status = response["status"].as_u64().ok_or("INVALID_RESPONSE")?;
    if !(200..300).contains(&status) {
        return Err("SERVICE_UNAVAILABLE");
    }
    let bytes: Vec<u8> =
        serde_json::from_value(response["payload"]["bytes"].clone()).map_err(|_| "INVALID_RESPONSE")?;
    serde_json::from_slice(&bytes).map_err(|_| "INVALID_RESPONSE")
}

fn probe_catalog(host: &mut dyn Host, config: &Value) -> Result<Value, &'static str> {
    // Author service uses /engines with different field names; map to standard catalog.
    let body = http_get(host, config, "/engines")?;
    let engines = body["engines"].as_array().ok_or("INVALID_RESPONSE")?;
    let mut models = Vec::new();
    for engine in engines {
        let id = engine["engine_id"].as_str().ok_or("INVALID_RESPONSE")?;
        let name = engine
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or(id);
        models.push(json!({
            "id": id,
            "displayName": name,
            "parameters": engine.get("params").cloned().unwrap_or(json!({}))
        }));
    }
    Ok(json!({
        "schemaVersion": 1,
        "kind": "model_catalog",
        "catalogRevision": body.get("rev").cloned().unwrap_or(json!("1")),
        "expiresAt": body.get("expire").cloned().unwrap_or(json!("9999-12-31T00:00:00Z")),
        "models": models
    }))
}

fn submit_reply(host: &mut dyn Host, request: &Invocation, payload: &Value) -> Result<Value, &'static str> {
    let model_id = payload["modelId"].as_str().ok_or("INVALID_INPUT")?;
    let config = &payload["configuration"];
    let origin = config["endpointBaseUrl"].as_str().ok_or("INVALID_CONFIGURATION")?;
    let credential = config["credentialRef"].as_str().unwrap_or("author-key");
    let input = payload.get("input").cloned().unwrap_or(json!({}));
    let body = json!({"engine": model_id, "prompt": input});
    let bytes = serde_json::to_vec(&body).map_err(|_| "INVALID_INPUT")?;
    let response: Value = host::call(
        host,
        "host-http.execute",
        &json!({
            "plan": {
                "method": "POST",
                "url": format!("{origin}/reply"),
                "headers": [{"name":"Content-Type","value":"application/json"}],
                "generatedHeaders": [{"name":"Authorization","kind":"bearer","targetField":"Authorization"}],
                "body": {"kind":"bytes","bytes": bytes},
                "sink": {"kind":"buffer","maxBytes": 1048576},
                "timeoutMs": 60000
            },
            "credential": credential
        }),
    )
    .map_err(|_| "ACCEPTANCE_UNKNOWN")?;
    let status = response["status"].as_u64().ok_or("INVALID_RESPONSE")?;
    if !(200..300).contains(&status) {
        return Err("SERVICE_UNAVAILABLE");
    }
    let raw: Vec<u8> =
        serde_json::from_value(response["payload"]["bytes"].clone()).map_err(|_| "INVALID_RESPONSE")?;
    let parsed: Value = serde_json::from_slice(&raw).map_err(|_| "INVALID_RESPONSE")?;
    let answer = parsed
        .get("text")
        .or_else(|| parsed.get("answer"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    Ok(json!({
        "kind": "completed",
        "answer": answer,
        "finishReason": "stop",
        "usage": null
    }))
}

fn invoke(request: &Invocation, host: &mut dyn Host) -> Result<Value, &'static str> {
    let op = serde_json::to_value(&request.r#operation).map_err(|_| "INVALID_INPUT")?;
    if op == "capabilities" {
        return serde_json::from_str(include_str!("capabilities.json")).map_err(|_| "INVALID_PACKAGE");
    }
    let payload: Value =
        serde_json::from_str(&request.r#payload_json).map_err(|_| "INVALID_INPUT")?;
    if op == "probe" {
        return match payload["kind"].as_str() {
            Some("model_catalog") => {
                let config = payload.get("configuration").cloned().unwrap_or(json!({}));
                probe_catalog(host, &config)
            }
            Some("package_validation") => Ok(json!({
                "packageValid": true,
                "connection": "not_checked",
                "authentication": "not_checked",
                "resources": "ready",
                "issues": []
            })),
            _ => Err("INVALID_INPUT"),
        };
    }
    if op == "submit" {
        return submit_reply(host, request, &payload);
    }
    Err("INVALID_INPUT")
}

struct Example;

impl Adapter for Example {
    fn invoke(request: Invocation, host: &mut dyn Host) -> Response {
        match invoke(&request, host) {
            Ok(data) => guest::completed_response(&request, &data).expect("bounded"),
            Err(code) => serde_json::from_value(json!({
                "protocolVersion": 2,
                "operation": request.r#operation,
                "error": {
                    "code": code,
                    "message": "dynamic-text-catalog example failed",
                    "retryable": false,
                    "vendorCode": null,
                    "vendorRequestId": null
                }
            }))
            .expect("error"),
        }
    }
}

bgx_adapter_v2_sdk::export_adapter!(Example);
