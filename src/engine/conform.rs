//! Black-box formal conformance engine (`bind cli` & `bind json`) for verified
//! `decision` tables and `machine` state machines, featuring dynamic
//! model-guided stateful trace shrinking.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

use crate::engine::log_validate::{
    fmt_args, validate_response_against_machine, ConformanceLog, FailureKind, CONFORM_LOG_SCHEMA_V1,
};
use crate::engine::process::{self, strip_ansi, Invocation};
use crate::engine::{CommandOutput, Finding, Outcome};
use rayon::prelude::*;

use crate::ir::{fill_placeholders, DecisionConformPlan, MachineConformPlan, Protocol, RunPlan};
use crate::sema::eval::sample_type_domain;
use crate::sema::{satisfies_type, SemanticModel, Ty, Val};
use crate::style::plural;
use crate::verify::{DecisionVector, TraceStep, VerifiedMachine};

pub(super) fn check_decision_conform(
    root: &Path,
    spec_rel: &str,
    plan: &DecisionConformPlan,
    model: &SemanticModel,
) -> Outcome {
    let cwd = match &plan.run.cwd {
        Some(d) => root.join(d),
        None => root.to_path_buf(),
    };
    let timeout = Duration::from_millis(plan.run.timeout_ms);
    // Vectors are independent, so drive them in parallel; results keep table order.
    let results: Vec<Option<(Finding, CommandOutput)>> = plan
        .vectors
        .par_iter()
        .map(|vec| run_vector(vec, plan, spec_rel, &cwd, timeout, model))
        .collect();

    let mut failures = Vec::new();
    let mut first_output = None;
    for (finding, output) in results.into_iter().flatten() {
        failures.push(finding);
        first_output.get_or_insert(output);
    }

    let n = plan.vectors.len();
    if failures.is_empty() {
        return Outcome::pass(format!(
            "all {n} synthesized vector{} matched `{}`",
            plural(n),
            plan.decision_name
        ));
    }
    let mut o = Outcome::fail(
        format!(
            "{} of {n} decision vector{} failed",
            failures.len(),
            plural(n)
        ),
        failures,
    );
    if let Some(cmd_out) = first_output {
        o = o.with_output(cmd_out);
    }
    o
}

/// Drive one test vector through the implementation. `None` means it matched.
fn run_vector(
    vec: &DecisionVector,
    plan: &DecisionConformPlan,
    spec_rel: &str,
    cwd: &Path,
    timeout: Duration,
    model: &SemanticModel,
) -> Option<(Finding, CommandOutput)> {
    let (cmd, stdin) = match plan.protocol {
        Protocol::Cli => {
            let vars: Vec<(String, String)> = vec
                .args
                .iter()
                .map(|(k, v)| (k.clone(), v.to_cli_string()))
                .collect();
            (
                fill_placeholders(&plan.run.cmd, &vars, true),
                plan.run.stdin.clone(),
            )
        }
        Protocol::Json => {
            let args: serde_json::Map<String, serde_json::Value> = vec
                .args
                .iter()
                .map(|(k, v)| (k.clone(), v.to_json()))
                .collect();
            let payload = serde_json::json!({
                "protocol": "meta-decision/v1",
                "decision": plan.decision_name,
                "args": args,
            });
            (plan.run.cmd.clone(), Some(payload.to_string()))
        }
    };
    let out = process::run(&Invocation {
        cmd: &cmd,
        cwd,
        env: &plan.run.env,
        stdin: stdin.as_deref(),
        timeout,
    });
    let fail = |msg: String| {
        Some((
            Finding::at(spec_rel, Some(vec.row_line), None, msg),
            super::command_output(&cmd, &out),
        ))
    };
    let inputs = fmt_args(&vec.args);
    if out.code != Some(0) || out.timed_out || out.spawn_error.is_some() {
        return fail(format!(
            "({inputs}): implementation failed ({})",
            out.describe_exit()
        ));
    }
    let raw = strip_ansi(&out.stdout).trim().to_string();
    let ret_ty = &plan.verified.ret_ty;
    let got = match super::json_check::parse_document(&raw) {
        Ok(j) => Val::from_json(&j, ret_ty, model).or_else(|e| {
            // `{"result": value}` is accepted as an envelope.
            j.get("result")
                .map(|r| Val::from_json(r, ret_ty, model))
                .unwrap_or(Err(e))
        }),
        // CLI adapters may print bare words such as `Approved` or `true`.
        Err(_) if plan.protocol == Protocol::Cli => {
            Val::from_json(&serde_json::Value::String(raw.clone()), ret_ty, model)
        }
        Err(e) => Err(format!("invalid JSON ({e})")),
    };
    match got {
        Ok(v) if v == vec.expected => None,
        Ok(v) => fail(format!(
            "`{}` row {}: ({inputs}) expected `{}`, got `{}`",
            plan.decision_name,
            vec.row_index + 1,
            vec.expected.display(),
            v.display()
        )),
        Err(e) => fail(format!(
            "({inputs}): output {raw:?} is not a `{}`: {e}",
            ret_ty.display()
        )),
    }
}

