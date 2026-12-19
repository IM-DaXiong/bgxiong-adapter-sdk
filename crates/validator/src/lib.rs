//! Platform-neutral native validation. No filesystem, network or application state.
mod canonical;
pub mod capabilities;
pub mod context;
pub mod form_options;
pub mod identity;
pub mod image_projection;
mod input;
pub mod interaction;
pub mod media;
pub mod media_projection;
pub mod media_target_range_repair;
pub mod media_target_selection;
pub mod model_catalog;
pub mod operation_input;
pub mod operation_preflight;
pub mod package;
pub mod result;
pub mod schema_registry;
pub mod singing;
pub mod submission_resolution;
pub mod usage;
pub mod video_speech;
pub mod video_target_keyframes;

pub use context::{ContractError, ValidatedOperationInput};
pub use result::{validate_response, validate_result, validate_task_input};
pub use schema_registry::{
    hash_bytes, public_registry_compile_count, return_fragment_compile_count, SchemaRegistry,
};

pub fn validate_contract(
    contract: &bgx_adapter_v2_sdk::CapabilityContractV2,
) -> Result<(), ContractError> {
    input::validate_contract(contract)?;
    media::validate_slots(&serde_json::to_value(contract).unwrap())
}
pub fn validate_configuration(
    contract: &bgx_adapter_v2_sdk::CapabilityContractV2,
    configuration: &serde_json::Value,
) -> Result<(), ContractError> {
    validate_contract(contract)?;
    let c = serde_json::to_value(contract)
        .map_err(|_| ContractError::new("INVALID_PACKAGE", "/", "contract cannot be encoded"))?;
    input::registry(&c)?.validate(
        c["configurationSchema"]["id"].as_str().unwrap(),
        configuration,
    )
}

/// Schema and reference checks. Live leases and source geometry additionally
/// require validate_host_media before a host dispatches network work.
pub fn validate_input(
    contract: &bgx_adapter_v2_sdk::CapabilityContractV2,
    request: &bgx_adapter_v2_sdk::OperationSubmitV2,
) -> Result<ValidatedOperationInput, ContractError> {
    let context = input::validate_input(contract, request)?;
    if context.operation()["id"] == "std/music.repaint" {
        let input = &context.request()["input"];
        if !matches!((input["startSec"].as_f64(), input["endSec"].as_f64()),
            (Some(start), Some(end)) if start < end)
        {
            return Err(ContractError::new(
                "INVALID_INPUT",
                "/input/endSec",
                "music repaint end must follow its start",
            ));
        }
    }
    media::validate_slots(context.contract())?;
    media::validate_references(&context)?;
    interaction::validate_shapes(&context)?;
    singing::validate_input(&context)?;
    Ok(context)
}

pub fn validate_input_with_media(
    contract: &bgx_adapter_v2_sdk::CapabilityContractV2,
    request: &bgx_adapter_v2_sdk::OperationSubmitV2,
    host: &media::MediaValidationContext,
) -> Result<ValidatedOperationInput, ContractError> {
    let context = validate_input(contract, request)?;
    media::validate_host_media(&context, host)?;
    Ok(context)
}

/// Optional UI advice; callers must not use this as an execution gate.
pub use input::ui_diagnostics;
