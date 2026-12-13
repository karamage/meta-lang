//! Pure offline & live conformance validation for `meta-machine/v1` request/response logs.
//!
//! Shared between live `bind json` conformance testing ([`super::conform`]) and
//! offline log validation (`meta trace --validate-log FILE`), which checks a
//! recorded JSON interaction against the formal machine specification without
//! spawning any external process.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::sema::eval::{eval_expr, EvalCtx};
use crate::sema::{satisfies_type, SemanticModel, Ty, Val};
use crate::syntax::ast::MachineDecl;
use crate::syntax::pretty;
use crate::verify::machine::{atomic_successors, eval_action_expr};

/// Schema identifier for saved `bind json` conformance failure logs.
pub const CONFORM_LOG_SCHEMA_V1: &str = "meta-conformance-log/v1";

/// Classification of a conformance failure so shrinking only accepts candidates
/// that reproduce the same failure kind (never mistaking a timeout or malformed
/// JSON response for a model violation).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    DriverError,
    InvalidResponse,
    InitMismatch,
    IllegalAcceptance,
    IllegalRejection,
    StateMutatedOnReject,
    MissingState,
    IllTypedState,
    InvariantViolation,
    EnsureViolation,
    TransitionViolation,
    StateMismatch,
}

#[derive(Clone, Debug)]
pub struct ValidationFailure {
    pub kind: FailureKind,
    pub failed_step_idx: usize,
    pub reason: String,
    pub rendered_steps: Vec<String>,
}

/// Saved `meta-conformance-log/v1` artifact combining a `meta-machine/v1`
/// request and response with diagnostic context.
#[derive(Clone, Debug, Serialize)]
pub struct ConformanceLog {
    pub schema: String,
    pub machine: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub req_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trace_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure_kind: Option<FailureKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failed_step: Option<usize>,
    pub request: serde_json::Value,
    pub response: serde_json::Value,
}

/// Report returned by offline `meta trace --validate-log FILE`.
#[derive(Clone, Debug, Serialize)]
pub struct OfflineLogReport {
    pub machine: String,
    pub steps_checked: usize,
    pub conformed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure_kind: Option<FailureKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failed_step: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub steps: Vec<String>,
}

