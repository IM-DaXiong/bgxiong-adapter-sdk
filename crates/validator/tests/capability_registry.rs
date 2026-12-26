use bgx_adapter_v2_sdk::{CapabilityContractV2, Invocation, OperationSubmitV2};
use bgx_adapter_v2_validator::{capabilities::*, hash_bytes, package::*};
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn package() -> VerifiedPackage {
    negotiated_package(false, false).unwrap()
}

fn preflight_package(feature: &str) -> VerifiedPackage {
    let manifest = json!({"schemaVersion":2,"pluginId":"local.catalog","displayName":"Catalog","version":"1.0.0",
        "protocolRange":{"min":2,"max":2},"requiredFeatures":[feature],"optionalFeatures":[],"language":"rust",
        "entry":"adapter.wasm","artifactSha256":hash_bytes(b"test"),"publisherId":null,"publisherKeyId":null,
        "requestedCapabilities":{"endpointPolicy":["userConfigurable"],"networkHosts":[],"allowPrivateNetwork":false,
        "auth":["none"],"mediaSlots":[],"stateBytes":0,"embeddedHeaders":[]},
        "limits":{"memoryBytes":65536,"fuel":1000,"wallMs":100,"outputBytes":256}});
    let bytes = serde_json::to_vec(&manifest).unwrap();
    let files = BTreeMap::from([
        ("manifest.json".into(), hash_bytes(&bytes)),
        ("adapter.wasm".into(), hash_bytes(b"test")),
    ]);
    let inventory = files
        .iter()
        .map(|(k, v)| format!("{v} {k}\n"))
        .collect::<String>();
    let mut trust = TrustContext::default();
    trust.supported_features.insert(feature.into());
    verify_package(
        &PackageContents {
            manifest_bytes: &bytes,
            hash_manifest_bytes: inventory.as_bytes(),
            signature: None,
            measured_file_hashes: &files,
        },
        &trust,
    )
    .unwrap()
}

#[test]
fn operation_preflight_binds_catalog_configuration_schema_and_media_summaries() {
    use bgx_adapter_v2_validator::operation_preflight::validate_request;
    let package = preflight_package("operation-preflight-v1");
    let configuration = json!({"endpointBaseUrl":"https://example.invalid"});
    let binding = Binding::new("preflight".into(), &package, 1, configuration.clone()).unwrap();
    let mut catalog = CapabilityRegistry::default();
    let contracts = contracts();
    let references = catalog.register(&package, &binding, &contracts).unwrap();
    let reference = references
        .iter()
        .find(|r| r.capability_key == "video.generate")
        .unwrap();
    let request = json!({"schemaVersion":2,"kind":"operation_preflight","environmentReady":false,"modelId":reference.model_id,
        "capabilityKey":reference.capability_key,"operationId":reference.operation_id,"operationVersion":reference.operation_version,
        "inputSchemaDigest":reference.input_schema_digest,"requestDigest":"a".repeat(64),
        "input":{"prompt":"Keep user text","strength":0.5},"configuration":configuration,"mediaMetadata":[]});
    validate_request(&catalog, reference, &binding, &package, &request).unwrap();
    let mut forged = request.clone();
    forged["environmentReady"] = json!(true);
    assert!(validate_request(&catalog, reference, &binding, &package, &forged).is_err());
    let stale = Binding::new("preflight".into(), &package, 2, configuration).unwrap();
    assert!(validate_request(&catalog, reference, &stale, &package, &request).is_err());
    let mut wrong = request.clone();
    wrong["inputSchemaDigest"] = json!("b".repeat(64));
    assert!(validate_request(&catalog, reference, &binding, &package, &wrong).is_err());
    let mut wrong = request.clone();
    wrong["input"]["unadvertised"] = json!(true);
    assert!(validate_request(&catalog, reference, &binding, &package, &wrong).is_err());
    let mut wrong = request.clone();
    wrong["configuration"] = json!({});
    assert!(validate_request(&catalog, reference, &binding, &package, &wrong).is_err());
    let mut wrong = request.clone();
    wrong["mediaMetadata"] = json!([
        {"mediaId":"unrelated","kind":"image","sha256":"c".repeat(64),"mime":"image/png"}]);
    assert!(validate_request(&catalog, reference, &binding, &package, &wrong).is_err());
}
fn negotiated_package(
    required: bool,
    supported: bool,
) -> Result<VerifiedPackage, bgx_adapter_v2_validator::ContractError> {
    negotiated_projection_package(
        if required {
            vec!["image-projection-v1"]
        } else {
            vec![]
        },
        vec![],
        supported,
    )
}
fn negotiated_projection_package(
    required: Vec<&str>,
    optional: Vec<&str>,
    supported: bool,
) -> Result<VerifiedPackage, bgx_adapter_v2_validator::ContractError> {
    let mut manifest = json!({"schemaVersion":2,"pluginId":"local.catalog","displayName":"Catalog","version":"1.0.0",
        "protocolRange":{"min":2,"max":2},"requiredFeatures":[],"optionalFeatures":[],"language":"rust",
        "entry":"adapter.wasm","artifactSha256":hash_bytes(b"test"),"publisherId":null,"publisherKeyId":null,
        "requestedCapabilities":{"endpointPolicy":["userConfigurable"],"networkHosts":[],"allowPrivateNetwork":false,
        "auth":["none"],"mediaSlots":[],"stateBytes":0,"embeddedHeaders":[]},
        "limits":{"memoryBytes":65536,"fuel":1000,"wallMs":100,"outputBytes":256}});
    manifest["requiredFeatures"] = json!(required);
    manifest["optionalFeatures"] = json!(optional);
    let bytes = serde_json::to_vec(&manifest).unwrap();
    let files = BTreeMap::from([
        ("manifest.json".into(), hash_bytes(&bytes)),
        ("adapter.wasm".into(), hash_bytes(b"test")),
    ]);
    let inventory = files
        .iter()
        .map(|(k, v)| format!("{v} {k}\n"))
        .collect::<String>();
    let mut trust = TrustContext::default();
    if supported {
        trust
            .supported_features
            .extend(["image-projection-v1".into(), "media-projection-v1".into()]);
    }
    verify_package(
        &PackageContents {
            manifest_bytes: &bytes,
            hash_manifest_bytes: inventory.as_bytes(),
            signature: None,
            measured_file_hashes: &files,
        },
        &trust,
    )
}

