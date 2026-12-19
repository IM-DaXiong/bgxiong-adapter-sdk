use bgx_adapter_v2_ports::wire::{CapabilityContractV2, OperationResultV2, OperationSubmitV2};
use bgx_adapter_v2_reference_host::{checkpoint::*, media::*, session::*};
use bgx_adapter_v2_transport::Control;
use bgx_adapter_v2_validator::{
    capabilities::{Binding, CapabilityRegistry},
    hash_bytes,
    package::*,
    validate_input,
};
use serde_json::{json, Value};
use std::{collections::BTreeMap, time::Duration};
use zeroize::Zeroizing;

const SECRET: &str = "singing-test-secret-never-persisted";

fn minimal_wav_bytes() -> Vec<u8> {
    // 44-byte WAV header + 16 bytes of silence (8 samples, 16-bit mono, 44100 Hz)
    let data_len: u32 = 16;
    let riff_len: u32 = 36 + data_len;
    let mut wav = Vec::with_capacity(60);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&riff_len.to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&44100u32.to_le_bytes());
    wav.extend_from_slice(&(44100u32 * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.extend_from_slice(&vec![0u8; data_len as usize]);
    wav
}

fn resource(source: &str) -> Value {
    let schema: Value = serde_json::from_str(source).unwrap();
    json!({
        "id": schema["$id"],
        "digest": hash_bytes(source.as_bytes()),
        "schemaJson": source
    })
}

fn singing_package() -> VerifiedPackage {
    let features = vec!["operation-input-preflight-v2"];
    let manifest = json!({
        "schemaVersion": 2,
        "pluginId": "local.singing.fixture",
        "displayName": "Singing fixture",
        "version": "1.0.0",
        "protocolRange": {"min": 2, "max": 2},
        "requiredFeatures": features,
        "optionalFeatures": [],
        "language": "rust",
        "entry": "adapter.wasm",
        "artifactSha256": hash_bytes(b"singing-wasm"),
        "publisherId": null,
        "publisherKeyId": null,
        "requestedCapabilities": {
            "endpointPolicy": ["staticHosts"],
            "networkHosts": [],
            "allowPrivateNetwork": false,
            "auth": ["none"],
            "mediaSlots": ["audio"],
            "stateBytes": 0,
            "embeddedHeaders": []
        },
        "limits": {
            "memoryBytes": 33554432,
            "fuel": 1000,
            "wallMs": 100,
            "outputBytes": 1048576
        }
    });
    let bytes = serde_json::to_vec(&manifest).unwrap();
    let hashes = BTreeMap::from([
        ("manifest.json".into(), hash_bytes(&bytes)),
        ("adapter.wasm".into(), hash_bytes(b"singing-wasm")),
    ]);
    let inventory = hashes
        .iter()
        .map(|(k, v)| format!("{v} {k}\n"))
        .collect::<String>();
    verify_package(
        &PackageContents {
            manifest_bytes: &bytes,
            hash_manifest_bytes: inventory.as_bytes(),
            signature: None,
            measured_file_hashes: &hashes,
        },
        &TrustContext {
            supported_features: features.into_iter().map(str::to_owned).collect(),
            ..TrustContext::default()
        },
    )
    .unwrap()
}

fn singing_contract() -> CapabilityContractV2 {
    let convert_in = resource(include_str!(
        "../../../profiles/singing-v1/convert.input.schema.json"
    ));
    let output = resource(include_str!(
        "../../../profiles/singing-v1/output.schema.json"
    ));
    let resume = resource(include_str!(
        "../../../profiles/singing-v1/resume.schema.json"
    ));
    let config = resource(
        r#"{"$id":"singing-config","type":"object","properties":{"endpointBaseUrl":{"type":"string","minLength":1}},"required":["endpointBaseUrl"],"additionalProperties":false}"#,
    );
    let r = |s: &Value| json!({"id": s["id"], "digest": s["digest"]});
    serde_json::from_value(json!({
        "schemaVersion": 2,
        "localId": "svc",
        "capabilityKey": "singing.convert",
        "transportSlot": "generic",
        "modelIds": ["soulx-svc-v1"],
        "configurationSchema": r(&config),
        "schemas": [convert_in, output, resume, config],
        "operations": [{
            "id": "std/singing.convert",
            "version": 1,
            "label": "Singing Convert",
            "inputProfile": "operation-input-v1",
            "inputSchema": r(&convert_in),
            "outputSchema": r(&output),
            "resumeSchema": r(&resume),
            "uiSchema": {"controls": [
                {"fieldPointer": "/voiceReference/mode", "widget": "select", "label": "音色来源", "description": "", "group": "音色"},
                {"fieldPointer": "/pitchPolicy", "widget": "select", "label": "原调策略", "description": "", "group": "音高"}
            ]},
            "mediaSlots": [
                {"role": "source", "inputPointer": "/sourceAudio", "mediaKind": "audio", "minCount": 1, "maxCount": 1},
                {"role": "reference", "inputPointer": "/voiceReference/audio", "mediaKind": "audio", "minCount": 0, "maxCount": 1}
            ],
            "outputSlots": [
                {"role": "vocals", "kind": "audio", "minCount": 1, "maxCount": 2},
                {"role": "preview", "kind": "audio", "minCount": 0, "maxCount": 1}
            ],
            "execution": {
                "mode": "asynchronous",
                "streaming": false,
                "cancellation": "best_effort",
                "resumable": true,
                "remoteIdempotency": true
            }
        }]
    }))
    .unwrap()
}

#[test]
fn singing_convert_reference_host_registers_recovers_and_reaches_terminal_vocals() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = DevelopmentWorkspace::create(dir.path()).unwrap();
    let policy = SnapshotPolicy::new(vec![Zeroizing::new(SECRET.as_bytes().to_vec())]).unwrap();
    let mut store = CheckpointStore::open(&workspace, policy).unwrap();
    let mut media = MediaBroker::new(workspace.clone(), Duration::from_secs(60), None).unwrap();

    let package = singing_package();
    let binding = Binding::new(
        "binding-singing".into(),
        &package,
        1,
        json!({"endpointBaseUrl": "https://singing.invalid"}),
    )
    .unwrap();
    let contract = singing_contract();
    let mut catalog = CapabilityRegistry::default();
    let refs = catalog
        .register(&package, &binding, &[contract.clone()])
        .unwrap();
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].operation_id, "std/singing.convert");
    assert_eq!(refs[0].capability_key, "singing.convert");

    let scope = LeaseScope {
        package: package.identity().clone(),
        binding_id: binding.id().into(),
        request_id: "singing-req-1".into(),
    };
    let control = Control::new(None);
    let src_path = workspace.root().join("src.wav");
    let ref_path = workspace.root().join("ref.wav");
    std::fs::write(&src_path, minimal_wav_bytes()).unwrap();
    std::fs::write(&ref_path, minimal_wav_bytes()).unwrap();
    let src_lease = media
        .import_file(&scope, "src-vocals", &src_path, "audio", &control)
        .unwrap();
    let ref_lease = media
        .import_file(&scope, "ref-voice", &ref_path, "audio", &control)
        .unwrap();

    let contract_val = serde_json::to_value(&contract).unwrap();
    let submit: OperationSubmitV2 = serde_json::from_value(json!({
        "schemaVersion": 2,
        "modelId": "soulx-svc-v1",
        "capabilityKey": "singing.convert",
        "operationId": "std/singing.convert",
        "operationVersion": 1,
        "inputSchemaDigest": contract_val["operations"][0]["inputSchema"]["digest"],
        "input": {
            "schemaVersion": 1,
            "sourceAudio": "src-vocals",
            "voiceReference": {"mode": "localAudio", "audio": "ref-voice"},
            "pitchPolicy": "preserve_original",
            "pitchShiftSemitones": 0,
            "autoShift": false
        },
        "media": [
            {
                "id": "src-vocals",
                "kind": "audio",
                "handle": src_lease.handle,
                "mime": src_lease.stat.mime,
                "fileName": src_lease.file_name,
                "byteLength": src_lease.stat.byte_length
            },
            {
                "id": "ref-voice",
                "kind": "audio",
                "handle": ref_lease.handle,
                "mime": ref_lease.stat.mime,
                "fileName": ref_lease.file_name,
                "byteLength": ref_lease.stat.byte_length
            }
        ],
        "uploads": [],
        "configuration": binding.configuration()
    }))
    .unwrap();

    let ctx = validate_input(&contract, &submit).unwrap();
    let mut session = Session::prepare(
        &mut store,
        &package,
        &binding,
        &scope,
        &ctx,
        &media.validation_context(&scope),
        &media,
        "cfg-singing",
    )
    .unwrap();
    session.begin_submit(&mut store).unwrap();
    // Blind re-submit must be rejected
    assert!(session.begin_submit(&mut store).is_err());

    let accepted: OperationResultV2 = serde_json::from_value(json!({
        "kind": "accepted",
        "vendorTaskId": "vendor-singing-42",
        "appliedParams": null,
        "resumeToken": {
            "schemaVersion": 1,
            "stage": "accepted",
            "vendorTaskId": "vendor-singing-42",
            "token": {"job": "vendor-singing-42"}
        },
        "usage": null
    }))
    .unwrap();
    session.record_result(&mut store, &ctx, &accepted).unwrap();

    // Recover after simulated restart
    let mut recovered =
        Session::recover(&store, "singing-req-1", &package, &binding, "cfg-singing").unwrap();
    let query_scope = LeaseScope {
        package: package.identity().clone(),
        binding_id: binding.id().into(),
        request_id: "singing-query-1".into(),
    };
    let query = recovered
        .query_context(&mut media, &query_scope, &control)
        .unwrap();

    let out_path = workspace.root().join("out-vocals.wav");
    std::fs::write(&out_path, minimal_wav_bytes()).unwrap();
    let out_lease = media
        .import_file(&query_scope, "out-vocals", &out_path, "audio", &control)
        .unwrap();

    // Reject preview masquerading as terminal primaryOutputId
    let bad_preview: OperationResultV2 = serde_json::from_value(json!({
        "status": "succeeded",
        "outputs": [{
            "kind": "media",
            "role": "vocals",
            "media": {
                "id": "out-vocals",
                "kind": "audio",
                "handle": out_lease.handle,
                "mime": out_lease.stat.mime,
                "fileName": out_lease.file_name,
                "byteLength": out_lease.stat.byte_length
            }
        }],
        "data": {
            "schemaVersion": 1,
            "primaryOutputId": "out-vocals",
            "tracks": [{"outputId": "out-vocals", "trackRole": "preview"}]
        },
        "usage": null,
        "progress": null,
        "terminalFailure": null,
        "resumeToken": null
    }))
    .unwrap();
    assert!(recovered
        .record_result_with_media(
            &mut store,
            &query.context,
            &bad_preview,
            &media,
            &query_scope
        )
        .is_err());

    // Valid terminal vocals result succeeds
    let terminal: OperationResultV2 = serde_json::from_value(json!({
        "status": "succeeded",
        "outputs": [{
            "kind": "media",
            "role": "vocals",
            "media": {
                "id": "out-vocals",
                "kind": "audio",
                "handle": out_lease.handle,
                "mime": out_lease.stat.mime,
                "fileName": out_lease.file_name,
                "byteLength": out_lease.stat.byte_length
            }
        }],
        "data": {
            "schemaVersion": 1,
            "primaryOutputId": "out-vocals",
            "tracks": [{
                "outputId": "out-vocals",
                "trackRole": "vocals",
                "candidateIndex": 0,
                "sampleRateHz": 44100
            }]
        },
        "usage": null,
        "progress": null,
        "terminalFailure": null,
        "resumeToken": null
    }))
    .unwrap();
    recovered
        .record_result_with_media(&mut store, &query.context, &terminal, &media, &query_scope)
        .unwrap();
    assert_eq!(recovered.checkpoint()["state"], "terminal");
}