/// Pure model validation of a `meta-machine/v1` response JSON against a
/// machine's initial state, guards, types, invariants, `ensure`, `transition`
/// rules, and `step` semantics (allowing any valid `choose` post-state).
pub fn validate_response_against_machine(
    mac: &MachineDecl,
    state_fields: &[(String, Ty)],
    init_state: &BTreeMap<String, Val>,
    calls: &[(String, Vec<(String, Val)>)],
    resp: &serde_json::Value,
    model: &SemanticModel,
) -> Result<Vec<String>, ValidationFailure> {
    let state_ty = Ty::AnonRecord(state_fields.iter().cloned().collect());

    // Optional `init` check if driver reports initial state.
    if let Some(init_json) = resp.get("init") {
        let Val::Record(sut_init) =
            Val::from_json(init_json, &state_ty, model).map_err(|e| ValidationFailure {
                kind: FailureKind::IllTypedState,
                failed_step_idx: 0,
                reason: format!("ill-typed `init` state from driver: {e}"),
                rendered_steps: vec![format!("init JSON: {init_json}")],
            })?
        else {
            unreachable!()
        };
        if &sut_init != init_state {
            return Err(ValidationFailure {
                kind: FailureKind::InitMismatch,
                failed_step_idx: 0,
                reason: format!(
                    "SUT `init` state does not match spec: expected {}, got {}",
                    fmt_state(init_state),
                    fmt_state(&sut_init)
                ),
                rendered_steps: vec![format!(
                    "init -> EXPECTED {}, ACTUAL {}",
                    fmt_state(init_state),
                    fmt_state(&sut_init)
                )],
            });
        }
    }

    let Some(resp_steps) = resp.get("steps").and_then(|s| s.as_array()) else {
        return Err(ValidationFailure {
            kind: FailureKind::InvalidResponse,
            failed_step_idx: calls.len().saturating_sub(1),
            reason: "driver JSON response is missing `\"steps\": [...]` array".into(),
            rendered_steps: vec![format!("response: {resp}")],
        });
    };

    if resp_steps.len() != calls.len() {
        return Err(ValidationFailure {
            kind: FailureKind::InvalidResponse,
            failed_step_idx: resp_steps.len().min(calls.len().saturating_sub(1)),
            reason: format!(
                "driver returned {} step result(s) for {} sent step(s)",
                resp_steps.len(),
                calls.len()
            ),
            rendered_steps: Vec::new(),
        });
    }

    let mut cur_state = init_state.clone();
    let mut rendered = vec![format!("0. init -> {}", fmt_state(&cur_state))];

    for (idx, ((action, args), step_json)) in calls.iter().zip(resp_steps.iter()).enumerate() {
        let step_no = idx + 1;
        let call_str = format!("{action}({})", fmt_args(args));
        let Some(act_decl) = mac.actions.iter().find(|a| a.name.name == *action) else {
            return Err(ValidationFailure {
                kind: FailureKind::InvalidResponse,
                failed_step_idx: idx,
                reason: format!("step {step_no}: unknown action `{action}`"),
                rendered_steps: rendered,
            });
        };

        let failure = |kind: FailureKind, why: String| ValidationFailure {
            kind,
            failed_step_idx: idx,
            reason: format!("step {step_no} ({call_str}): {why}"),
            rendered_steps: rendered.clone(),
        };

        let sut_ok = step_json
            .get("ok")
            .and_then(|v| v.as_bool())
            .ok_or_else(|| {
                failure(
                    FailureKind::InvalidResponse,
                    "expected a Boolean 'ok' field".into(),
                )
            })?;

        // Diagnose illegal acceptance or rejection before inspecting state.
        let atomic = (!act_decl.steps.is_empty())
            .then(|| atomic_successors(act_decl, &cur_state, args, model))
            .transpose()
            .map_err(|e| failure(FailureKind::InvalidResponse, e))?;
        let guard_holds = match &atomic {
            Some(nexts) => !nexts.is_empty(),
            None => match &act_decl.require {
                Some(req) => {
                    eval_action_expr(req, &cur_state, args, None, model)
                        .map_err(|e| failure(FailureKind::InvalidResponse, e))?
                        == Val::Bool(true)
                }
                None => true,
            },
        };
        if !guard_holds && sut_ok {
            let guard = act_decl
                .require
                .as_ref()
                .map(pretty::expr_top)
                .unwrap_or_default();
            rendered.push(format!(
                "{step_no}. {call_str} -> accepted, but `require {guard}` is false here; expected a rejection"
            ));
            return Err(ValidationFailure {
                kind: FailureKind::IllegalAcceptance,
                failed_step_idx: idx,
                reason: format!(
                    "step {step_no}: the implementation accepted `{call_str}` although `require {guard}` is false in {}",
                    fmt_state(&cur_state)
                ),
                rendered_steps: rendered,
            });
        }
        if guard_holds && !sut_ok {
            let err_detail = step_json
                .get("error")
                .and_then(|e| e.as_str())
                .unwrap_or("ok: false");
            rendered.push(format!(
                "{step_no}. {call_str} -> rejected ({err_detail}), but its `require` holds; expected ok"
            ));
            return Err(ValidationFailure {
                kind: FailureKind::IllegalRejection,
                failed_step_idx: idx,
                reason: format!(
                    "step {step_no}: the implementation rejected `{call_str}` ({err_detail}) although its `require` holds in {}",
                    fmt_state(&cur_state)
                ),
                rendered_steps: rendered,
            });
        }

        let sut_state_opt = step_json
            .get("state")
            .map(|sj| Val::from_json(sj, &state_ty, model))
            .transpose()
            .map_err(|e| {
                let mut r = rendered.clone();
                r.push(format!("{step_no}. {call_str} -> ill-typed state ({e})"));
                ValidationFailure {
                    kind: FailureKind::IllTypedState,
                    failed_step_idx: idx,
                    reason: format!("step {step_no} (`{call_str}`): ill-typed `state` JSON: {e}"),
                    rendered_steps: r,
                }
            })?
            .and_then(|v| match v {
                Val::Record(m) => Some(m),
                _ => None,
            });

        if !guard_holds {
            if let Some(ref s_after) = sut_state_opt {
                if s_after != &cur_state {
                    rendered.push(format!(
                        "{step_no}. {call_str} -> rejected (`ok: false`) BUT mutated state to {} (expected unchanged {})",
                        fmt_state(s_after),
                        fmt_state(&cur_state)
                    ));
                    return Err(ValidationFailure {
                        kind: FailureKind::StateMutatedOnReject,
                        failed_step_idx: idx,
                        reason: format!(
                            "state mutated on rejected action at step {step_no}: `{call_str}` changed state despite `ok: false`"
                        ),
                        rendered_steps: rendered,
                    });
                }
            }
            rendered.push(format!(
                "{step_no}. {call_str} -> rejected (guard false, state unchanged)"
            ));
            continue;
        }

        let Some(next_sut) = sut_state_opt else {
            rendered.push(format!(
                "{step_no}. {call_str} -> missing `state` object on `ok: true` response"
            ));
            return Err(ValidationFailure {
                kind: FailureKind::MissingState,
                failed_step_idx: idx,
                reason: format!("step {step_no} (`{call_str}`) omitted `state` in response"),
                rendered_steps: rendered,
            });
        };

        // Check invariants and plain `always` safety properties.
        for inv in &mac.invariants {
            let holds = eval_action_expr(&inv.expr, &next_sut, &[], None, model)
                .map(|v| v == Val::Bool(true))
                .unwrap_or(false);
            if !holds {
                rendered.push(format!(
                    "{step_no}. {call_str} -> {} (VIOLATES invariant `{}`)",
                    fmt_state(&next_sut),
                    inv.name.name
                ));
                return Err(ValidationFailure {
                    kind: FailureKind::InvariantViolation,
                    failed_step_idx: idx,
                    reason: format!(
                        "invariant `{}` violated at step {step_no} after `{call_str}`",
                        inv.name.name
                    ),
                    rendered_steps: rendered,
                });
            }
        }
        for prop in &mac.properties {
            let Some(expr) = prop.formula.as_safety_invariant() else {
                continue;
            };
            let holds = eval_action_expr(expr, &next_sut, &[], None, model)
                .map(|v| v == Val::Bool(true))
                .unwrap_or(false);
            if !holds {
                rendered.push(format!(
                    "{step_no}. {call_str} -> {} (VIOLATES property `{}`)",
                    fmt_state(&next_sut),
                    prop.name.name
                ));
                return Err(ValidationFailure {
                    kind: FailureKind::InvariantViolation,
                    failed_step_idx: idx,
                    reason: format!(
                        "property `{}` violated at step {step_no} after `{call_str}`",
                        prop.name.name
                    ),
                    rendered_steps: rendered,
                });
            }
        }

        // Check `ensure` postcondition.
        if let Some(ens) = &act_decl.ensure {
            let holds = eval_action_expr(ens, &cur_state, args, Some(&next_sut), model)
                .map(|v| v == Val::Bool(true))
                .unwrap_or(false);
            if !holds {
                rendered.push(format!(
                    "{step_no}. {call_str} -> {} (VIOLATES `ensure` postcondition)",
                    fmt_state(&next_sut)
                ));
                return Err(ValidationFailure {
                    kind: FailureKind::EnsureViolation,
                    failed_step_idx: idx,
                    reason: format!(
                        "`ensure` postcondition of `{}` violated at step {step_no}",
                        act_decl.name.name
                    ),
                    rendered_steps: rendered,
                });
            }
        }

        // Check `transition` rules whenever global state changed.
        if !mac.transitions.is_empty() && cur_state != next_sut {
            for rule in &mac.transitions {
                let holds = eval_action_expr(&rule.expr, &cur_state, &[], Some(&next_sut), model)
                    .map(|v| v == Val::Bool(true))
                    .unwrap_or(false);
                if !holds {
                    rendered.push(format!(
                        "{step_no}. {call_str} -> {} (VIOLATES transition `{}`)",
                        fmt_state(&next_sut),
                        rule.name.name
                    ));
                    return Err(ValidationFailure {
                        kind: FailureKind::TransitionViolation,
                        failed_step_idx: idx,
                        reason: format!(
                            "transition rule `{}` violated at step {step_no} after `{call_str}`",
                            rule.name.name
                        ),
                        rendered_steps: rendered,
                    });
                }
            }
        }

        // Check `step { ... }` equality (allowing any valid `choose` post-state).
        if let Some(expected_nexts) = &atomic {
            if !expected_nexts.is_empty() && !expected_nexts.iter().any(|e| e == &next_sut) {
                let expected_next = &expected_nexts[0];
                let diffs: Vec<String> = expected_next
                    .iter()
                    .filter_map(|(k, want)| {
                        let got = next_sut.get(k)?;
                        (got != want).then(|| {
                            format!("`{k}` expected {}, got {}", want.display(), got.display())
                        })
                    })
                    .collect();
                let exp_desc = if expected_nexts.len() == 1 {
                    fmt_state(expected_next)
                } else {
                    format!(
                        "one of {} valid states (e.g. {})",
                        expected_nexts.len(),
                        fmt_state(expected_next)
                    )
                };
                rendered.push(format!(
                    "{step_no}. {call_str} -> EXPECTED {exp_desc}, ACTUAL {}",
                    fmt_state(&next_sut)
                ));
                return Err(ValidationFailure {
                    kind: FailureKind::StateMismatch,
                    failed_step_idx: idx,
                    reason: format!(
                        "state mismatch at step {step_no} (`{call_str}`): {}",
                        diffs.join("; ")
                    ),
                    rendered_steps: rendered,
                });
            }
        }

        rendered.push(format!(
            "{step_no}. {call_str} -> ok {}",
            fmt_state(&next_sut)
        ));
        cur_state = next_sut;
    }

    Ok(rendered)
}