#[test]
fn media_projection_requires_unambiguous_host_negotiation_before_execution() {
    assert_eq!(
        negotiated_projection_package(vec!["media-projection-v1"], vec![], false)
            .err()
            .unwrap()
            .code,
        "UNSUPPORTED_FEATURE"
    );
    assert!(
        negotiated_projection_package(vec!["media-projection-v1"], vec![], true)
            .unwrap()
            .enabled_features()
            .contains("media-projection-v1")
    );
    assert_eq!(
        negotiated_projection_package(vec![], vec!["media-projection-v1"], true)
            .err()
            .unwrap()
            .code,
        "INVALID_PACKAGE"
    );
    assert_eq!(
        negotiated_projection_package(
            vec!["media-projection-v1", "image-projection-v1"],
            vec![],
            true
        )
        .err()
        .unwrap()
        .code,
        "INVALID_PACKAGE"
    );
    assert!(invocation_features(&std::collections::BTreeSet::from([
        "media-projection-v1".into()
    ]))
    .is_empty());
}

#[test]
fn image_projection_is_negotiated_before_execution_and_old_packages_still_load() {
    assert_eq!(
        negotiated_package(true, false).err().unwrap().code,
        "UNSUPPORTED_FEATURE"
    );
    assert!(negotiated_package(true, true)
        .unwrap()
        .enabled_features()
        .contains("image-projection-v1"));
    assert!(negotiated_package(false, true)
        .unwrap()
        .enabled_features()
        .is_empty());
    assert!(negotiated_package(false, false)
        .unwrap()
        .enabled_features()
        .is_empty());
    let semantic = std::collections::BTreeSet::from(["image-projection-v1".into()]);
    assert!(invocation_features(&semantic).is_empty());
    let both =
        std::collections::BTreeSet::from(["image-projection-v1".into(), "stream-events-v1".into()]);
    assert_eq!(
        invocation_features(&both),
        std::collections::BTreeSet::from(["stream-events-v1".into()])
    );
}
fn contracts() -> Vec<CapabilityContractV2> {
    let fixture: Value =
        serde_json::from_str(include_str!("../../../examples/capabilities.json")).unwrap();
    [
        "video.generate",
        "video.speech",
        "video.edit",
        "local.catalog/unseen",
    ]
    .iter()
    .enumerate()
    .map(|(index, key)| {
        let mut c = fixture["capabilities"][0].clone();
        c["localId"] = json!(format!("cap-{index}"));
        c["capabilityKey"] = json!(key);
        c["transportSlot"] = json!("generic");
        c["operations"][0]["id"] = json!(format!("local.catalog/op-{index}"));
        serde_json::from_value(c).unwrap()
    })
    .collect()
}

#[test]
fn multi_capability_generic_and_missing_media_are_discoverable() {
    let package = package();
    let configuration = json!({"endpointBaseUrl":"https://example.invalid"});
    let a = Binding::new("a".into(), &package, 1, configuration.clone()).unwrap();
    let b = Binding::new("b".into(), &package, 1, configuration).unwrap();
    let mut catalog = CapabilityRegistry::default();
    let contracts = contracts();
    let first = catalog.register(&package, &a, &contracts).unwrap();
    catalog.register(&package, &b, &contracts).unwrap();
    assert_eq!(catalog.list(None).len(), 8);
    for key in [
        "video.generate",
        "video.speech",
        "video.edit",
        "local.catalog/unseen",
    ] {
        let views = catalog.list(Some(key));
        assert_eq!(views.len(), 2);
        assert!(views.iter().all(|v| v.supported && !v.environment_ready));
        assert_ne!(
            views[0].reference.capability_id,
            views[1].reference.capability_id
        );
    }
    assert!(catalog.register(&package, &a, &contracts).is_err());
    assert_eq!(catalog.list(None).len(), 8);
    let good = json!({"packageValid":true,"connection":"ready","authentication":"ready","resources":"ready","issues":[]});
    catalog.set_readiness(&first[0], good).unwrap();
    assert_eq!(
        catalog
            .list(None)
            .iter()
            .filter(|v| v.environment_ready)
            .count(),
        1
    );
    catalog.remove_binding("a");
    assert_eq!(catalog.list(None).len(), 4);
}

