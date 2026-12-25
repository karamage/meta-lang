//! Reads a recorded concurrent history: one JSON object per call and line.
//!
//! ```json
//! {"process": "c1", "action": "withdraw", "args": {"amount": 60}, "start": 10, "end": 25, "ok": true}
//! {"process": "c2", "start": 12, "end": 14, "ok": true, "state": {"balance": 40}}
//! {"process": "c3", "action": "withdraw", "args": {"amount": 60}, "start": 11, "ok": null}
//! ```
//!
//! A mistake in a history must never read as "no violation", so unknown keys,
//! missing outcomes and overlapping calls of one process are errors.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use super::json_check::parse_document;
use crate::sema::{SemanticModel, Ty, Val};
use crate::syntax::ast::MachineDecl;
use crate::verify::linear::{Call, Outcome};

const KEYS: [&str; 7] = ["process", "action", "args", "start", "end", "ok", "state"];

pub fn parse(text: &str, mac: &MachineDecl, model: &SemanticModel) -> Result<Vec<Call>, String> {
    let mut calls = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        if raw.trim().is_empty() {
            continue;
        }
        let call =
            parse_call(raw, i + 1, mac, model).map_err(|e| format!("line {}: {e}", i + 1))?;
        calls.push(call);
    }
    if calls.is_empty() {
        return Err("the history has no calls, so there is nothing to check".into());
    }
    if calls.iter().all(|c| c.outcome == Outcome::Unknown) {
        return Err("no call in the history has a known outcome, so every order would do".into());
    }
    check_processes(&calls)?;
    Ok(calls)
}

fn parse_call(
    raw: &str,
    line: usize,
    mac: &MachineDecl,
    model: &SemanticModel,
) -> Result<Call, String> {
    let doc = parse_document(raw).map_err(|e| format!("not a JSON object: {e}"))?;
    let obj = doc.as_object().ok_or("expected one JSON object per line")?;
    if let Some(k) = obj.keys().find(|k| !KEYS.contains(&k.as_str())) {
        return Err(format!("unknown key `{k}` (expected {})", KEYS.join(", ")));
    }
    let process = match obj.get("process") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => return Err("`process` must be a string or a number".into()),
    };
    let time = |key: &str| {
        obj.get(key)
            .and_then(Value::as_u64)
            .ok_or_else(|| format!("`{key}` must be a non-negative integer"))
    };
    let start = time("start")?;
    let outcome = match obj.get("ok") {
        Some(Value::Bool(true)) => Outcome::Accepted,
        Some(Value::Bool(false)) => Outcome::Rejected,
        Some(Value::Null) => Outcome::Unknown,
        _ => return Err("`ok` must be true, false, or null when the outcome is unknown".into()),
    };
    let end = match outcome {
        Outcome::Unknown => u64::MAX,
        _ => time("end")?,
    };
    if end < start {
        return Err(format!("the call ends ({end}) before it starts ({start})"));
    }

    let observed = match obj.get("state") {
        None | Some(Value::Null) => BTreeMap::new(),
        Some(Value::Object(fields)) => observed_fields(fields, mac, model)?,
        Some(_) => return Err("`state` must be an object of state fields".into()),
    };
    if outcome == Outcome::Unknown && !observed.is_empty() {
        return Err("a call whose outcome is unknown cannot have observed a `state`".into());
    }

    let (action, args) = match obj.get("action") {
        Some(Value::String(name)) => {
            let empty = Map::new();
            let args = match obj.get("args") {
                None | Some(Value::Null) => &empty,
                Some(Value::Object(m)) => m,
                Some(_) => return Err("`args` must be an object".into()),
            };
            (Some(name.clone()), typed_args(name, args, mac, model)?)
        }
        None | Some(Value::Null) => {
            if obj.contains_key("args") {
                return Err("`args` needs an `action`".into());
            }
            if outcome != Outcome::Accepted || observed.is_empty() {
                return Err(
                    "a call without an `action` is a read: it needs `\"ok\": true` and a `state`"
                        .into(),
                );
            }
            (None, Vec::new())
        }
        Some(_) => return Err("`action` must be a string".into()),
    };
    Ok(Call {
        process,
        action,
        args,
        start,
        end,
        outcome,
        observed,
        line,
    })
}

fn typed_args(
    action: &str,
    args: &Map<String, Value>,
    mac: &MachineDecl,
    model: &SemanticModel,
) -> Result<Vec<(String, Val)>, String> {
    let Some(decl) = mac.actions.iter().find(|a| a.name.name == action) else {
        let known: Vec<&str> = mac.actions.iter().map(|a| a.name.name.as_str()).collect();
        return Err(format!(
            "machine `{}` has no action `{action}` (it has {})",
            mac.name.name,
            known.join(", ")
        ));
    };
    if let Some(extra) = args
        .keys()
        .find(|k| !decl.params.iter().any(|p| p.name.name == **k))
    {
        return Err(format!("`{action}` has no parameter `{extra}`"));
    }
    decl.params
        .iter()
        .map(|p| {
            let name = &p.name.name;
            let raw = args
                .get(name)
                .ok_or_else(|| format!("`{action}` needs an argument `{name}`"))?;
            let ty = model
                .resolve_type_expr_pure(&p.ty)
                .ok_or_else(|| format!("unresolved type for parameter `{name}`"))?;
            let v = Val::from_json_at(raw, &ty, model, &format!("args.{name}"))?;
            Ok((name.clone(), v))
        })
        .collect()
}