// ============================================================================
// State Machine Conformance + Model-Guided Delta-Debugging Trace Shrinker
// ============================================================================

#[derive(Clone, Debug)]
struct RawCall {
    action: String,
    args: Vec<(String, Val)>,
}

struct TraceFailure {
    kind: FailureKind,
    failed_step_idx: usize,
    reason: String,
    rendered_steps: Vec<String>,
    cmd_output: Box<CommandOutput>,
    request_json: serde_json::Value,
    response_json: Option<serde_json::Value>,
}

struct TraceEnv<'a> {
    machine: &'a VerifiedMachine,
    protocol: Protocol,
    run: &'a RunPlan,
    cwd: &'a Path,
    timeout: Duration,
    model: &'a SemanticModel,
}

pub(super) fn check_machine_conform(
    root: &Path,
    spec_rel: &str,
    check_line: usize,
    plan: &MachineConformPlan,
    model: &SemanticModel,
    save_failure: Option<&Path>,
) -> Outcome {
    let cwd = match &plan.run.cwd {
        Some(d) => root.join(d),
        None => root.to_path_buf(),
    };
    let env = TraceEnv {
        machine: &plan.machine,
        protocol: plan.protocol,
        run: &plan.run,
        cwd: &cwd,
        timeout: Duration::from_millis(plan.run.timeout_ms),
        model,
    };
    let traces: Vec<(&str, Vec<RawCall>)> = plan
        .machine
        .traces
        .iter()
        .map(|t| {
            let calls = t
                .steps
                .iter()
                .map(|ts: &TraceStep| RawCall {
                    action: ts.action.clone(),
                    args: ts.args.clone(),
                })
                .collect();
            (t.label.as_str(), calls)
        })
        .collect();
    let total_steps: usize = traces.iter().map(|(_, c)| c.len()).sum();

    // Traces are independent processes: run them in parallel, then report the
    // first failure in synthesis order so the result is deterministic.
    let first_failure = traces
        .par_iter()
        .map(|(label, calls)| {
            execute_and_verify_trace(calls, &env)
                .err()
                .map(|f| (*label, calls, f))
        })
        .collect::<Vec<_>>()
        .into_iter()
        .flatten()
        .next();

    let Some((label, original, initial_fail)) = first_failure else {
        let n = traces.len();
        return Outcome::pass(format!(
            "`{}` conformed on {n} synthesized trace{} ({total_steps} transitions)",
            plan.machine.name,
            plural(n)
        ));
    };

    let (calls, fail) = shrink(original, *initial_fail, &env);
    let from = original.len();
    let shrunk = if calls.len() < from {
        format!(
            "shrunk from {from} to {} step{}",
            calls.len(),
            plural(calls.len())
        )
    } else {
        format!("{from} step{}", plural(from))
    };

    let mut reason = fail.reason;
    if let Some(save_path) = save_failure {
        if plan.protocol == Protocol::Json {
            if let Some(resp_json) = &fail.response_json {
                let log = ConformanceLog {
                    schema: CONFORM_LOG_SCHEMA_V1.to_string(),
                    machine: plan.machine.name.clone(),
                    req_id: plan.machine.req_id.clone(),
                    trace_label: Some(label.to_string()),
                    failure_kind: Some(fail.kind),
                    failed_step: Some(fail.failed_step_idx + 1),
                    request: fail.request_json.clone(),
                    response: resp_json.clone(),
                };
                if let Some(parent) = save_path.parent() {
                    if !parent.as_os_str().is_empty() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                }
                let json =
                    serde_json::to_string_pretty(&log).expect("ConformanceLog serializes") + "\n";
                match std::fs::write(save_path, json) {
                    Ok(()) => {
                        reason.push_str(&format!(
                            " (saved conformance log to {})",
                            save_path.display()
                        ));
                    }
                    Err(e) => {
                        reason.push_str(&format!(
                            " (failed to save conformance log to {}: {e})",
                            save_path.display()
                        ));
                    }
                }
            }
        }
    }

    let finding = Finding::at(spec_rel, Some(check_line), None, reason)
        .snippet(fail.rendered_steps.join("\n"));
    Outcome::fail(
        format!(
            "`{}` diverged from the spec on trace `{label}` ({shrunk})",
            plan.machine.name
        ),
        vec![finding],
    )
    .with_output(*fail.cmd_output)
}