#[test]
fn stale_bindings_and_changed_schema_are_rejected_at_submit() {
    let package = package();
    let binding = Binding::new(
        "a".into(),
        &package,
        1,
        json!({"endpointBaseUrl":"https://example.invalid"}),
    )
    .unwrap();
    let mut catalog = CapabilityRegistry::default();
    let contracts = contracts();
    let refs = catalog.register(&package, &binding, &contracts).unwrap();
    let reference = refs
        .iter()
        .find(|r| r.capability_key == "video.generate")
        .unwrap();
    let mut payload: Value =
        serde_json::from_str::<Value>(include_str!("../../../examples/payloads.json")).unwrap()
            ["validSubmit"]
            .clone();
    payload["operationId"] = json!(reference.operation_id);
    let request: OperationSubmitV2 = serde_json::from_value(payload.clone()).unwrap();
    let invocation:Invocation=serde_json::from_value(json!({"protocolVersion":2,"operation":"submit","profileId":"a","bindingId":"a",
        "capabilitySlot":"generic","requestId":"one","budgetMs":1000,"negotiatedVersion":2,"enabledFeatures":[],"payloadJson":payload.to_string()})).unwrap();
    catalog
        .validate_submission(reference, &binding, &invocation, &request)
        .unwrap();
    let stale = Binding::new("a".into(), &package, 2, binding.configuration().clone()).unwrap();
    assert!(catalog
        .validate_submission(reference, &stale, &invocation, &request)
        .is_err());
    let mut changed = reference.clone();
    changed.input_schema_digest = "0".repeat(64);
    assert!(catalog
        .validate_submission(&changed, &binding, &invocation, &request)
        .is_err());
    let other = Binding::new("other".into(), &package, 1, binding.configuration().clone()).unwrap();
    let mut conflicting = serde_json::to_value(&contracts[0]).unwrap();
    let new_schema =
        json!({"type":"object","properties":{},"required":[],"additionalProperties":false})
            .to_string();
    let digest = hash_bytes(new_schema.as_bytes());
    for resource in conflicting["schemas"].as_array_mut().unwrap() {
        if resource["id"] == "input" {
            resource["schemaJson"] = json!(new_schema);
            resource["digest"] = json!(digest);
        }
    }
    conflicting["operations"][0]["inputSchema"]["digest"] = json!(digest);
    conflicting["operations"][0]["uiSchema"]["controls"] = json!([]);
    let conflicting = serde_json::from_value(conflicting).unwrap();
    assert!(catalog.register(&package, &other, &[conflicting]).is_err());
    assert_eq!(catalog.list(None).len(), 4);
}

#[test]
fn discovery_exposes_configuration_schema_before_configuration_is_complete() {
    let package = package();
    let binding = Binding::new("new".into(), &package, 1, json!({})).unwrap();
    let mut catalog = CapabilityRegistry::default();
    let contracts = contracts();
    let refs = catalog.register(&package, &binding, &contracts).unwrap();
    assert_eq!(refs.len(), 4);
    for view in catalog.list(None) {
        assert!(view.supported);
        assert!(!view.environment_ready);
        assert_eq!(view.readiness["issues"][0]["code"], "INVALID_CONFIGURATION");
    }
    assert!(bgx_adapter_v2_validator::validate_configuration(
        catalog.contract_for(&refs[0], &binding).unwrap(),
        binding.configuration()
    )
    .is_err());
    assert!(catalog.set_readiness(&refs[0],json!({"packageValid":true,"connection":"ready","authentication":"ready","resources":"ready","issues":[]})).is_err());
}

#[test]
fn refresh_is_atomic_and_preserves_operation_version_schema_identity() {
    let package = package();
    let binding = Binding::new(
        "a".into(),
        &package,
        1,
        json!({"endpointBaseUrl":"https://example.invalid"}),
    )
    .unwrap();
    let mut catalog = CapabilityRegistry::default();
    let original = contracts();
    let refs = catalog.register(&package, &binding, &original).unwrap();
    let mut updated = serde_json::to_value(&original[0]).unwrap();
    updated["operations"][0]["label"] = json!("Updated label");
    let mut replacement = original.clone();
    replacement[0] = serde_json::from_value(updated).unwrap();
    let new_refs = catalog.refresh(&package, &binding, &replacement).unwrap();
    assert_eq!(catalog.list(None).len(), 4);
    assert!(catalog
        .contract_for(
            refs.iter()
                .find(|r| r.capability_key == "video.generate")
                .unwrap(),
            &binding
        )
        .is_err());
    let mut conflicting = serde_json::to_value(&replacement[0]).unwrap();
    let schema =
        json!({"type":"object","properties":{},"required":[],"additionalProperties":false})
            .to_string();
    let digest = hash_bytes(schema.as_bytes());
    for s in conflicting["schemas"].as_array_mut().unwrap() {
        if s["id"] == "input" {
            s["schemaJson"] = json!(schema);
            s["digest"] = json!(digest);
        }
    }
    conflicting["operations"][0]["inputSchema"]["digest"] = json!(digest);
    conflicting["operations"][0]["uiSchema"]["controls"] = json!([]);
    replacement[0] = serde_json::from_value(conflicting).unwrap();
    assert!(catalog.refresh(&package, &binding, &replacement).is_err());
    for reference in new_refs {
        assert!(catalog.contract_for(&reference, &binding).is_ok());
    }
}

