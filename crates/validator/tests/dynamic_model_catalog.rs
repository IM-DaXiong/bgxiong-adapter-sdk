use bgx_adapter_v2_sdk::{
    model_catalog_port_allowed, CapabilityContractV2, Invocation, OperationSubmitV2,
};
use bgx_adapter_v2_validator::{
    capabilities::{Binding, CapabilityRegistry},
    hash_bytes,
    model_catalog::{self, FEATURE, KIND},
    package::{verify_package, PackageContents, TrustContext, VerifiedPackage},
    validate_contract,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn make_package(with_feature: bool) -> VerifiedPackage {
    let mut manifest: Value =
        serde_json::from_str(include_str!("../../../examples/form-options/manifest.json")).unwrap();
    manifest["pluginId"] = json!("local.test.dynamic-text");
    manifest["requiredFeatures"] = if with_feature {
        json!([FEATURE])
    } else {
        json!([])
    };
    manifest["artifactSha256"] = json!(hash_bytes(b"component"));
    let bytes = serde_json::to_vec(&manifest).unwrap();
    let files = BTreeMap::from([
        ("manifest.json".into(), hash_bytes(&bytes)),
        ("adapter.wasm".into(), hash_bytes(b"component")),
    ]);
    let inventory = files
        .iter()
        .map(|(k, v)| format!("{v} {k}\n"))
        .collect::<String>();
    let contents = PackageContents {
        manifest_bytes: &bytes,
        hash_manifest_bytes: inventory.as_bytes(),
        signature: None,
        measured_file_hashes: &files,
    };
    let mut trust = TrustContext::default();
    if with_feature {
        assert!(verify_package(&contents, &trust).is_err());
        trust.supported_features.insert(FEATURE.into());
    }
    verify_package(&contents, &trust).unwrap()
}

fn dynamic_contract() -> (CapabilityContractV2, String) {
    let input_schema = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["messages"],
        "properties": {
            "messages": {
                "type": "array",
                "minItems": 1,
                "items": {
                    "type": "object",
                    "required": ["role", "content"],
                    "properties": {
                        "role": {"type": "string", "enum": ["system", "user", "assistant"]},
                        "content": {"type": "string"}
                    }
                }
            },
            "parameters": {
                "type": "object",
                "properties": {
                    "maxTokens": {"type": "integer", "minimum": 1, "maximum": 32768},
                    "thinking": {"type": "boolean"},
                    "effort": {"type": "string", "enum": ["low", "high", "max"]}
                }
            }
        }
    })
    .to_string();
    let config_schema = json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {}
    })
    .to_string();
    let output_schema = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["finishReason"],
        "properties": {
            "finishReason": {"type": "string"}
        }
    })
    .to_string();

    let in_digest = hash_bytes(input_schema.as_bytes());
    let cfg_digest = hash_bytes(config_schema.as_bytes());
    let out_digest = hash_bytes(output_schema.as_bytes());

    let raw = json!({
        "schemaVersion": 2,
        "localId": "dynamic-text",
        "capabilityKey": "text.generate",
        "transportSlot": "text",
        "modelSource": {
            "kind": "adapterProbe",
            "probeMethod": "GET",
            "probePath": "/engines",
            "credentialRef": null
        },
        "configurationSchema": {"id": "config", "digest": cfg_digest},
        "operations": [{
            "id": "local.test.dynamic-text/complete",
            "version": 1,
            "label": "Dynamic Text",
            "inputSchema": {"id": "input", "digest": in_digest},
            "outputSchema": {"id": "output", "digest": out_digest},
            "resumeSchema": null,
            "uiSchema": {
                "controls": [
                    {"fieldPointer": "/messages", "widget": "repeat", "label": "Messages", "description": "", "group": "Input"}
                ]
            },
            "mediaSlots": [],
            "outputSlots": [{"role": "answer", "kind": "text", "minCount": 1, "maxCount": 1}],
            "execution": {
                "mode": "synchronous",
                "streaming": false,
                "cancellation": "unsupported",
                "resumable": false,
                "remoteIdempotency": false
            }
        }],
        "schemas": [
            {"id": "input", "digest": in_digest, "schemaJson": input_schema},
            {"id": "config", "digest": cfg_digest, "schemaJson": config_schema},
            {"id": "output", "digest": out_digest, "schemaJson": output_schema}
        ]
    });
    (serde_json::from_value(raw).unwrap(), in_digest)
}