/// Offline validation of a recorded `meta-machine/v1` log file (either wrapped
/// in `meta-conformance-log/v1` or a plain `{ "request": ..., "response": ... }`
/// object) without spawning any external process.
pub fn validate_offline_log(
    raw_json: &str,
    mac: &MachineDecl,
    model: &SemanticModel,
) -> Result<OfflineLogReport, String> {
    let doc = super::json_check::parse_document(raw_json)
        .map_err(|e| format!("invalid conformance log JSON: {e}"))?;
    let Some(obj) = doc.as_object() else {
        return Err("conformance log must be a JSON object".into());
    };
    if obj.get("partial").and_then(|v| v.as_bool()) == Some(true) {
        return Err(
            "partial / mid-session logs are not supported; record from the full initial state"
                .into(),
        );
    }
    if let Some(schema) = obj.get("schema").and_then(|v| v.as_str()) {
        if schema != CONFORM_LOG_SCHEMA_V1 {
            return Err(format!(
                "unsupported conformance log schema `{schema}` (expected `{CONFORM_LOG_SCHEMA_V1}`)"
            ));
        }
    }
    if let Some(mname) = obj.get("machine").and_then(|v| v.as_str()) {
        if mname != mac.name.name {
            return Err(format!(
                "log targets machine `{mname}`, but validating against `{}`",
                mac.name.name
            ));
        }
    }

    let Some(req) = obj.get("request") else {
        return Err("conformance log is missing `\"request\"` object".into());
    };
    let Some(resp) = obj.get("response") else {
        return Err("conformance log is missing `\"response\"` object".into());
    };
    if let Some(proto) = req.get("protocol").and_then(|v| v.as_str()) {
        if proto != "meta-machine/v1" {
            return Err(format!(
                "unsupported request protocol `{proto}` (expected `meta-machine/v1`)"
            ));
        }
    }
    if let Some(mname) = req.get("machine").and_then(|v| v.as_str()) {
        if mname != mac.name.name {
            return Err(format!(
                "request targets machine `{mname}`, but validating against `{}`",
                mac.name.name
            ));
        }
    }
    let Some(req_steps) = req.get("steps").and_then(|v| v.as_array()) else {
        return Err("conformance log `request` is missing `\"steps\": [...]` array".into());
    };

    // Resolve machine state fields and evaluate `init`.
    let mut state_fields = Vec::with_capacity(mac.state.len());
    for f in &mac.state {
        let ty = model
            .resolve_type_expr_pure(&f.ty)
            .ok_or_else(|| format!("unresolved type for state field `{}`", f.name.name))?;
        state_fields.push((f.name.name.clone(), ty));
    }
    let field_map: BTreeMap<&str, &Ty> =
        state_fields.iter().map(|(n, t)| (n.as_str(), t)).collect();
    let empty_ctx = EvalCtx::new(model);
    let mut init_state = BTreeMap::new();
    for (fname, fexpr) in &mac.init {
        let v = eval_expr(fexpr, &empty_ctx).map_err(|e| e.message)?;
        if let Some(fty) = field_map.get(fname.name.as_str()) {
            if !satisfies_type(&v, fty, model).map_err(|e| e.message)? {
                return Err(format!(
                    "model `init` value for `{}` violates type `{}`",
                    fname.name,
                    fty.display()
                ));
            }
        }
        init_state.insert(fname.name.clone(), v);
    }

    // Decode request calls strictly against action parameter types & refinements.
    let mut calls = Vec::with_capacity(req_steps.len());
    for (i, step_val) in req_steps.iter().enumerate() {
        let step_no = i + 1;
        let Some(action) = step_val.get("action").and_then(|v| v.as_str()) else {
            return Err(format!("request step {step_no} is missing string `action`"));
        };
        let Some(act_decl) = mac.actions.iter().find(|a| a.name.name == action) else {
            return Err(format!(
                "request step {step_no} names unknown action `{action}` on machine `{}`",
                mac.name.name
            ));
        };
        let args_obj = step_val
            .get("args")
            .and_then(|v| v.as_object())
            .ok_or_else(|| {
                format!("request step {step_no} (`{action}`) is missing `args` object")
            })?;
        let mut decoded_args = Vec::with_capacity(act_decl.params.len());
        for p in &act_decl.params {
            let pty = model
                .resolve_type_expr_pure(&p.ty)
                .ok_or_else(|| format!("unresolved type for parameter `{}`", p.name.name))?;
            let Some(raw_arg) = args_obj.get(&p.name.name) else {
                return Err(format!(
                    "request step {step_no} (`{action}`) is missing argument `{}`",
                    p.name.name
                ));
            };
            let v = Val::from_json(raw_arg, &pty, model).map_err(|e| {
                format!(
                    "request step {step_no} (`{action}`) argument `{}` is invalid: {e}",
                    p.name.name
                )
            })?;
            decoded_args.push((p.name.name.clone(), v));
        }
        if args_obj.len() != act_decl.params.len() {
            return Err(format!(
                "request step {step_no} (`{action}`) has {} argument(s), expected {}",
                args_obj.len(),
                act_decl.params.len()
            ));
        }
        calls.push((action.to_string(), decoded_args));
    }

    match validate_response_against_machine(mac, &state_fields, &init_state, &calls, resp, model) {
        Ok(steps) => Ok(OfflineLogReport {
            machine: mac.name.name.clone(),
            steps_checked: calls.len(),
            conformed: true,
            failure_kind: None,
            failed_step: None,
            reason: None,
            steps,
        }),
        Err(f) => Ok(OfflineLogReport {
            machine: mac.name.name.clone(),
            steps_checked: calls.len(),
            conformed: false,
            failure_kind: Some(f.kind),
            failed_step: Some(f.failed_step_idx + 1),
            reason: Some(f.reason),
            steps: f.rendered_steps,
        }),
    }
}