#[test]
fn standard_speech_minimum_optional_fields_and_frozen_digest() {
    use bgx_adapter_v2_validator::{validate_contract, validate_input};
    let raw: Value = serde_json::from_str(include_str!(
        "../../../profiles/speech-v1/fixtures/capability.json"
    ))
    .unwrap();
    let contract: CapabilityContractV2 = serde_json::from_value(raw.clone()).unwrap();
    validate_contract(&contract).unwrap(); // controls=[], no UI admission requirement
    let submit = |input: Value| {
        serde_json::from_value(json!({
        "schemaVersion":2,"modelId":"test-model","capabilityKey":"audio.synthesize",
        "operationId":"std/speech.synthesize","operationVersion":1,
        "inputSchemaDigest":raw["operations"][0]["inputSchema"]["digest"],
        "input":input,"media":[],"uploads":[],"configuration":{
            "schemaVersion":1,"origin":"http://127.0.0.1:12345","instanceId":"test","credentialSlot":"test"
        }})).unwrap()
    };
    for source in [
        include_str!("../../../profiles/speech-v1/fixtures/minimal.json"),
        include_str!("../../../profiles/speech-v1/fixtures/optional.json"),
    ] {
        validate_input(&contract, &submit(serde_json::from_str(source).unwrap())).unwrap();
    }
    assert!(validate_input(&contract, &submit(json!({"schemaVersion":1}))).is_err());
    assert!(validate_input(
        &contract,
        &submit(json!({"schemaVersion":1,"text":"ok","reference":{"audio":{"mediaId":"foreign"}}}))
    )
    .is_err());
    let registry = bgx_adapter_v2_validator::SchemaRegistry::register(
        raw["schemas"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                (
                    s["id"].as_str().unwrap().into(),
                    s["schemaJson"].as_str().unwrap().into(),
                    s["digest"].as_str().unwrap().into(),
                )
            })
            .collect(),
    )
    .unwrap();
    let output = raw["operations"][0]["outputSchema"]["id"].as_str().unwrap();
    registry.validate(output, &Value::Null).unwrap();
    registry.validate(output, &json!({"schemaVersion":1,"attachments":[{"kind":"alignment","payload":"bad optional data"}]})).unwrap();
    // Host/runtime contracts use the same validator and local reference closure.
    let mut sources: Vec<_> = raw["schemas"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["id"].as_str().unwrap().to_owned(),
                s["schemaJson"].as_str().unwrap().to_owned(),
                s["digest"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    for source in [
        include_str!("../../../profiles/speech-v1/host.schema.json"),
        include_str!("../../../profiles/local-runtime-v1/runtime.schema.json"),
        include_str!("../../../profiles/local-runtime-v1/bundle.schema.json"),
        include_str!("../../../profiles/local-runtime-v1/control.schema.json"),
    ] {
        let value: Value = serde_json::from_str(source).unwrap();
        sources.push((
            value["$id"].as_str().unwrap().into(),
            source.into(),
            hash_bytes(source.as_bytes()),
        ));
    }
    let all = bgx_adapter_v2_validator::SchemaRegistry::register(sources).unwrap();
    all.validate_at(
        "https://bgxiong.local/vendor-adapter/v2/profiles/speech-v1/host.schema.json",
        "/$defs/TaskRef",
        &json!({"taskId":"task-1"}),
    )
    .unwrap();
    all.validate_at(
        "https://bgxiong.local/local-runtime/v1/control.schema.json",
        "/$defs/ReadyMessage",
        &json!({"schemaVersion":1,"type":"ready","instanceId":"runtime-1","nonce":"nonce-1"}),
    )
    .unwrap();
    let mut forged = raw.clone();
    forged["operations"][0]["inputSchema"]["digest"] = json!("0".repeat(64));
    assert!(validate_contract(&serde_json::from_value(forged).unwrap()).is_err());
    let mut wrong_version = raw;
    wrong_version["operations"][0]["version"] = json!(2);
    assert!(validate_contract(&serde_json::from_value(wrong_version).unwrap()).is_err());
}

#[test]
fn speech_v3_keeps_reference_order_and_rejects_ambiguous_items() {
    use bgx_adapter_v2_validator::SchemaRegistry;
    let source = include_str!("../../../profiles/speech-v1/synthesize-v3.input.schema.json");
    let schema: Value = serde_json::from_str(source).unwrap();
    let id = schema["$id"].as_str().unwrap();
    let registry = SchemaRegistry::register(vec![(
        id.into(),
        source.into(),
        hash_bytes(source.as_bytes()),
    )])
    .unwrap();
    let mut input = json!({
        "schemaVersion": 1,
        "text": "明天见。",
        "instruction": "先停一下，再开心地说。",
        "referenceItems": [
            {"kind":"preset_voice","voiceId":"speaker-1"},
            {"kind":"media","media":{"mediaId":"clip-2"}},
            {"kind":"registered_voice","voiceId":"file-3"}
        ],
        "outputs":["subtitle_srt","subtitle_jsonl"],
        "contentAttribution":{"enabled":true,"productionId":"scene-1"}
    });
    registry.validate(id, &input).unwrap();
    input["referenceItems"][1]["voiceId"] = json!("ambiguous");
    assert!(registry.validate(id, &input).is_err());
    input["referenceItems"][1] = json!({"kind":"url","url":"file:///tmp/audio.wav"});
    assert!(registry.validate(id, &input).is_err());
}

#[test]
fn speech_voice_assets_share_status_and_expiration_across_results() {
    use bgx_adapter_v2_validator::{validate_contract, SchemaRegistry};
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../profiles/speech-v1/fixtures/capability.json"
    ))
    .unwrap();
    let contract: CapabilityContractV2 = serde_json::from_value(fixture.clone()).unwrap();
    validate_contract(&contract).unwrap();
    let registry = SchemaRegistry::register(
        fixture["schemas"]
            .as_array()
            .unwrap()
            .iter()
            .map(|schema| {
                (
                    schema["id"].as_str().unwrap().into(),
                    schema["schemaJson"].as_str().unwrap().into(),
                    schema["digest"].as_str().unwrap().into(),
                )
            })
            .collect(),
    )
    .unwrap();
    let results = [
        (
            "std/speech.voice.enroll",
            3,
            json!({"schemaVersion":1,"asset":{
                "voiceId":"S_abc","voiceUri":"speaker://S_abc","status":"processing","remainingUses":3
            }}),
        ),
        (
            "std/speech.voice.get",
            1,
            json!({"schemaVersion":1,"asset":{
                "voiceId":"file-v-abc","voiceUri":"file://file-v-abc","status":"active","expiresAt":-1
            }}),
        ),
        (
            "std/speech.voices.list",
            2,
            json!({"schemaVersion":1,"items":[],"nextCursor":"file-v-abc"}),
        ),
    ];
    for (id, version, result) in results {
        let operation = fixture["operations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|operation| operation["id"] == id && operation["version"] == version)
            .unwrap();
        let schema = operation["outputSchema"]["id"].as_str().unwrap();
        registry.validate(schema, &result).unwrap();
        let mut invalid = result;
        if invalid.get("asset").is_some() {
            invalid["asset"]["expiresAt"] = json!(-2);
        } else {
            invalid["nextCursor"] = json!("");
        }
        assert!(registry.validate(schema, &invalid).is_err());
    }
}

