use bgx_adapter_v2_validator::{hash_bytes, SchemaRegistry};
use serde_json::{json, Value};

fn generate_contract(asynchronous: bool) -> bgx_adapter_v2_sdk::CapabilityContractV2 {
    fn resource(source: &str) -> Value {
        let schema: Value = serde_json::from_str(source).unwrap();
        json!({"id":schema["$id"],"digest":hash_bytes(source.as_bytes()),"schemaJson":source})
    }
    let input = resource(include_str!(
        "../../../profiles/music-v1/generate.input.schema.json"
    ));
    let output = resource(include_str!(
        "../../../profiles/music-v1/output.schema.json"
    ));
    let resume = resource(include_str!(
        "../../../profiles/music-v1/resume.schema.json"
    ));
    let config = resource(
        r#"{"$id":"music-config","type":"object","properties":{},"additionalProperties":false}"#,
    );
    let reference = |schema: &Value| json!({"id":schema["id"],"digest":schema["digest"]});
    serde_json::from_value(json!({
        "schemaVersion":2,"localId":"music","capabilityKey":"music.generate","transportSlot":"generic",
        "modelIds":["fixture"],"configurationSchema":reference(&config),
        "schemas":[input,output,resume,config],"operations":[{
            "id":"std/music.generate","version":1,"label":"Music",
            "inputSchema":reference(&input),"outputSchema":reference(&output),"resumeSchema":reference(&resume),
            "uiSchema":{"controls":[]},"mediaSlots":[
                {"role":"reference","inputPointer":"/referenceAudio","mediaKind":"audio","minCount":0,"maxCount":1}],
            "outputSlots":[{"role":"audio","kind":"audio","minCount":1,"maxCount":2}],
            "execution":{"mode":if asynchronous {"asynchronous"} else {"synchronous"},
                "streaming":false,"cancellation":"unsupported","resumable":asynchronous,
                "remoteIdempotency":false}
        }]
    })).unwrap()
}

#[test]
fn music_results_cover_synchronous_delivery_and_partial_async_outputs() {
    use bgx_adapter_v2_validator::result::validate_declared_result;
    let check = |asynchronous, operation: &str, value| {
        validate_declared_result(
            &generate_contract(asynchronous),
            "std/music.generate",
            1,
            operation,
            &serde_json::from_value(value).unwrap(),
        )
    };
    let audio = |id: &str| {
        json!({"kind":"media","role":"audio","media":{
            "id":id,"kind":"audio","handle":format!("lease-{id}"),
            "mime":"audio/mpeg","fileName":format!("{id}.mp3"),"byteLength":"42"
        }})
    };
    let one = audio("one");
    let two = audio("two");
    let token = json!({"schemaVersion":1,"token":{"storeId":"fixture"}});
    check(
        false,
        "submit",
        json!({"kind":"completed","vendorTaskId":null,"appliedParams":null,
        "outputs":[one],"data":{"schemaVersion":1,"primaryOutputId":"one"},"usage":null}),
    )
    .unwrap();
    check(
        true,
        "submit",
        json!({"kind":"accepted","vendorTaskId":"job","appliedParams":null,
        "resumeToken":token,"usage":null}),
    )
    .unwrap();
    let partial = json!({"status":"running","outputs":[one],"data":null,"usage":null,
        "progress":null,"terminalFailure":null,"resumeToken":token});
    check(true, "query", partial.clone()).unwrap();
    let mut terminal = partial;
    terminal["status"] = json!("succeeded");
    terminal["outputs"] = json!([one, two]);
    terminal["data"] = json!({"schemaVersion":1,"primaryOutputId":"two"});
    check(true, "query", terminal.clone()).unwrap();
    terminal["data"]["primaryOutputId"] = json!("a-stale-result");
    assert!(check(true, "query", terminal).is_err());
}

const PROFILE: &str = "https://bgxiong.local/vendor-adapter/v2/profiles/music-v1/";

#[test]
fn registered_music_schemas_have_frozen_digests_and_reject_legacy_fields() {
    let protocol: Value = serde_json::from_str(include_str!(
        "../../../protocol/vendor-adapter-protocol.json"
    ))
    .unwrap();
    let cases = [
        (
            "generate",
            include_bytes!("../../../profiles/music-v1/generate.input.schema.json").as_slice(),
            json!({"prompt":"Quiet piano"}),
        ),
        (
            "cover",
            include_bytes!("../../../profiles/music-v1/cover.input.schema.json").as_slice(),
            json!({"sourceAudio":"source","prompt":"Jazz"}),
        ),
        (
            "extend",
            include_bytes!("../../../profiles/music-v1/extend.input.schema.json").as_slice(),
            json!({"sourceAudio":"source","startSec":12}),
        ),
        (
            "repaint",
            include_bytes!("../../../profiles/music-v1/repaint.input.schema.json").as_slice(),
            json!({"sourceAudio":"source","startSec":0,"endSec":12}),
        ),
        (
            "extract",
            include_bytes!("../../../profiles/music-v1/extract.input.schema.json").as_slice(),
            json!({"sourceAudio":"source","tracks":["drums"]}),
        ),
        (
            "lego",
            include_bytes!("../../../profiles/music-v1/lego.input.schema.json").as_slice(),
            json!({"sourceAudio":"source","tracks":["bass"]}),
        ),
        (
            "complete",
            include_bytes!("../../../profiles/music-v1/complete.input.schema.json").as_slice(),
            json!({"sourceAudio":"source","tracks":["bass","drums"]}),
        ),
    ];
    let registry = SchemaRegistry::register(
        cases
            .iter()
            .map(|(operation, bytes, _)| {
                (
                    format!("{PROFILE}{operation}.input.schema.json"),
                    core::str::from_utf8(bytes).unwrap().to_owned(),
                    hash_bytes(bytes),
                )
            })
            .collect(),
    )
    .unwrap();
    for (operation, bytes, mut input) in cases {
        let id = format!("{PROFILE}{operation}.input.schema.json");
        let published = protocol["standardProfiles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["operationId"] == format!("std/music.{operation}"))
            .unwrap();
        assert_eq!(published["inputSchema"]["digest"], hash_bytes(bytes));
        assert_eq!(published["inputSchema"]["id"], id);
        input["schemaVersion"] = json!(1);
        registry.validate(&id, &input).unwrap();
        input["output_rel_path"] = json!("legacy.mp3");
        assert!(registry.validate(&id, &input).is_err());
    }
    let generate = format!("{PROFILE}generate.input.schema.json");
    for invalid in [
        json!({"schemaVersion":1,"prompt":"   "}),
        json!({"schemaVersion":1,"lyrics":"verse","instrumental":true}),
    ] {
        assert!(registry.validate(&generate, &invalid).is_err());
    }
}