fn observed_fields(
    fields: &Map<String, Value>,
    mac: &MachineDecl,
    model: &SemanticModel,
) -> Result<BTreeMap<String, Val>, String> {
    fields
        .iter()
        .map(|(name, raw)| {
            let decl = mac
                .state
                .iter()
                .find(|f| f.name.name == *name)
                .ok_or_else(|| {
                    format!("machine `{}` has no state field `{name}`", mac.name.name)
                })?;
            let ty = model
                .resolve_type_expr_pure(&decl.ty)
                .ok_or_else(|| format!("unresolved type for state field `{name}`"))?;
            // `stock: -1` is what an oversold shop reports. It is a finding, not
            // a malformed history, so refinements are not enforced here.
            let v = Val::from_json_at(raw, &unrefined(&ty), model, &format!("state.{name}"))?;
            Ok((name.clone(), v))
        })
        .collect()
}

fn unrefined(ty: &Ty) -> Ty {
    match ty {
        Ty::Refined { base, .. } => unrefined(base),
        Ty::List(t) => Ty::List(Box::new(unrefined(t))),
        Ty::Set(t) => Ty::Set(Box::new(unrefined(t))),
        Ty::Option(t) => Ty::Option(Box::new(unrefined(t))),
        Ty::Map(k, v) => Ty::Map(Box::new(unrefined(k)), Box::new(unrefined(v))),
        other => other.clone(),
    }
}

/// One process does one thing at a time. Overlap means that two clients share
/// an id or that timestamps come from different clocks.
fn check_processes(calls: &[Call]) -> Result<(), String> {
    let mut by_process: BTreeMap<&str, BTreeSet<(u64, u64, usize)>> = BTreeMap::new();
    for c in calls {
        by_process
            .entry(&c.process)
            .or_default()
            .insert((c.start, c.end, c.line));
    }
    for (process, spans) in by_process {
        let spans: Vec<_> = spans.into_iter().collect();
        for w in spans.windows(2) {
            let ((_, end, first), (start, _, second)) = (w[0], w[1]);
            if end == u64::MAX {
                return Err(format!(
                    "line {second}: process `{process}` made another call after line {first}, whose outcome is unknown; give the client a new `process` after a timeout or crash"
                ));
            }
            if start < end {
                return Err(format!(
                    "line {second}: process `{process}` started a call before its call on line {first} ended; use one `process` per thread or connection"
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(history: &str) -> Result<Vec<Call>, String> {
        let p = crate::syntax::parse(
            r#"
spec s {
  machine Shop {
    state { stock: Int where self in 0..=5 }
    init { stock: 1 }
    action buy(n: Int where self in 1..=5) {
      require stock >= n
      step { stock = stock - n }
    }
  }
}
"#,
        );
        let a = crate::sema::analyze(&p.file, None);
        assert!(a.diagnostics.is_empty(), "{:?}", a.diagnostics);
        parse(history, &a.model.machines[0].1, &a.model)
    }

    #[test]
    fn reads_calls_reads_and_unknown_outcomes() {
        let calls = read(
            r#"{"process": 1, "action": "buy", "args": {"n": 1}, "start": 0, "end": 5, "ok": true}

{"process": "r", "start": 1, "end": 2, "ok": true, "state": {"stock": -1}}
{"process": 2, "action": "buy", "args": {"n": 2}, "start": 0, "ok": null}"#,
        )
        .unwrap();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[0].describe(), "buy(n: 1) → ok");
        // Outside the refinement: kept as evidence, not refused as a bad file.
        assert_eq!(calls[1].describe(), "read { stock: -1 }");
        assert_eq!((calls[1].line, calls[2].outcome), (3, Outcome::Unknown));
    }

    #[test]
    fn a_doubtful_history_is_an_error_never_a_pass() {
        let buy = |rest: &str| {
            format!(r#"{{"process": 1, "action": "buy", "args": {{"n": 1}}, "start": 5, {rest}}}"#)
        };
        for (history, needle) in [
            (String::new(), "no calls"),
            (buy(r#""ok": null"#), "known outcome"),
            (buy(r#""end": 9"#), "`ok` must be"),
            (buy(r#""ok": true"#), "`end` must be"),
            (buy(r#""ok": true, "end": 4"#), "before it starts"),
            (buy(r#""ok": true, "end": 9, "stats": {}"#), "unknown key `stats`"),
            (buy(r#""ok": true, "end": 9, "ok": false"#), "duplicate"),
            (
                buy(r#""ok": true, "end": 9, "state": {"stok": 1}"#),
                "no state field `stok`",
            ),
            (
                r#"{"process": 1, "action": "sell", "start": 0, "end": 1, "ok": true}"#.into(),
                "no action `sell`",
            ),
            (
                r#"{"process": 1, "action": "buy", "args": {"n": 9}, "start": 0, "end": 1, "ok": true}"#.into(),
                "args.n",
            ),
            (
                r#"{"process": 1, "start": 0, "end": 1, "ok": true}"#.into(),
                "is a read",
            ),
            (
                format!("{}\n{}", buy(r#""ok": true, "end": 9"#), buy(r#""ok": true, "end": 9"#)),
                "before its call on line 1 ended",
            ),
            (
                format!(
                    "{}\n{}",
                    buy(r#""ok": null"#),
                    r#"{"process": 1, "action": "buy", "args": {"n": 1}, "start": 8, "end": 9, "ok": true}"#
                ),
                "give the client a new `process`",
            ),
        ] {
            let err = read(&history).expect_err(&history);
            assert!(err.to_lowercase().contains(needle), "{needle:?} not in {err:?}");
        }
    }
}