#[test]
fn speech_diarization_profile_preserves_source_anchors_and_explicit_overlap_support() {
    use bgx_adapter_v2_validator::{identity, SchemaRegistry};
    identity::validate_capability_namespace("local.test", "speech.diarize").unwrap();
    identity::validate_operation_namespace("local.test", "std/speech.diarize").unwrap();
    let sources = [
        include_str!("../../../profiles/speech-analysis-v1/diarize.input.schema.json"),
        include_str!("../../../profiles/speech-analysis-v1/diarize.output.schema.json"),
        include_str!("../../../profiles/speech-analysis-v1/resume.schema.json"),
    ];
    let registry = SchemaRegistry::register(
        sources
            .iter()
            .map(|s| {
                let v: Value = serde_json::from_str(s).unwrap();
                (
                    v["$id"].as_str().unwrap().into(),
                    s.to_string(),
                    hash_bytes(s.as_bytes()),
                )
            })
            .collect(),
    )
    .unwrap();
    let base = "https://bgxiong.local/vendor-adapter/v2/profiles/speech-analysis-v1/";
    let input = json!({"schemaVersion":1,"audio":{"mediaId":"authorized-audio"},"sourceFingerprint":"a".repeat(64),"durationMs":3600000,"speakerCount":2});
    registry
        .validate(&format!("{base}diarize.input.schema.json"), &input)
        .unwrap();
    let mut bad = input.clone();
    bad["audio"] = json!({"path":"C:/private.wav"});
    assert!(registry
        .validate(&format!("{base}diarize.input.schema.json"), &bad)
        .is_err());
    let output = json!({"schemaVersion":1,"sourceFingerprint":"a".repeat(64),"durationMs":3600000,"speakers":[{"id":"speaker-1"}],"turns":[{"startMs":3590000,"endMs":3599000,"speakerId":"speaker-1"}],"overlapDetection":"unsupported","warnings":[]});
    registry
        .validate(&format!("{base}diarize.output.schema.json"), &output)
        .unwrap();
    let mut bad = output;
    bad.as_object_mut().unwrap().remove("overlapDetection");
    assert!(registry
        .validate(&format!("{base}diarize.output.schema.json"), &bad)
        .is_err());
    registry
        .validate(
            &format!("{base}resume.schema.json"),
            &json!({"schemaVersion":1,"sourceFingerprint":"a".repeat(64),"jobId":"retained-job"}),
        )
        .unwrap();
}

