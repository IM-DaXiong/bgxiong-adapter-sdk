//! Dynamic model catalog discovery and host-verified snapshot validation.
//!
//! SDK remains strictly platform-neutral: it validates snapshot binding identity,
//! duplicate model IDs, declared operation schema pointers, and read-only probe
//! contracts without referencing any product domain, account, price or billing DTO.
use crate::{capabilities::Binding, package::VerifiedPackage, ContractError, SchemaRegistry};
use bgx_adapter_v2_sdk::CapabilityContractV2;
use serde_json::Value;
use std::collections::BTreeSet;

pub const FEATURE: &str = "dynamic-model-catalog-v1";
pub const KIND: &str = "model_catalog";
pub const MAX_MODELS: usize = 512;
pub const MAX_CATALOG_BYTES: usize = 262_144;

fn invalid(path: &str, reason: &str) -> ContractError {
    ContractError::new("INVALID_INPUT", path, reason)
}

pub fn is_dynamic_contract(contract: &Value) -> bool {
    contract
        .get("modelSource")
        .is_some_and(|v| v["kind"] == "adapterProbe")
}

/// Structural check on capability contract: modelIds and modelSource are mutually exclusive.
pub(crate) fn validate_contract_shape(contract: &Value) -> Result<(), ContractError> {
    let has_static = contract.get("modelIds").is_some_and(|v| !v.is_null());
    let has_dynamic = contract.get("modelSource").is_some_and(|v| !v.is_null());
    if has_static == has_dynamic {
        return Err(ContractError::new(
            "INVALID_PACKAGE",
            "/modelSource",
            "capability contract must declare either static modelIds or dynamic modelSource, never both",
        ));
    }
    if has_dynamic && !is_dynamic_contract(contract) {
        return Err(ContractError::new(
            "INVALID_PACKAGE",
            "/modelSource/kind",
            "only modelSource.kind=adapterProbe is supported",
        ));
    }
    Ok(())
}

/// Validates a host-supplied model catalog snapshot against the verified package,
/// binding, and declared capability contract, returning the ordered unique model IDs.
pub fn validate_snapshot(
    snapshot: &Value,
    package: &VerifiedPackage,
    binding: &Binding,
    contract: &Value,
    operation: &Value,
    registry: &SchemaRegistry,
) -> Result<Vec<String>, ContractError> {
    if serde_json::to_vec(snapshot)
        .map_err(|_| invalid("/modelCatalogSnapshot", "snapshot cannot be serialized"))?
        .len()
        > MAX_CATALOG_BYTES
    {
        return Err(ContractError::new(
            "BUDGET_EXCEEDED",
            "/modelCatalogSnapshot",
            "model catalog snapshot exceeds 256 KiB limit",
        ));
    }
    SchemaRegistry::validate_public("model-catalog-snapshot", snapshot)?;

    if snapshot["bindingId"] != binding.id()
        || snapshot["bindingRevision"] != binding.revision()
        || snapshot["pluginId"] != package.identity().plugin_id
        || snapshot["pluginVersion"] != package.identity().version
        || snapshot["capabilityKey"] != contract["capabilityKey"]
        || snapshot["operationId"] != operation["id"]
        || snapshot["operationVersion"] != operation["version"]
        || snapshot["inputSchemaDigest"] != operation["inputSchema"]["digest"]
    {
        return Err(invalid(
            "/modelCatalogSnapshot",
            "model catalog snapshot identity does not match binding, package or operation",
        ));
    }

    let input_schema_id = operation["inputSchema"]["id"].as_str().unwrap();
    validate_models_array(
        snapshot["models"].as_array().unwrap(),
        input_schema_id,
        registry,
    )
}

/// Validates a `probe(kind=model_catalog)` request against the package's discovered
/// capability contracts without requiring any pre-selected `modelId`.
pub fn validate_probe_request(
    contracts: &[CapabilityContractV2],
    binding: &Binding,
    package: &VerifiedPackage,
    request: &Value,
) -> Result<(Value, Value, SchemaRegistry), ContractError> {
    if !package.enabled_features().contains(FEATURE) {
        return Err(ContractError::new(
            "UNSUPPORTED_FEATURE",
            "/kind",
            "dynamic-model-catalog-v1 feature was not negotiated",
        ));
    }
    if request["kind"] != KIND {
        return Err(invalid("/kind", "expected probe kind=model_catalog"));
    }
    if request["configuration"] != *binding.configuration() {
        return Err(invalid(
            "/configuration",
            "probe configuration differs from selected binding",
        ));
    }
    SchemaRegistry::public()?.validate_dispatch("probe", "input", request)?;

    for contract in contracts {
        let c = crate::input::as_value(contract)?;
        if !is_dynamic_contract(&c) || c["capabilityKey"] != request["capabilityKey"] {
            continue;
        }
        let Some(op) = c["operations"].as_array().and_then(|ops| {
            ops.iter().find(|op| {
                op["id"] == request["operationId"]
                    && op["version"] == request["operationVersion"]
                    && op["inputSchema"]["digest"] == request["inputSchemaDigest"]
            })
        }) else {
            continue;
        };
        crate::validate_configuration(contract, binding.configuration())?;
        let reg = crate::input::registry(&c)?;
        return Ok((c.clone(), op.clone(), reg));
    }

    Err(invalid(
        "/operationId",
        "no declared dynamic-catalog operation matches probe request",
    ))
}

/// Validates a `probe(kind=model_catalog)` guest result against the operation's input schema.
pub fn validate_probe_result(
    operation: &Value,
    registry: &SchemaRegistry,
    result: &Value,
) -> Result<Vec<String>, ContractError> {
    if serde_json::to_vec(result)
        .map_err(|_| invalid("/models", "probe result cannot be serialized"))?
        .len()
        > MAX_CATALOG_BYTES
    {
        return Err(ContractError::new(
            "BUDGET_EXCEEDED",
            "/models",
            "model catalog probe result exceeds 256 KiB limit",
        ));
    }
    SchemaRegistry::public()?.validate_dispatch("probe", "result", result)?;
    if result["kind"] != KIND {
        return Err(invalid("/kind", "probe result kind must be model_catalog"));
    }
    let input_schema_id = operation["inputSchema"]["id"].as_str().unwrap();
    validate_models_array(
        result["models"].as_array().unwrap(),
        input_schema_id,
        registry,
    )
}

fn validate_models_array(
    models: &[Value],
    input_schema_id: &str,
    registry: &SchemaRegistry,
) -> Result<Vec<String>, ContractError> {
    if models.len() > MAX_MODELS {
        return Err(ContractError::new(
            "BUDGET_EXCEEDED",
            "/models",
            "model catalog exceeds maximum 512 entries",
        ));
    }
    let mut seen = BTreeSet::new();
    let mut ids = Vec::with_capacity(models.len());
    for entry in models {
        let id = entry["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid("/models/id", "model id must be non-empty"))?;
        if !seen.insert(id.to_owned()) {
            return Err(invalid("/models/id", "duplicate model id in catalog"));
        }
        if let Some(params) = entry.get("parameters").and_then(Value::as_object) {
            for pointer in params.keys() {
                if !pointer.starts_with('/') {
                    return Err(invalid(
                        "/models/parameters",
                        "parameter constraint key must be an RFC6901 JSON Pointer",
                    ));
                }
                registry.input_field_schema(input_schema_id, pointer)?;
            }
        }
        ids.push(id.to_owned());
    }
    Ok(ids)
}