/// Model-guided delta debugging: cut the trace at the failing step, delete
/// steps that are not needed to reproduce, then shrink integer arguments.
/// Only candidates that reproduce the same [`FailureKind`] are accepted, so
/// timeouts or broken responses never masquerade as the original model bug.
fn shrink(
    original: &[RawCall],
    initial: TraceFailure,
    env: &TraceEnv<'_>,
) -> (Vec<RawCall>, TraceFailure) {
    const MAX_PROBES: usize = 64;
    let target_kind = initial.kind;
    let probes = std::cell::Cell::new(0usize);
    let try_calls = |c: &[RawCall]| -> Option<TraceFailure> {
        probes.set(probes.get() + 1);
        match execute_and_verify_trace(c, env).err() {
            Some(f) if f.kind == target_kind => Some(*f),
            _ => None,
        }
    };
    let cut = |c: &[RawCall], f: &TraceFailure| c[..=f.failed_step_idx.min(c.len() - 1)].to_vec();

    let mut best = cut(original, &initial);
    let mut best_fail = initial;
    if best.len() < original.len() {
        match try_calls(&best) {
            Some(f) => best_fail = f,
            None => best = original.to_vec(),
        }
    }

    let mut idx = 0;
    while best.len() > 1 && idx < best.len() && probes.get() < MAX_PROBES {
        let mut cand = best.clone();
        cand.remove(idx);
        match try_calls(&cand) {
            Some(f) => {
                best = cut(&cand, &f);
                best_fail = f;
            }
            None => idx += 1,
        }
    }

    for step in 0..best.len() {
        let Some(decl) = env
            .machine
            .decl
            .actions
            .iter()
            .find(|a| a.name.name == best[step].action)
        else {
            continue;
        };
        for arg in 0..best[step].args.len() {
            let Val::Int(cur) = best[step].args[arg].1 else {
                continue;
            };
            let ty = decl
                .params
                .get(arg)
                .and_then(|p| env.model.resolve_type_expr_pure(&p.ty))
                .unwrap_or(Ty::Int);
            let mut candidates: Vec<i64> = sample_type_domain(&ty, env.model, &BTreeSet::new())
                .into_iter()
                .filter_map(|v| match v {
                    Val::Int(n) if n.unsigned_abs() < cur.unsigned_abs() => Some(n),
                    _ => None,
                })
                .collect();
            candidates.sort_by_key(|n| n.unsigned_abs());
            candidates.extend(shrink_int_candidates(cur));
            for n in candidates {
                if probes.get() >= MAX_PROBES {
                    break;
                }
                let v = Val::Int(n);
                if n == cur || !satisfies_type(&v, &ty, env.model).unwrap_or(false) {
                    continue;
                }
                let mut cand = best.clone();
                cand[step].args[arg].1 = v;
                if let Some(f) = try_calls(&cand) {
                    if f.failed_step_idx + 1 == cand.len() {
                        best = cand;
                        best_fail = f;
                        break;
                    }
                }
            }
        }
    }
    (best, best_fail)
}