#[test]
fn operation_input_profile_uses_each_packages_schema_and_preserves_open_json() {
    use bgx_adapter_v2_validator::operation_input::{self, FEATURE};

    fn declaration(id: &str, choices: &[&str]) -> CapabilityContractV2 {
        let mut contract = serde_json::to_value(&contracts()[0]).unwrap();
        let schema = json!({
            "type":"object",
            "required":["彩/色~","motion","options","kind","frozenSource"],
            "properties":{
                "彩/色~":{"type":"string","enum":choices},
                "motion":{"type":"object","properties":{"seconds":{"type":"number","minimum":0.25}},"required":["seconds"]},
                "options":{"type":"array","items":{"type":"object","properties":{"enabled":{"type":"boolean"}}}},
                "kind":{"const":"workflow-native"},
                "frozenSource":{"type":"object","readOnly":true,"required":["digest"],
                    "properties":{"digest":{"type":"string"}},"additionalProperties":false}
            },
            "additionalProperties":false
        }).to_string();
        let digest = hash_bytes(schema.as_bytes());
        for resource in contract["schemas"].as_array_mut().unwrap() {
            if resource["id"] == "input" {
                resource["schemaJson"] = json!(schema);
                resource["digest"] = json!(digest);
            }
        }
        let operation = &mut contract["operations"][0];
        operation["id"] = json!(id);
        operation["inputProfile"] = json!("operation-input-v1");
        operation["inputSchema"]["digest"] = json!(digest);
        operation["uiSchema"]["controls"] = json!([
            {"fieldPointer":"/彩~1色~0","widget":"select","label":"色彩","description":"","group":"","displayRole":"new-role"},
            {"fieldPointer":"/motion/seconds","widget":"number","label":"时长","description":"","group":"","displayRole":"duration"},
            {"fieldPointer":"/options","widget":"repeat","label":"选项","description":"","group":""}
        ]);
        serde_json::from_value(contract).unwrap()
    }

    let package = preflight_package(FEATURE);
    let configuration = json!({"endpointBaseUrl":"https://example.invalid"});
    let binding = Binding::new("new-operation".into(), &package, 1, configuration.clone()).unwrap();
    let mut catalog = CapabilityRegistry::default();
    let a = declaration("local.catalog/model-a", &["柔和", "浓郁"]);
    let b = declaration("local.catalog/model-b", &["自然"]);
    let refs = catalog
        .register(&package, &binding, &[a.clone(), b])
        .unwrap();
    let a_ref = refs
        .iter()
        .find(|r| r.operation_id == "local.catalog/model-a")
        .unwrap();
    let b_ref = refs
        .iter()
        .find(|r| r.operation_id == "local.catalog/model-b")
        .unwrap();
    let mut request = json!({
        "schemaVersion":2,"kind":"operation_input_preflight",
        "selection":a_ref,"configuration":configuration,
        "environment":{"revisionDigest":"e".repeat(64),"ready":true},
        "input":{"彩/色~":"柔和","motion":{"seconds":0.75},"options":[{"enabled":false}],"kind":"workflow-native",
            "frozenSource":{"digest":"frozen-source-receipt"}},
        "mediaMetadata":[]
    });
    request["requestDigest"] = json!(operation_input::request_digest(&request).unwrap());
    operation_input::validate_request(&catalog, a_ref, &binding, &request).unwrap();

    let mut absent = request.clone();
    absent["input"]
        .as_object_mut()
        .unwrap()
        .remove("frozenSource");
    absent["requestDigest"] = json!(operation_input::request_digest(&absent).unwrap());
    assert!(operation_input::validate_request(&catalog, a_ref, &binding, &absent).is_err());
    let mut editable = serde_json::to_value(&a).unwrap();
    editable["operations"][0]["uiSchema"]["controls"].as_array_mut().unwrap().push(json!({
        "fieldPointer":"/frozenSource/digest","widget":"text","label":"Source digest","description":"","group":""
    }));
    let invalid =
        bgx_adapter_v2_validator::validate_contract(&serde_json::from_value(editable).unwrap())
            .unwrap_err();
    assert_eq!(invalid.path, "/frozenSource/digest");

    request["selection"] = json!(b_ref);
    request["requestDigest"] = json!(operation_input::request_digest(&request).unwrap());
    let error = operation_input::validate_request(&catalog, b_ref, &binding, &request).unwrap_err();
    assert_eq!(error.code, "INVALID_INPUT");
    assert_eq!(error.path, "/彩~1色~0");

    let unnegotiated = preflight_package("operation-preflight-v1");
    let binding = Binding::new("old-operation".into(), &unnegotiated, 1, configuration).unwrap();
    assert_eq!(
        catalog
            .register(&unnegotiated, &binding, &[a])
            .unwrap_err()
            .code,
        "UNSUPPORTED_FEATURE"
    );
}

#[test]
fn transcription_profile_rejects_paths_timestamps_and_inconsistent_speech_results() {
    use bgx_adapter_v2_validator::{identity, SchemaRegistry};

    identity::validate_capability_namespace("local.test", "speech.transcribe").unwrap();
    identity::validate_operation_namespace("local.test", "std/speech.transcribe").unwrap();
    let schemas = [
        include_str!("../../../profiles/speech-analysis-v1/transcribe.input.schema.json"),
        include_str!("../../../profiles/speech-analysis-v1/transcribe.output.schema.json"),
        include_str!("../../../profiles/speech-analysis-v1/transcribe.resume.schema.json"),
    ];
    let registry = SchemaRegistry::register(
        schemas
            .iter()
            .map(|schema| {
                let json: Value = serde_json::from_str(schema).unwrap();
                (
                    json["$id"].as_str().unwrap().into(),
                    schema.to_string(),
                    hash_bytes(schema.as_bytes()),
                )
            })
            .collect(),
    )
    .unwrap();
    let prefix = "https://bgxiong.local/vendor-adapter/v2/profiles/speech-analysis-v1/transcribe.";
    let input_id = format!("{prefix}input.schema.json");
    let output_id = format!("{prefix}output.schema.json");
    let input =
        json!({"schemaVersion": 1, "audio": {"mediaId":"authorized-wav"}, "timing":"textOnly"});
    registry.validate(&input_id, &input).unwrap();
    let mut with_path = input.clone();
    with_path["audio"] = json!({"path":"private.wav"});
    assert!(registry.validate(&input_id, &with_path).is_err());
    let mut timestamps = input;
    timestamps["timing"] = json!("word");
    assert!(registry.validate(&input_id, &timestamps).is_err());
    let mut speech: Value = serde_json::from_str(include_str!(
        "../../../profiles/speech-analysis-v1/fixtures/transcribe-result.json"
    ))
    .unwrap();
    registry.validate(&output_id, &speech).unwrap();
    speech["speechState"] = json!("no_speech");
    assert!(registry.validate(&output_id, &speech).is_err());
    speech["text"] = json!("");
    registry.validate(&output_id, &speech).unwrap();
    speech["speechState"] = json!("speech");
    speech["text"] = json!("   ");
    assert!(registry.validate(&output_id, &speech).is_err());
}

