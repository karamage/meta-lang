//! Experimental Informal Trace Format (ITF) exporter for `meta-trace/v1` records.
//!
//! Produces ADR-015 JSON traces compatible with Quint's Rust/TypeScript tooling
//! and the VS Code ITF Trace Viewer:
//! <https://apalache-mc.org/docs/adr/015adr-trace.html>
//!
//! Type mapping:
//! - `Int` -> `{"#bigint": "<decimal>"}`
//! - `Bool` -> JSON boolean
//! - `Str` -> JSON string
//! - `List<T>` -> JSON array
//! - `Set<T>` -> `{"#set": [...]}`
//! - `Map<K, V>` -> `{"#map": [[k, v], ...]}`
//! - `Record` -> JSON object
//! - `Enum` -> `{"tag": "<Variant>", "value": {"#tup": []}}`
//! - `Option<T>` -> `{"tag": "Some", "value": <v>}` | `{"tag": "None", "value": {"#tup": []}}`
//! - `Range` -> rejected (not a value type in ITF)

use std::collections::BTreeSet;

use serde_json::{json, Map, Value};

use crate::verify::{RecordedStepKind, TraceRecord, TypedVal};

/// Convert a [`TraceRecord`] into an ADR-015 ITF JSON [`Value`].
///
/// Emits `mbt::actionTaken` and `mbt::nondetPicks` when every step in the trace
/// is an atomic action step so the MBT semantics match Quint's storage layout.
pub fn trace_to_itf_value(record: &TraceRecord) -> Result<Value, String> {
    let mut vars: Vec<String> = record.initial.keys().cloned().collect();
    let all_atomic = record
        .steps
        .iter()
        .all(|s| s.kind == RecordedStepKind::Atomic);

    let all_choice_names: BTreeSet<String> = if all_atomic {
        record
            .steps
            .iter()
            .flat_map(|s| s.choices.iter().map(|c| c.name.clone()))
            .collect()
    } else {
        BTreeSet::new()
    };

    let emit_mbt = all_atomic && !record.steps.is_empty();
    if emit_mbt {
        vars.push("mbt::actionTaken".to_string());
        if !all_choice_names.is_empty() {
            vars.push("mbt::nondetPicks".to_string());
        }
    }

    let none_variant = || json!({ "tag": "None", "value": { "#tup": [] } });

    let mut states = Vec::with_capacity(record.steps.len() + 1);

    // State 0 (initial state).
    let mut s0 = Map::new();
    s0.insert("#meta".to_string(), json!({ "index": 0 }));
    for (k, v) in &record.initial {
        s0.insert(k.clone(), typed_val_to_itf(v)?);
    }
    if emit_mbt {
        s0.insert("mbt::actionTaken".to_string(), Value::String(String::new()));
        if !all_choice_names.is_empty() {
            let mut picks = Map::new();
            for cname in &all_choice_names {
                picks.insert(cname.clone(), none_variant());
            }
            s0.insert("mbt::nondetPicks".to_string(), Value::Object(picks));
        }
    }
    states.push(Value::Object(s0));

    // Subsequent states.
    for (idx, step) in record.steps.iter().enumerate() {
        let Some(post) = &step.state else {
            continue;
        };
        let mut s = Map::new();
        s.insert("#meta".to_string(), json!({ "index": idx + 1 }));
        for (k, v) in post {
            s.insert(k.clone(), typed_val_to_itf(v)?);
        }
        if emit_mbt {
            s.insert(
                "mbt::actionTaken".to_string(),
                Value::String(step.action.clone()),
            );
            if !all_choice_names.is_empty() {
                let mut picks = Map::new();
                for cname in &all_choice_names {
                    let picked = step.choices.iter().find(|c| &c.name == cname);
                    let encoded = match picked {
                        Some(c) => json!({
                            "tag": "Some",
                            "value": typed_val_to_itf(&c.value)?,
                        }),
                        None => none_variant(),
                    };
                    picks.insert(cname.clone(), encoded);
                }
                s.insert("mbt::nondetPicks".to_string(), Value::Object(picks));
            }
        }
        states.push(Value::Object(s));
    }

    let status = if record.outcome.is_violation() || record.outcome.is_eval_error() {
        "violation"
    } else {
        "ok"
    };

    let mut meta = Map::new();
    meta.insert("format".into(), json!("ITF"));
    meta.insert(
        "format-description".into(),
        json!("https://apalache-mc.org/docs/adr/015adr-trace.html"),
    );
    meta.insert(
        "source".into(),
        json!(format!("{} ({})", record.machine, record.source)),
    );
    meta.insert(
        "description".into(),
        json!(format!(
            "Created by meta-lang {} (experimental ITF export)",
            record.tool_version
        )),
    );
    meta.insert("status".into(), json!(status));

    Ok(json!({
        "#meta": Value::Object(meta),
        "vars": vars,
        "states": states,
    }))
}

/// Serialize a [`TraceRecord`] as pretty-printed ADR-015 ITF JSON.
pub fn trace_to_itf_json(record: &TraceRecord) -> Result<String, String> {
    let val = trace_to_itf_value(record)?;
    serde_json::to_string_pretty(&val)
        .map(|s| s + "\n")
        .map_err(|e| format!("failed to serialize ITF JSON: {e}"))
}