fn build_request_payload(machine_name: &str, calls: &[RawCall]) -> serde_json::Value {
    let steps_json: Vec<serde_json::Value> = calls
        .iter()
        .map(|c| {
            let mut m = serde_json::Map::new();
            for (k, v) in &c.args {
                m.insert(k.clone(), v.to_json());
            }
            serde_json::json!({
                "action": c.action,
                "args": m,
            })
        })
        .collect();
    serde_json::json!({
        "protocol": "meta-machine/v1",
        "machine": machine_name,
        "steps": steps_json,
    })
}

fn invoke_machine_driver(
    payload: &serde_json::Value,
    env: &TraceEnv<'_>,
) -> (String, process::Output) {
    let payload_str = serde_json::to_string(payload).expect("json");
    let (actual_cmd, stdin_opt) = match env.protocol {
        Protocol::Json => (env.run.cmd.clone(), Some(payload_str)),
        Protocol::Cli => {
            if env.run.cmd.contains("{trace}") {
                let vars = vec![("trace".to_string(), payload_str)];
                (fill_placeholders(&env.run.cmd, &vars, true), None)
            } else {
                (env.run.cmd.clone(), Some(payload_str))
            }
        }
    };
    let out = process::run(&Invocation {
        cmd: &actual_cmd,
        cwd: env.cwd,
        env: &env.run.env,
        stdin: stdin_opt.as_deref(),
        timeout: env.timeout,
    });
    (actual_cmd, out)
}

fn execute_and_verify_trace(
    calls: &[RawCall],
    env: &TraceEnv<'_>,
) -> Result<(), Box<TraceFailure>> {
    let payload = build_request_payload(&env.machine.name, calls);
    let (actual_cmd, out) = invoke_machine_driver(&payload, env);

    if out.code != Some(0) || out.timed_out || out.spawn_error.is_some() {
        return Err(Box::new(TraceFailure {
            kind: FailureKind::DriverError,
            failed_step_idx: calls.len().saturating_sub(1),
            reason: format!(
                "conformance driver `{actual_cmd}` failed ({})",
                out.describe_exit()
            ),
            rendered_steps: vec![format!("driver exited abnormally: {}", out.describe_exit())],
            cmd_output: Box::new(super::command_output(&actual_cmd, &out)),
            request_json: payload,
            response_json: None,
        }));
    }

    let resp: serde_json::Value =
        super::json_check::parse_document(out.stdout.trim()).map_err(|e| {
            Box::new(TraceFailure {
                kind: FailureKind::InvalidResponse,
                failed_step_idx: calls.len().saturating_sub(1),
                reason: format!("conformance driver returned invalid JSON: {e}"),
                rendered_steps: vec![format!("stdout: {}", out.stdout.trim())],
                cmd_output: Box::new(super::command_output(&actual_cmd, &out)),
                request_json: payload.clone(),
                response_json: None,
            })
        })?;

    let call_pairs: Vec<(String, Vec<(String, Val)>)> = calls
        .iter()
        .map(|c| (c.action.clone(), c.args.clone()))
        .collect();

    validate_response_against_machine(
        &env.machine.decl,
        &env.machine.state_fields,
        &env.machine.init_state,
        &call_pairs,
        &resp,
        env.model,
    )
    .map(|_| ())
    .map_err(|vf| {
        Box::new(TraceFailure {
            kind: vf.kind,
            failed_step_idx: vf.failed_step_idx,
            reason: vf.reason,
            rendered_steps: vf.rendered_steps,
            cmd_output: Box::new(super::command_output(&actual_cmd, &out)),
            request_json: payload,
            response_json: Some(resp),
        })
    })
}

fn shrink_int_candidates(n: i64) -> Vec<i64> {
    let mut out = vec![0, 1, -1];
    let mut cur = n / 2;
    while cur != 0 && !out.contains(&cur) {
        out.push(cur);
        cur /= 2;
    }
    if n > 0 {
        out.push(n - 1);
    } else if n < 0 {
        out.push(n + 1);
    }
    out
}