pub(super) fn fmt_args(args: &[(String, Val)]) -> String {
    args.iter()
        .map(|(k, v)| format!("{k}: {}", v.display()))
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn fmt_state(state: &BTreeMap<String, Val>) -> String {
    let inner = state
        .iter()
        .map(|(k, v)| format!("{k}: {}", v.display()))
        .collect::<Vec<_>>()
        .join(", ");
    format!("{{ {inner} }}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sema::analyze;
    use crate::syntax::parse;

    fn load_machine(src: &str) -> (SemanticModel, MachineDecl) {
        let p = parse(src);
        assert!(p.diagnostics.is_empty(), "{:?}", p.diagnostics);
        let a = analyze(&p.file, None);
        assert!(a.diagnostics.is_empty(), "{:?}", a.diagnostics);
        let mac = a.model.machines[0].1.clone();
        (a.model, mac)
    }

    #[test]
    fn validates_conforming_violating_mutated_reject_and_choose_logs_offline() {
        let src = r#"
spec s {
  machine Box {
    state { x: Int where self in 0..=10 }
    init { x: 0 }
    action pick() {
      require x == 0
      step {
        choose k in [2, 5]
        x = k
      }
    }
    action close() {
      require x > 0
      step { x = 0 }
    }
  }
}
"#;
        let (model, mac) = load_machine(src);

        // 1. Conforming log choosing the second valid `choose` branch (5) + valid rejection.
        let ok_log = r#"{
          "schema": "meta-conformance-log/v1",
          "machine": "Box",
          "request": {
            "protocol": "meta-machine/v1",
            "machine": "Box",
            "steps": [
              {"action": "close", "args": {}},
              {"action": "pick", "args": {}},
              {"action": "close", "args": {}}
            ]
          },
          "response": {
            "init": {"x": 0},
            "steps": [
              {"ok": false, "state": {"x": 0}},
              {"ok": true, "state": {"x": 5}},
              {"ok": true, "state": {"x": 0}}
            ]
          }
        }"#;
        let rep = validate_offline_log(ok_log, &mac, &model).unwrap();
        assert!(rep.conformed, "{rep:?}");
        assert_eq!(rep.steps_checked, 3);

        // 2. State mutated on rejection -> StateMutatedOnReject.
        let mutated_reject = ok_log.replace(
            r#"{"ok": false, "state": {"x": 0}}"#,
            r#"{"ok": false, "state": {"x": 1}}"#,
        );
        let rep = validate_offline_log(&mutated_reject, &mac, &model).unwrap();
        assert!(!rep.conformed);
        assert_eq!(rep.failure_kind, Some(FailureKind::StateMutatedOnReject));
        assert_eq!(rep.failed_step, Some(1));

        // 3. Duplicate JSON keys rejected before execution.
        let dup_log =
            r#"{"request": {"steps": []}, "request": {"steps": []}, "response": {"steps": []}}"#;
        assert!(validate_offline_log(dup_log, &mac, &model).is_err());

        // 4. Partial mid-session log rejected with explicit reason.
        let partial = r#"{"partial": true, "request": {"steps": []}, "response": {"steps": []}}"#;
        let err = validate_offline_log(partial, &mac, &model).unwrap_err();
        assert!(err.contains("partial"), "{err}");
    }
}
