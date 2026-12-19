use bgx_adapter_v2_sdk::{CapabilityContractV2, OperationSubmitV2};
use bgx_adapter_v2_validator::{
    hash_bytes, result::validate_declared_result, singing::validate_descriptor, validate_contract,
    validate_input,
};
use serde_json::{json, Value};

fn resource(source: &str) -> Value {
    let schema: Value = serde_json::from_str(source).unwrap();
    json!({
        "id": schema["$id"],
        "digest": hash_bytes(source.as_bytes()),
        "schemaJson": source
    })
}

fn singing_contract(require_vocals: bool) -> CapabilityContractV2 {
    let convert_in = resource(include_str!(
        "../../../profiles/singing-v1/convert.input.schema.json"
    ));
    let relyrics_in = resource(include_str!(
        "../../../profiles/singing-v1/relyrics.input.schema.json"
    ));
    let align_in = resource(include_str!(
        "../../../profiles/singing-v1/align.input.schema.json"
    ));
    let align_out = resource(include_str!(
        "../../../profiles/singing-v1/align.output.schema.json"
    ));
    let output = resource(include_str!(
        "../../../profiles/singing-v1/output.schema.json"
    ));
    let resume = resource(include_str!(
        "../../../profiles/singing-v1/resume.schema.json"
    ));
    let config = resource(
        r#"{"$id":"singing-config","type":"object","properties":{},"additionalProperties":false}"#,
    );
    let r = |s: &Value| json!({"id": s["id"], "digest": s["digest"]});
    let output_slots = if require_vocals {
        json!([
            {"role":"vocals","kind":"audio","minCount":1,"maxCount":4},
            {"role":"preview","kind":"audio","minCount":0,"maxCount":2}
        ])
    } else {
        json!([{"role":"fullMix","kind":"audio","minCount":1,"maxCount":4}])
    };
    serde_json::from_value(json!({
        "schemaVersion": 2,
        "localId": "singing",
        "capabilityKey": "singing.convert",
        "transportSlot": "generic",
        "modelIds": ["svc-fixture"],
        "configurationSchema": r(&config),
        "schemas": [convert_in, relyrics_in, align_in, align_out, output, resume, config],
        "operations": [
            {
                "id": "std/singing.convert",
                "version": 1,
                "label": "Singing Convert",
                "inputSchema": r(&convert_in),
                "outputSchema": r(&output),
                "resumeSchema": r(&resume),
                "uiSchema": {"controls": []},
                "mediaSlots": [
                    {"role": "source", "inputPointer": "/sourceAudio", "mediaKind": "audio", "minCount": 1, "maxCount": 1},
                    {"role": "reference", "inputPointer": "/voiceReference/audio", "mediaKind": "audio", "minCount": 0, "maxCount": 1}
                ],
                "outputSlots": output_slots,
                "execution": {
                    "mode": "asynchronous",
                    "streaming": false,
                    "cancellation": "best_effort",
                    "resumable": true,
                    "remoteIdempotency": true
                }
            },
            {
                "id": "std/singing.relyrics",
                "version": 1,
                "label": "Singing Relyrics",
                "inputSchema": r(&relyrics_in),
                "outputSchema": r(&output),
                "resumeSchema": r(&resume),
                "uiSchema": {"controls": []},
                "mediaSlots": [
                    {"role": "source", "inputPointer": "/sourceAudio", "mediaKind": "audio", "minCount": 1, "maxCount": 1},
                    {"role": "reference", "inputPointer": "/voiceReference/audio", "mediaKind": "audio", "minCount": 0, "maxCount": 1}
                ],
                "outputSlots": output_slots,
                "execution": {
                    "mode": "asynchronous",
                    "streaming": false,
                    "cancellation": "best_effort",
                    "resumable": true,
                    "remoteIdempotency": false
                }
            },
            {
                "id": "std/singing.align",
                "version": 1,
                "label": "Singing Align",
                "inputSchema": r(&align_in),
                "outputSchema": r(&align_out),
                "resumeSchema": r(&resume),
                "uiSchema": {"controls": []},
                "mediaSlots": [
                    {"role": "source", "inputPointer": "/sourceAudio", "mediaKind": "audio", "minCount": 1, "maxCount": 1}
                ],
                "outputSlots": [],
                "execution": {
                    "mode": "asynchronous",
                    "streaming": false,
                    "cancellation": "unsupported",
                    "resumable": true,
                    "remoteIdempotency": false
                }
            }
        ]
    }))
    .unwrap()
}