#[test]
fn dynamic_catalog_offline_refresh_probe_and_submit() {
    let package = make_package(true);
    let (contract, in_digest) = dynamic_contract();
    validate_contract(&contract).unwrap();

    // 1. Offline registration without snapshot yields 0 dynamic entries (valid install)
    let offline_binding = Binding::new("bind-1".into(), &package, 1, json!({})).unwrap();
    let mut catalog = CapabilityRegistry::default();
    let refs = catalog
        .register(&package, &offline_binding, &[contract.clone()])
        .unwrap();
    assert!(refs.is_empty());

    // 2. Probe request/result validation works with ZERO pre-selected modelId
    let probe_req = json!({
        "schemaVersion": 2,
        "kind": KIND,
        "capabilityKey": "text.generate",
        "operationId": "local.test.dynamic-text/complete",
        "operationVersion": 1,
        "inputSchemaDigest": in_digest,
        "configuration": {}
    });
    let (_, op, reg) = model_catalog::validate_probe_request(
        &[contract.clone()],
        &offline_binding,
        &package,
        &probe_req,
    )
    .unwrap();
    let probe_res = json!({
        "kind": KIND,
        "sourceRevision": "cat-rev-1",
        "sourceExpiresAt": "2026-12-11T15:00:00Z",
        "models": [
            {
                "id": "post-build-model-B",
                "displayName": "Post-Build Model B",
                "order": 1,
                "revision": "entry-1",
                "parameters": {
                    "/parameters/maxTokens": {"maximum": 4096},
                    "/parameters/effort": {"enum": ["low", "high"]}
                }
            }
        ]
    });
    let discovered = model_catalog::validate_probe_result(&op, &reg, &probe_res).unwrap();
    assert_eq!(discovered, vec!["post-build-model-B"]);

    // Reject duplicate IDs and invalid JSON pointers
    let dup_res = json!({
        "kind": KIND,
        "models": [
            {"id": "m1", "displayName": "A"},
            {"id": "m1", "displayName": "B"}
        ]
    });
    assert!(model_catalog::validate_probe_result(&op, &reg, &dup_res).is_err());

    let bad_ptr_res = json!({
        "kind": KIND,
        "models": [
            {"id": "m1", "displayName": "A", "parameters": {"/parameters/nonexistent": {"maximum": 1}}}
        ]
    });
    assert!(model_catalog::validate_probe_result(&op, &reg, &bad_ptr_res).is_err());

    // 3. Binding with validated snapshot registers the post-build model ID and validates submit!
    let snap = json!({
        "schemaVersion": 2,
        "bindingId": "bind-1",
        "bindingRevision": 2,
        "pluginId": package.identity().plugin_id,
        "pluginVersion": package.identity().version,
        "capabilityKey": "text.generate",
        "operationId": "local.test.dynamic-text/complete",
        "operationVersion": 1,
        "inputSchemaDigest": in_digest,
        "snapshotDigest": hash_bytes(b"snap-rev-2"),
        "expiresAt": "2026-12-11T15:05:00Z",
        "sourceRevision": "cat-rev-1",
        "models": probe_res["models"]
    });
    let live_binding = Binding::new("bind-1".into(), &package, 2, json!({}))
        .unwrap()
        .with_model_catalog_snapshot(Some(snap.clone()));
    let refs = catalog
        .refresh(&package, &live_binding, &[contract.clone()])
        .unwrap();
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].model_id, "post-build-model-B");

    let submit_payload = json!({
        "schemaVersion": 2,
        "capabilityKey": "text.generate",
        "modelId": "post-build-model-B",
        "operationId": "local.test.dynamic-text/complete",
        "operationVersion": 1,
        "inputSchemaDigest": in_digest,
        "input": {
            "messages": [{"role": "user", "content": "hello"}],
            "parameters": {"maxTokens": 1024, "thinking": true, "effort": "high"}
        },
        "configuration": {},
        "media": [],
        "uploads": []
    });
    let invocation: Invocation = serde_json::from_value(json!({
        "protocolVersion": 2,
        "operation": "submit",
        "profileId": "bind-1",
        "capabilitySlot": "text",
        "requestId": "req-dyn-1",
        "budgetMs": 10000,
        "payloadJson": submit_payload.to_string(),
        "bindingId": "bind-1",
        "negotiatedVersion": 2,
        "enabledFeatures": []
    }))
    .unwrap();
    let request: OperationSubmitV2 = serde_json::from_value(submit_payload).unwrap();
    catalog
        .validate_submission(&refs[0], &live_binding, &invocation, &request)
        .unwrap();

    // Cross-binding snapshot is rejected
    let wrong_binding = Binding::new("bind-other".into(), &package, 2, json!({}))
        .unwrap()
        .with_model_catalog_snapshot(Some(snap));
    assert!(catalog
        .refresh(&package, &wrong_binding, &[contract.clone()])
        .is_err());

    // Dynamic contract without negotiated feature is rejected
    let unnegotiated = make_package(false);
    let b_un = Binding::new("b2".into(), &unnegotiated, 1, json!({})).unwrap();
    assert!(catalog.register(&unnegotiated, &b_un, &[contract]).is_err());
}

#[test]
fn model_catalog_port_guard_restricts_to_bounded_get_or_log() {
    assert!(model_catalog_port_allowed(
        &json!({"method": "host-log.log", "args": {}})
    ));
    assert!(model_catalog_port_allowed(&json!({
        "method": "host-http.execute",
        "args": {"plan": {"method": "GET", "body": {"kind": "none"}, "sink": {"kind": "buffer", "maxBytes": 262144}}}
    })));
    // Over 256 KiB rejected
    assert!(!model_catalog_port_allowed(&json!({
        "method": "host-http.execute",
        "args": {"plan": {"method": "GET", "body": {"kind": "none"}, "sink": {"kind": "buffer", "maxBytes": 262145}}}
    })));
    // POST rejected
    assert!(!model_catalog_port_allowed(&json!({
        "method": "host-http.execute",
        "args": {"plan": {"method": "POST", "body": {"kind": "none"}, "sink": {"kind": "buffer", "maxBytes": 1024}}}
    })));
    // Checkpoint/state rejected
    assert!(!model_catalog_port_allowed(
        &json!({"method": "host-checkpoint.write", "args": {}})
    ));
}