fn typed_val_to_itf(v: &TypedVal) -> Result<Value, String> {
    match v {
        TypedVal::Int { value } => Ok(json!({ "#bigint": value })),
        TypedVal::Bool { value } => Ok(Value::Bool(*value)),
        TypedVal::Str { value } => Ok(Value::String(value.clone())),
        TypedVal::Enum { variant, .. } => Ok(json!({
            "tag": variant,
            "value": { "#tup": [] }
        })),
        TypedVal::Option { value } => match value {
            None => Ok(json!({
                "tag": "None",
                "value": { "#tup": [] }
            })),
            Some(inner) => Ok(json!({
                "tag": "Some",
                "value": typed_val_to_itf(inner)?,
            })),
        },
        TypedVal::List { items } => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(typed_val_to_itf(item)?);
            }
            Ok(Value::Array(out))
        }
        TypedVal::Set { items } => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(typed_val_to_itf(item)?);
            }
            Ok(json!({ "#set": out }))
        }
        TypedVal::Map { entries } => {
            let mut pairs = Vec::with_capacity(entries.len());
            for (k, val) in entries {
                pairs.push(Value::Array(vec![
                    typed_val_to_itf(k)?,
                    typed_val_to_itf(val)?,
                ]));
            }
            Ok(json!({ "#map": pairs }))
        }
        TypedVal::Record { fields } => {
            let mut obj = Map::new();
            for (k, val) in fields {
                if k.starts_with('#') {
                    return Err(format!(
                        "cannot export record field `{k}` to ITF: keys starting with `#` are reserved"
                    ));
                }
                obj.insert(k.clone(), typed_val_to_itf(val)?);
            }
            Ok(Value::Object(obj))
        }
        TypedVal::Range { lo, hi } => Err(format!(
            "cannot export Range `{lo}..={hi}` to ITF: ranges have no lossless ITF value representation"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::verify::{NamedTypedVal, RecordedStep, TraceOptions, TraceOutcome, TRACE_SCHEMA_V1};
    use std::collections::BTreeMap;

    #[test]
    fn exports_valid_adr015_itf_with_bigints_sets_maps_enums_options_and_mbt() {
        let mut init = BTreeMap::new();
        init.insert("n".into(), TypedVal::Int { value: "0".into() });
        init.insert(
            "job".into(),
            TypedVal::Enum {
                ty: "Job".into(),
                variant: "Queued".into(),
            },
        );
        init.insert("opt".into(), TypedVal::Option { value: None });
        init.insert(
            "tags".into(),
            TypedVal::Set {
                items: vec![TypedVal::Str { value: "a".into() }],
            },
        );
        init.insert(
            "scores".into(),
            TypedVal::Map {
                entries: vec![(
                    TypedVal::Int { value: "1".into() },
                    TypedVal::Int {
                        value: "9223372036854775807".into(),
                    },
                )],
            },
        );

        let mut s1 = init.clone();
        s1.insert("n".into(), TypedVal::Int { value: "1".into() });
        s1.insert(
            "opt".into(),
            TypedVal::Option {
                value: Some(Box::new(TypedVal::Int { value: "42".into() })),
            },
        );

        let rec = TraceRecord {
            schema: TRACE_SCHEMA_V1.into(),
            source: "verify".into(),
            machine: "Worker".into(),
            req_id: None,
            spec_digest: "sha256:abc".into(),
            tool_version: "0.2.1".into(),
            generator_version: "1".into(),
            options: TraceOptions::default(),
            initial: init,
            steps: vec![RecordedStep {
                kind: RecordedStepKind::Atomic,
                action: "start".into(),
                args: vec![],
                choices: vec![NamedTypedVal {
                    name: "pick".into(),
                    value: TypedVal::Int { value: "7".into() },
                }],
                state: Some(s1),
                label: Some("start() [pick=7]".into()),
            }],
            outcome: TraceOutcome::GoalReached {
                goal: "Done".into(),
            },
        };

        let itf = trace_to_itf_value(&rec).unwrap();
        assert_eq!(itf["#meta"]["format"], "ITF");
        assert_eq!(itf["#meta"]["status"], "ok");
        assert_eq!(itf["states"].as_array().unwrap().len(), 2);
        assert_eq!(itf["states"][0]["n"]["#bigint"], "0");
        assert_eq!(itf["states"][0]["job"]["tag"], "Queued");
        assert_eq!(itf["states"][0]["opt"]["tag"], "None");
        assert_eq!(itf["states"][0]["tags"]["#set"][0], "a");
        assert_eq!(
            itf["states"][0]["scores"]["#map"][0][1]["#bigint"],
            "9223372036854775807"
        );
        assert_eq!(itf["states"][0]["mbt::actionTaken"], "");
        assert_eq!(itf["states"][0]["mbt::nondetPicks"]["pick"]["tag"], "None");
        assert_eq!(itf["states"][1]["mbt::actionTaken"], "start");
        assert_eq!(itf["states"][1]["mbt::nondetPicks"]["pick"]["tag"], "Some");
        assert_eq!(
            itf["states"][1]["mbt::nondetPicks"]["pick"]["value"]["#bigint"],
            "7"
        );
        assert_eq!(itf["states"][1]["opt"]["tag"], "Some");
        assert_eq!(itf["states"][1]["opt"]["value"]["#bigint"], "42");
    }

    #[test]
    fn rejects_unrepresentable_range_value() {
        let mut init = BTreeMap::new();
        init.insert(
            "r".into(),
            TypedVal::Range {
                lo: "1".into(),
                hi: "5".into(),
            },
        );
        let rec = TraceRecord {
            schema: TRACE_SCHEMA_V1.into(),
            source: "verify".into(),
            machine: "M".into(),
            req_id: None,
            spec_digest: String::new(),
            tool_version: "0.2.1".into(),
            generator_version: "1".into(),
            options: TraceOptions::default(),
            initial: init,
            steps: vec![],
            outcome: TraceOutcome::Completed,
        };
        let err = trace_to_itf_value(&rec).unwrap_err();
        assert!(err.contains("Range"), "{err}");
    }
}