#[test]
fn subtitle_profile_accepts_only_the_separate_timed_operation() {
    use bgx_adapter_v2_validator::{identity, SchemaRegistry};
    identity::validate_capability_namespace("local.test", "speech.subtitle").unwrap();
    identity::validate_operation_namespace("local.test", "std/speech.subtitle").unwrap();
    let definition =
        include_str!("../../../profiles/speech-analysis-v1/fixtures/subtitle-capability.json");
    let declaration: CapabilityContractV2 = serde_json::from_str(definition).unwrap();
    bgx_adapter_v2_validator::validate_contract(&declaration).unwrap();
    let raw: Value = serde_json::from_str(definition).unwrap();
    let registry = SchemaRegistry::register(
        raw["schemas"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                (
                    s["id"].as_str().unwrap().into(),
                    s["schemaJson"].as_str().unwrap().into(),
                    s["digest"].as_str().unwrap().into(),
                )
            })
            .collect(),
    )
    .unwrap();
    let op = &raw["operations"][0];
    let input = op["inputSchema"]["id"].as_str().unwrap();
    let output = op["outputSchema"]["id"].as_str().unwrap();
    let request =
        json!({"schemaVersion":1,"audio":{"mediaId":"authorized-audio"},"timing":"segmentTimed"});
    registry.validate(input, &request).unwrap();
    let mut bad = request;
    bad["timing"] = json!("textOnly");
    assert!(registry.validate(input, &bad).is_err());
    let mut result: Value = serde_json::from_str(include_str!(
        "../../../profiles/speech-analysis-v1/fixtures/subtitle-result.json"
    ))
    .unwrap();
    registry.validate(output, &result).unwrap();
    result["speechState"] = json!("no_speech");
    assert!(registry.validate(output, &result).is_err());
    result["cues"] = json!([]);
    registry.validate(output, &result).unwrap();
}

#[test]
fn transcribe_package_contract_uses_the_registered_schema_digests() {
    let declaration: CapabilityContractV2 = serde_json::from_str(include_str!(
        "../../../profiles/speech-analysis-v1/fixtures/transcribe-capability.json"
    ))
    .unwrap();
    bgx_adapter_v2_validator::validate_contract(&declaration).unwrap();

    let mut invalid = serde_json::to_value(&declaration).unwrap();
    invalid["schemas"][0]["digest"] = json!("0".repeat(64));
    let invalid = serde_json::from_value(invalid).unwrap();
    assert!(bgx_adapter_v2_validator::validate_contract(&invalid).is_err());

    assert!(
        bgx_adapter_v2_validator::identity::validate_capability_namespace(
            "local.test",
            "speech.undeclared"
        )
        .is_err()
    );
}

#[test]
fn transcription_policy_uses_registered_schema() {
    use bgx_adapter_v2_validator::{identity, SchemaRegistry};
    let contract: Value = serde_json::from_str(include_str!(
        "../../../profiles/speech-analysis-v1/fixtures/transcribe-policy-capability.json"
    ))
    .unwrap();
    identity::validate_capability_namespace("local.test", "speech.transcribe.policy").unwrap();
    identity::validate_operation_namespace("local.test", "std/speech.transcribe.policy").unwrap();
    let typed = serde_json::from_value(contract.clone()).unwrap();
    bgx_adapter_v2_validator::validate_contract(&typed).unwrap();
    let schemas = contract["schemas"].as_array().unwrap();
    let registry = SchemaRegistry::register(
        schemas
            .iter()
            .map(|schema| {
                (
                    schema["id"].as_str().unwrap().into(),
                    schema["schemaJson"].as_str().unwrap().into(),
                    schema["digest"].as_str().unwrap().into(),
                )
            })
            .collect(),
    )
    .unwrap();
    let output = schemas[1]["id"].as_str().unwrap();
    let mut valid = json!({"schemaVersion":1,"usage":"chatMessage","strategy":"wholeFile","maxBatchSamples":200000});
    registry.validate(output, &valid).unwrap();
    valid["maxBufferedMs"] = json!(8000);
    assert!(registry.validate(output, &valid).is_err());
    valid["maxBatchSamples"] = json!(0);
    assert!(registry.validate(output, &valid).is_err());
}

