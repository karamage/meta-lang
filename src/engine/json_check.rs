//! Structured JSON file assertions (`json "path.json" { ... }`).

use std::path::Path;

use serde_json::Value;

use crate::engine::{Finding, Outcome};
use crate::ir::{CompiledJsonOp, CompiledJsonRule};

pub(super) fn check_json(
    root: &Path,
    spec_rel: &str,
    path: &str,
    rules: &[CompiledJsonRule],
) -> Outcome {
    let full = root.join(path);
    let text = match std::fs::read_to_string(&full) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Outcome::fail(
                format!("`{path}` does not exist"),
                vec![Finding::at(path, None, None, "missing JSON file")],
            );
        }
        Err(e) => {
            return Outcome::fail(
                format!("cannot read `{path}`: {e}"),
                vec![Finding::at(path, None, None, e.to_string())],
            );
        }
    };

    let doc: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => {
            return Outcome::fail(
                format!("`{path}` is not valid JSON"),
                vec![Finding::at(
                    path,
                    Some(e.line()),
                    Some(e.column()),
                    format!("JSON parse error: {e}"),
                )],
            );
        }
    };

    let mut findings = Vec::new();
    for rule in rules {
        let target = select_json(&doc, &rule.selector);
        if let Some(problem) = eval_rule(&rule.selector, target, &rule.op) {
            findings.push(Finding::at(
                spec_rel,
                Some(rule.line),
                None,
                format!("{path}: {problem}"),
            ));
        }
    }

    if findings.is_empty() {
        Outcome::pass(format!(
            "`{path}` satisfies all {} JSON assertion(s)",
            rules.len()
        ))
    } else {
        Outcome::fail(
            format!(
                "{} of {} JSON assertion(s) failed in `{path}`",
                findings.len(),
                rules.len()
            ),
            findings,
        )
    }
}

/// Supports RFC 6901 JSON Pointer (`/a/0/b`) and jq-style dot paths (`.a.b`, `.items[0].name`, `.`).
fn select_json<'a>(doc: &'a Value, selector: &str) -> Option<&'a Value> {
    let sel = selector.trim();
    if sel.is_empty() || sel == "." || sel == "/" {
        return Some(doc);
    }
    if sel.starts_with('/') {
        return doc.pointer(sel);
    }
    let rest = sel.strip_prefix('.').unwrap_or(sel);
    let mut cur = doc;
    for part in rest.split('.') {
        if part.is_empty() {
            continue;
        }
        // Handle `items[0]` or `[0]`
        if let Some((head, brackets)) = part.split_once('[') {
            if !head.is_empty() {
                cur = cur.as_object()?.get(head)?;
            }
            for idx_part in brackets.split('[') {
                let idx_str = idx_part.trim_end_matches(']');
                let idx: usize = idx_str.parse().ok()?;
                cur = cur.as_array()?.get(idx)?;
            }
        } else {
            cur = cur.as_object()?.get(part)?;
        }
    }
    Some(cur)
}

fn eval_rule(sel: &str, val: Option<&Value>, op: &CompiledJsonOp) -> Option<String> {
    match op {
        CompiledJsonOp::Exists => {
            if val.is_none() {
                Some(format!("expected `{sel}` to exist, but it is missing"))
            } else {
                None
            }
        }
        CompiledJsonOp::Absent => val.map(|v| format!("expected `{sel}` to be absent, found {v}")),
        CompiledJsonOp::Eq(want) => match val {
            None => Some(format!("expected `{sel}` == {want}, but path is missing")),
            Some(got) if got == want => None,
            Some(got) => Some(format!("expected `{sel}` == {want}, got {got}")),
        },
        CompiledJsonOp::Ne(unwanted) => match val {
            None => None,
            Some(got) if got != unwanted => None,
            Some(got) => Some(format!("expected `{sel}` != {unwanted}, got {got}")),
        },
        CompiledJsonOp::Lt(n) => cmp_num(sel, val, *n, "<", |a, b| a < b),
        CompiledJsonOp::Le(n) => cmp_num(sel, val, *n, "<=", |a, b| a <= b),
        CompiledJsonOp::Gt(n) => cmp_num(sel, val, *n, ">", |a, b| a > b),
        CompiledJsonOp::Ge(n) => cmp_num(sel, val, *n, ">=", |a, b| a >= b),
        CompiledJsonOp::Contains(sub) => match val {
            None => Some(format!(
                "expected `{sel}` to contain {sub:?}, but path is missing"
            )),
            Some(Value::String(s)) if s.contains(sub.as_str()) => None,
            Some(Value::Array(arr)) if arr.iter().any(|x| x.as_str() == Some(sub.as_str())) => None,
            Some(got) => Some(format!("expected `{sel}` to contain {sub:?}, got {got}")),
        },
        CompiledJsonOp::Matches(pat) => match val {
            None => Some(format!(
                "expected `{sel}` to match {}, but path is missing",
                pat.source
            )),
            Some(Value::String(s)) if pat.regex.is_match(s) => None,
            Some(got) => Some(format!(
                "expected `{sel}` to match {}, got {got}",
                pat.source
            )),
        },
        CompiledJsonOp::HasKey(key) => match val {
            None => Some(format!(
                "expected object at `{sel}` with key {key:?}, but path is missing"
            )),
            Some(Value::Object(map)) if map.contains_key(key) => None,
            Some(Value::Object(_)) => Some(format!("`{sel}` is missing required key {key:?}")),
            Some(got) => Some(format!("expected JSON object at `{sel}`, got {got}")),
        },
        CompiledJsonOp::NotHasKey(key) => match val {
            None => None,
            Some(Value::Object(map)) if !map.contains_key(key) => None,
            Some(Value::Object(_)) => Some(format!("`{sel}` contains forbidden key {key:?}")),
            Some(got) => Some(format!("expected JSON object at `{sel}`, got {got}")),
        },
    }
}

fn cmp_num(
    sel: &str,
    val: Option<&Value>,
    bound: i64,
    op_str: &str,
    pred: impl Fn(f64, f64) -> bool,
) -> Option<String> {
    let Some(v) = val else {
        return Some(format!(
            "expected `{sel}` {op_str} {bound}, but path is missing"
        ));
    };
    let Some(num) = v.as_f64() else {
        return Some(format!(
            "expected numeric value at `{sel}` ({op_str} {bound}), got {v}"
        ));
    };
    if pred(num, bound as f64) {
        None
    } else {
        Some(format!("expected `{sel}` {op_str} {bound}, got {v}"))
    }
}
