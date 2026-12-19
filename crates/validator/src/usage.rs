use crate::{ContractError, SchemaRegistry};
use serde_json::Value;
use std::collections::BTreeSet;

pub fn validate_usage(value: &Value, namespace: &str) -> Result<(), ContractError> {
    if value.is_null() {
        return Ok(());
    }
    SchemaRegistry::validate_public("usage", value)?;
    let protocol = crate::identity::protocol();
    let mut measurements = BTreeSet::new();
    for measurement in value["measurements"].as_array().unwrap() {
        for (field, list) in [("metric", "metrics"), ("unit", "units")] {
            let name = measurement[field].as_str().unwrap();
            if !protocol["usageNames"][list]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == name)
                && !name.split_once('/').is_some_and(|(owner, key)| {
                    owner == namespace && !key.is_empty() && !key.contains('/')
                })
            {
                return Err(ContractError::new(
                    "INVALID_INPUT",
                    field,
                    "usage name is neither public nor in the verified publisher namespace",
                ));
            }
        }
        if !measurements.insert((
            measurement["metric"].as_str().unwrap(),
            measurement["unit"].as_str().unwrap(),
        )) {
            return Err(ContractError::new(
                "INVALID_INPUT",
                "/usage",
                "duplicate measurement identity in a usage snapshot",
            ));
        }
    }
    Ok(())
}

/// Prepare optional telemetry before validating the rest of a submit/query receipt.
pub fn normalize_result_usage(result: &mut Value, operation_id: &str) -> bool {
    let Some(fields) = result.as_object_mut() else {
        return false;
    };
    let (owner, _) = operation_id.split_once('/').unwrap_or(("", ""));
    let usage = reported_usage(
        fields.get("usage").unwrap_or(&Value::Null),
        owner,
        !owner.is_empty() && owner != "std",
    );
    if fields.get("usage") == Some(&usage) {
        return false;
    }
    fields.insert("usage".into(), usage);
    true
}

/// Convert vendor telemetry to a ledger snapshot without making it a delivery requirement.
pub fn reported_usage(raw: &Value, namespace: &str, allow_extensions: bool) -> Value {
    let Some(rows) = raw["measurements"].as_array() else {
        return Value::Null;
    };
    let names = &crate::identity::protocol()["usageNames"];
    let mut seen = BTreeSet::new();
    let mut accepted = Vec::new();
    for row in rows {
        if row["source"] != "reported" {
            continue;
        }
        let name = |field: &str, list: &str| -> Option<String> {
            let text = row[field].as_str()?.trim();
            if text.is_empty() {
                return None;
            }
            if names[list].as_array()?.iter().any(|v| v == text) {
                return Some(text.to_owned());
            }
            if !allow_extensions {
                return None;
            }
            match text.split_once('/') {
                None => Some(format!("{namespace}/{text}")),
                Some((owner, key))
                    if owner == namespace && !key.is_empty() && !key.contains('/') =>
                {
                    Some(text.to_owned())
                }
                _ => None,
            }
        };
        let (Some(metric), Some(unit)) = (name("metric", "metrics"), name("unit", "units")) else {
            continue;
        };
        let amount = match &row["amount"] {
            Value::String(s) => s.trim().to_owned(),
            Value::Number(n) => n.to_string(),
            _ => continue,
        };
        let item =
            serde_json::json!({"metric":metric,"unit":unit,"amount":amount,"source":"reported"});
        let sample = serde_json::json!({"measurements":[&item]});
        if SchemaRegistry::validate_public("usage", &sample).is_ok() && seen.insert((metric, unit))
        {
            accepted.push(item);
        }
    }
    if accepted.is_empty() {
        Value::Null
    } else {
        serde_json::json!({"measurements":accepted})
    }
}

/// Provider-reported cumulative snapshots replace each other; never sum snapshots.
#[derive(Default)]
pub struct UsageSnapshot {
    current: Option<Value>,
}
impl UsageSnapshot {
    pub fn replace(&mut self, value: &Value, namespace: &str) -> Result<(), ContractError> {
        validate_usage(value, namespace)?;
        if !value.is_null() {
            self.current = Some(value.clone());
        }
        Ok(())
    }
    pub fn current(&self) -> Option<&Value> {
        self.current.as_ref()
    }
}
