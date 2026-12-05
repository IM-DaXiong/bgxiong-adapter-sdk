//! Builtin protocol compiles once. Package registries stay private even when names collide.
use bgx_adapter_v2_validator::{
    hash_bytes, public_registry_compile_count, return_fragment_compile_count, SchemaRegistry,
};
use serde_json::{json, Value};
use std::thread;

fn stream_read_call() -> Value {
    json!({"method":"host-http-stream.read","args":{"streamId":"stream-1","maxBytes":32}})
}

fn stream_read_result(byte: u64) -> Value {
    json!({"bytes":[byte],"eof":false})
}

fn schema(kind: &str) -> (String, String, String) {
    let source = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$id": "https://example.test/same-name.schema.json",
        "type": "object",
        "properties": {"kind": {"const": kind}},
        "required": ["kind"],
        "additionalProperties": false
    })
    .to_string();
    let id = "https://example.test/same-name.schema.json".to_owned();
    let digest = hash_bytes(source.as_bytes());
    (id, source, digest)
}

#[test]
fn parallel_first_use_compiles_the_public_registry_once() {
    let mut workers = Vec::new();
    for _ in 0..8 {
        workers.push(thread::spawn(|| {
            SchemaRegistry::public().unwrap();
            SchemaRegistry::validate_public("host-ports", &stream_read_call()).unwrap();
        }));
    }
    for worker in workers {
        worker.join().unwrap();
    }
    assert_eq!(public_registry_compile_count(), 1);
}

#[test]
fn fixed_port_validation_keeps_positions_and_does_not_recompile_per_chunk() {
    let before = return_fragment_compile_count();
    SchemaRegistry::validate_public("host-ports", &stream_read_call()).unwrap();
    SchemaRegistry::validate_fixed_port_return("host-http-stream.read", &stream_read_result(1)).unwrap();
    let warmed = return_fragment_compile_count();
    assert!(warmed - before <= 1, "one pointer compiles at most once");
    for index in 0..654 {
        SchemaRegistry::validate_public("host-ports", &stream_read_call()).unwrap();
        SchemaRegistry::validate_fixed_port_return(
            "host-http-stream.read",
            &stream_read_result((index % 255) as u64),
        )
        .unwrap();
    }
    assert_eq!(return_fragment_compile_count(), warmed);
    assert_eq!(public_registry_compile_count(), 1);

    let rejected_call = SchemaRegistry::validate_public(
        "host-ports",
        &json!({"method":"host-http-stream.read","args":{"streamId":1,"maxBytes":1}}),
    )
    .unwrap_err();
    assert_eq!(rejected_call.code, "INVALID_INPUT");
    assert_eq!(rejected_call.path, "");

    let rejected_result = SchemaRegistry::validate_fixed_port_return(
        "host-http-stream.read",
        &json!({"bytes":[256],"eof":false}),
    )
    .unwrap_err();
    assert_eq!(rejected_result.code, "INVALID_INPUT");
    assert_eq!(rejected_result.path, "/bytes/0");

    SchemaRegistry::validate_fixed_port_return("host-http-stream.close", &Value::Null).unwrap();
    let close_rejected = SchemaRegistry::validate_fixed_port_return(
        "host-http-stream.close",
        &json!({"closed": true}),
    )
    .unwrap_err();
    assert_eq!(close_rejected.code, "INVALID_INPUT");
    assert_eq!(return_fragment_compile_count(), warmed + 1);
}

#[test]
fn separate_packages_keep_same_named_schemas_with_different_definitions() {
    let (id, alpha_source, alpha_digest) = schema("alpha");
    let (_, beta_source, beta_digest) = schema("beta");
    let alpha = SchemaRegistry::register(vec![(id.clone(), alpha_source, alpha_digest)]).unwrap();
    let beta = SchemaRegistry::register(vec![(id.clone(), beta_source, beta_digest)]).unwrap();
    alpha.validate(&id, &json!({"kind":"alpha"})).unwrap();
    beta.validate(&id, &json!({"kind":"beta"})).unwrap();
    assert!(alpha.validate(&id, &json!({"kind":"beta"})).is_err());
    assert!(beta.validate(&id, &json!({"kind":"alpha"})).is_err());
    assert_eq!(public_registry_compile_count(), 1);
}