// Input contracts remain versioned independently from the host lifecycle.
#[test]
fn local_separation_v3_round_trips_and_keeps_the_url_profile_frozen() {
    use bgx_adapter_v2_sdk::{SpeechSeparateInputV3, SpeechSeparateOutputV3};
    use bgx_adapter_v2_validator::{validate_contract, SchemaRegistry};
    let raw: Value = serde_json::from_str(include_str!(
        "../../../profiles/speech-v1/fixtures/capability.json"
    ))
    .unwrap();
    let contract: CapabilityContractV2 = serde_json::from_value(raw.clone()).unwrap();
    validate_contract(&contract).unwrap();
    let op = |version| {
        raw["operations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == "std/speech.separate" && v["version"] == json!(version))
            .unwrap()
    };
    let mut invalid = raw.clone();
    let bad = invalid["operations"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|v| v["id"] == "std/speech.separate" && v["version"] == 3)
        .unwrap();
    bad["outputSlots"][0]["role"] = json!("wrong");
    assert!(validate_contract(&serde_json::from_value(invalid).unwrap()).is_err());
    let v2 = op(2);
    let v3 = op(3);
    assert_eq!(
        v2["inputSchema"]["digest"],
        "342dde6b08c95317a3a52c702dfd132d07ff8848f30e4e12e78a82c3051c565f"
    );
    let schemas = SchemaRegistry::register(
        raw["schemas"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                (
                    s["id"].as_str().unwrap().to_owned(),
                    s["schemaJson"].as_str().unwrap().to_owned(),
                    s["digest"].as_str().unwrap().to_owned(),
                )
            })
            .collect(),
    )
    .unwrap();
    let input_id = v3["inputSchema"]["id"].as_str().unwrap();
    let output_id = v3["outputSchema"]["id"].as_str().unwrap();
    let url = json!({"schemaVersion":1,"sourceUrl":"https://example.org/input.wav"});
    schemas
        .validate(v2["inputSchema"]["id"].as_str().unwrap(), &url)
        .unwrap();
    assert!(schemas.validate(input_id, &url).is_err());
    for quality in ["standard", "fine"] {
        for instrumental in [true, false] {
            let mut input = json!({"schemaVersion":1,"source":{"mediaId":"track"},"quality":quality,"outputInstrumental":instrumental});
            schemas.validate(input_id, &input).unwrap();
            let request: SpeechSeparateInputV3 = serde_json::from_value(input.clone()).unwrap();
            assert_eq!(serde_json::to_value(request).unwrap(), input);
            let mut result = json!({"schemaVersion":1,"vocalsRole":"vocals"});
            if instrumental {
                result["instrumentalRole"] = json!("instrumental");
            }
            schemas.validate(output_id, &result).unwrap();
            let data: SpeechSeparateOutputV3 = serde_json::from_value(result.clone()).unwrap();
            assert_eq!(serde_json::to_value(data).unwrap(), result);
            let audio = |id: &str| {
                json!({"id":id,"handle":format!("lease-{id}"),
                "kind":"audio","mime":"audio/wav","fileName":"track.wav","byteLength":"72"})
            };
            let submit = |media: Value| {
                serde_json::from_value(json!({
                "schemaVersion":2,"modelId":"test-model","capabilityKey":"audio.synthesize",
                "operationId":"std/speech.separate","operationVersion":3,
                "inputSchemaDigest":v3["inputSchema"]["digest"],
                "input":input,"media":media,"uploads":[],"configuration":{
                    "schemaVersion":1,"origin":"http://127.0.0.1:12345","instanceId":"test","credentialSlot":"test"
                }})).unwrap()
            };
            use bgx_adapter_v2_validator::{validate_input, validate_result};
            assert!(validate_input(&contract, &submit(json!([audio("foreign")]))).is_err());
            let context = validate_input(&contract, &submit(json!([audio("track")]))).unwrap();
            let reply = |include: bool| {
                let mut outputs =
                    vec![json!({"kind":"media","role":"vocals","media":audio("voice")})];
                if include {
                    outputs.push(
                        json!({"kind":"media","role":"instrumental","media":audio("backing")}),
                    );
                }
                serde_json::from_value(
                    json!({"kind":"completed","vendorTaskId":null,"appliedParams":null,
                    "outputs":outputs,"data":result,"usage":null}),
                )
                .unwrap()
            };
            validate_result(&context, &reply(instrumental)).unwrap();
            assert!(validate_result(&context, &reply(!instrumental)).is_err());
            let mut wrong_data = serde_json::to_value(reply(instrumental)).unwrap();
            if instrumental {
                result.as_object_mut().unwrap().remove("instrumentalRole");
            } else {
                result["instrumentalRole"] = json!("instrumental");
            }
            wrong_data["data"] = result.clone();
            assert!(
                validate_result(&context, &serde_json::from_value(wrong_data).unwrap()).is_err()
            );
            result["vocalsRole"] = json!("instrumental");
            assert!(schemas.validate(output_id, &result).is_err());
            input["quality"] = json!("unspecified");
            assert!(schemas.validate(input_id, &input).is_err());
            input["quality"] = json!(quality);
            input["source"] = json!({"path":"local.wav"});
            assert!(schemas.validate(input_id, &input).is_err());
        }
    }
}

#[test]
fn result_binding_only_freezes_declared_read_only_destinations() {
    use bgx_adapter_v2_validator::operation_input::result_binding;
    let schema = json!({
        "type":"object", "additionalProperties":false,
        "x-resultBinding":{"key":"outputId","expiresKey":"expiresAt","label":"Source ID","resolutions":["small","large"]},
        "required":["sourceRef","resolution"],
        "properties":{
            "sourceRef":{"type":"string","minLength":1,"maxLength":128,"readOnly":true},
            "resolution":{"type":"string","enum":["small","large"],"readOnly":true}
        }
    });
    assert!(result_binding(&json!({})).unwrap().is_none());
    let binding = result_binding(&schema).unwrap().unwrap();
    assert_eq!(binding.key, "outputId");
    for (path, value) in [
        ("/properties/sourceRef/readOnly", json!(false)),
        ("/properties/resolution/enum", json!(["large"])),
        ("/required", json!(["sourceRef"])),
        ("/x-resultBinding/key", json!("../raw")),
        ("/x-resultBinding/expiresKey", json!("outputId")),
        ("/x-resultBinding/resolutions", json!([])),
        ("/x-resultBinding/label", json!("")),
    ] {
        let mut bad = schema.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(result_binding(&bad).is_err(), "{path}");
    }
    let mut bad = schema;
    bad["properties"]["prompt"] = json!({"type":"string"});
    assert!(result_binding(&bad).is_err());
}