fn submit_req(
    contract: &CapabilityContractV2,
    operation_id: &str,
    input: Value,
    media: Value,
) -> OperationSubmitV2 {
    let c = serde_json::to_value(contract).unwrap();
    let digest = c["operations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|op| op["id"] == operation_id)
        .unwrap()["inputSchema"]["digest"]
        .clone();
    serde_json::from_value(json!({
        "schemaVersion": 2,
        "modelId": "svc-fixture",
        "capabilityKey": "singing.convert",
        "operationId": operation_id,
        "operationVersion": 1,
        "inputSchemaDigest": digest,
        "configuration": {},
        "input": input,
        "media": media,
        "uploads": []
    }))
    .unwrap()
}

fn audio_lease(id: &str) -> Value {
    json!({
        "id": id,
        "kind": "audio",
        "handle": format!("lease-{id}"),
        "mime": "audio/wav",
        "fileName": format!("{id}.wav"),
        "byteLength": "1024"
    })
}

#[test]
fn singing_protocol_registers_all_three_operations_with_matching_digests() {
    let protocol: Value = serde_json::from_str(include_str!(
        "../../../protocol/vendor-adapter-protocol.json"
    ))
    .unwrap();
    let keys = protocol["standardCapabilityKeys"].as_array().unwrap();
    for key in ["singing.convert", "singing.relyrics", "singing.align"] {
        assert!(
            keys.iter().any(|k| k == key),
            "missing capability key {key}"
        );
    }
    let profiles = protocol["standardProfiles"].as_array().unwrap();
    for (op_id, raw_in) in [
        (
            "std/singing.convert",
            include_bytes!("../../../profiles/singing-v1/convert.input.schema.json").as_slice(),
        ),
        (
            "std/singing.relyrics",
            include_bytes!("../../../profiles/singing-v1/relyrics.input.schema.json").as_slice(),
        ),
        (
            "std/singing.align",
            include_bytes!("../../../profiles/singing-v1/align.input.schema.json").as_slice(),
        ),
    ] {
        let entry = profiles
            .iter()
            .find(|p| p["operationId"] == op_id && p["operationVersion"] == 1)
            .expect(op_id);
        assert_eq!(entry["inputSchema"]["digest"], hash_bytes(raw_in));
    }
    validate_contract(&singing_contract(true)).unwrap();
}

#[test]
fn convert_input_accepts_dual_audio_and_rejects_paths_and_pitch_conflicts() {
    let contract = singing_contract(true);
    let ok = submit_req(
        &contract,
        "std/singing.convert",
        json!({
            "schemaVersion": 1,
            "sourceAudio": "src-1",
            "voiceReference": {"mode": "localAudio", "audio": "ref-1"},
            "pitchPolicy": "preserve_original",
            "pitchShiftSemitones": 0,
            "autoShift": false,
            "outputFormat": "wav",
            "sampleRateHz": 44100
        }),
        json!([audio_lease("src-1"), audio_lease("ref-1")]),
    );
    validate_input(&contract, &ok).unwrap();

    // Negative: local path in sourceAudio
    let bad_path = submit_req(
        &contract,
        "std/singing.convert",
        json!({
            "schemaVersion": 1,
            "sourceAudio": "C:\\Users\\secret\\song.wav",
            "voiceReference": {"mode": "source"},
            "pitchPolicy": "preserve_original"
        }),
        json!([audio_lease("src-1")]),
    );
    assert!(validate_input(&contract, &bad_path).is_err());

    // Negative: preserve_original + autoShift=true
    let bad_pitch = submit_req(
        &contract,
        "std/singing.convert",
        json!({
            "schemaVersion": 1,
            "sourceAudio": "src-1",
            "voiceReference": {"mode": "platformVoice", "voiceId": "v-1", "accountScope": "acct-1"},
            "pitchPolicy": "preserve_original",
            "autoShift": true
        }),
        json!([audio_lease("src-1")]),
    );
    assert!(validate_input(&contract, &bad_pitch).is_err());

    // Negative: wav + bitrateKbps
    let bad_wav_bitrate = submit_req(
        &contract,
        "std/singing.convert",
        json!({
            "schemaVersion": 1,
            "sourceAudio": "src-1",
            "voiceReference": {"mode": "source"},
            "pitchPolicy": "preserve_original",
            "outputFormat": "wav",
            "bitrateKbps": 320
        }),
        json!([audio_lease("src-1")]),
    );
    assert!(validate_input(&contract, &bad_wav_bitrate).is_err());
}

#[test]
fn relyrics_separates_full_song_and_line_timed_and_rejects_bad_ranges() {
    let contract = singing_contract(true);
    let full_song = submit_req(
        &contract,
        "std/singing.relyrics",
        json!({
            "schemaVersion": 1,
            "mode": "fullSong",
            "sourceAudio": "src-1",
            "newLyrics": "new verse one"
        }),
        json!([audio_lease("src-1")]),
    );
    validate_input(&contract, &full_song).unwrap();

    let line_timed = submit_req(
        &contract,
        "std/singing.relyrics",
        json!({
            "schemaVersion": 1,
            "mode": "lineTimed",
            "sourceAudio": "src-1",
            "sampleRateHz": 44100,
            "lines": [
                {"lineId": "L1", "text": "line one", "startSample": 0, "endSample": 44100},
                {"lineId": "L2", "text": "line two", "startSample": 44100, "endSample": 88200}
            ]
        }),
        json!([audio_lease("src-1")]),
    );
    validate_input(&contract, &line_timed).unwrap();

    // Negative: overlapping lines
    let overlap = submit_req(
        &contract,
        "std/singing.relyrics",
        json!({
            "schemaVersion": 1,
            "mode": "lineTimed",
            "sourceAudio": "src-1",
            "sampleRateHz": 44100,
            "lines": [
                {"lineId": "L1", "text": "a", "startSample": 0, "endSample": 50000},
                {"lineId": "L2", "text": "b", "startSample": 44100, "endSample": 88200}
            ]
        }),
        json!([audio_lease("src-1")]),
    );
    assert!(validate_input(&contract, &overlap).is_err());

    // Negative: duplicate lineId
    let dup = submit_req(
        &contract,
        "std/singing.relyrics",
        json!({
            "schemaVersion": 1,
            "mode": "lineTimed",
            "sourceAudio": "src-1",
            "sampleRateHz": 44100,
            "lines": [
                {"lineId": "L1", "text": "a", "startSample": 0, "endSample": 10000},
                {"lineId": "L1", "text": "b", "startSample": 10000, "endSample": 20000}
            ]
        }),
        json!([audio_lease("src-1")]),
    );
    assert!(validate_input(&contract, &dup).is_err());
}

#[test]
fn descriptor_rejects_strict_original_when_auto_shift_cannot_be_disabled() {
    let invalid = json!({
        "schemaVersion": 1,
        "modes": [{"mode": "convert", "support": "supported"}],
        "inputRoles": {
            "sourceKind": "vocals",
            "lyricsRequirement": "none",
            "referenceTranscriptRequired": false,
            "voiceReferenceKinds": ["localAudio"]
        },
        "pitchCapability": {
            "strictOriginalSupported": true,
            "autoShiftDisableable": false
        },
        "granularity": "fullSong",
        "outputs": {"guaranteed": ["vocals"], "optional": []},
        "transfer": {"mode": "localFile"}
    });
    assert!(validate_descriptor(&invalid).is_err());
}

#[test]
fn singing_results_enforce_vocals_role_and_reject_preview_as_terminal_primary() {
    let contract = singing_contract(true);
    let media_out = |id: &str, role: &str| {
        json!({
            "kind": "media",
            "role": role,
            "media": {
                "id": id,
                "kind": "audio",
                "handle": format!("lease-{id}"),
                "mime": "audio/wav",
                "fileName": format!("{id}.wav"),
                "byteLength": "2048"
            }
        })
    };
    let token = json!({"schemaVersion": 1, "stage": "accepted", "vendorTaskId": "job-1", "token": {"opaque": "t1"}});

    // Positive terminal vocals result
    let ok_res = json!({
        "status": "succeeded",
        "outputs": [media_out("out-vocals", "vocals")],
        "data": {
            "schemaVersion": 1,
            "primaryOutputId": "out-vocals",
            "tracks": [{"outputId": "out-vocals", "trackRole": "vocals", "candidateIndex": 0, "sampleRateHz": 44100}]
        },
        "usage": null,
        "progress": null,
        "terminalFailure": null,
        "resumeToken": token
    });
    validate_declared_result(
        &contract,
        "std/singing.convert",
        1,
        "query",
        &serde_json::from_value(ok_res).unwrap(),
    )
    .unwrap();

    // Negative: preview masquerading as terminal primaryOutputId
    let preview_primary = json!({
        "status": "succeeded",
        "outputs": [media_out("out-vocals", "vocals"), media_out("out-prev", "preview")],
        "data": {
            "schemaVersion": 1,
            "primaryOutputId": "out-prev",
            "tracks": [
                {"outputId": "out-vocals", "trackRole": "vocals"},
                {"outputId": "out-prev", "trackRole": "preview"}
            ]
        },
        "usage": null,
        "progress": null,
        "terminalFailure": null,
        "resumeToken": token
    });
    assert!(validate_declared_result(
        &contract,
        "std/singing.convert",
        1,
        "query",
        &serde_json::from_value(preview_primary).unwrap(),
    )
    .is_err());

    // Negative: invalid patch rangeSamples (start >= end)
    let bad_range = json!({
        "status": "succeeded",
        "outputs": [media_out("out-vocals", "vocals")],
        "data": {
            "schemaVersion": 1,
            "primaryOutputId": "out-vocals",
            "tracks": [{
                "outputId": "out-vocals",
                "trackRole": "vocals",
                "rangeSamples": {"startSample": 5000, "endSample": 5000}
            }]
        },
        "usage": null,
        "progress": null,
        "terminalFailure": null,
        "resumeToken": token
    });
    assert!(validate_declared_result(
        &contract,
        "std/singing.convert",
        1,
        "query",
        &serde_json::from_value(bad_range).unwrap(),
    )
    .is_err());
}
