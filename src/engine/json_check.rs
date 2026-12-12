//! Structured JSON file assertions (`json "path.json" { ... }`).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::OnceLock;

use serde_json::Value;

use crate::engine::{Finding, Outcome};
use crate::ir::{CheckKind, CompiledJsonOp, CompiledJsonRule, Gate, JsonContractPlan};
use crate::sema::{eval_expr, EvalCtx, SemanticModel, Val};

/// One lazy snapshot per path and gate run. Parallel rules never disagree
/// because the report was regenerated between two reads.
pub(super) struct Documents<'a> {
    root: &'a Path,
    files: BTreeMap<&'a str, OnceLock<Result<Value, Box<Outcome>>>>,
}

impl<'a> Documents<'a> {
    pub(super) fn new(gate: &'a Gate, root: &'a Path) -> Self {
        let files = gate
            .requirements
            .iter()
            .flat_map(|r| &r.checks)
            .filter_map(|c| {
                let path = match &c.kind {
                    CheckKind::Json { path, .. } => path,
                    CheckKind::JsonContract(plan) => &plan.path,
                    _ => return None,
                };
                Some((path.as_str(), OnceLock::new()))
            })
            .collect();
        Self { root, files }
    }

    fn get(&self, path: &str) -> Result<&Value, &Outcome> {
        self.files[path]
            .get_or_init(|| read_json(self.root, path))
            .as_ref()
            .map_err(Box::as_ref)
    }
}

pub(super) fn check_json(
    docs: &Documents<'_>,
    spec_rel: &str,
    path: &str,
    rules: &[CompiledJsonRule],
) -> Outcome {
    let doc = match docs.get(path) {
        Ok(doc) => doc,
        Err(o) => return o.clone(),
    };
    let mut findings = Vec::new();
    for rule in rules {
        let target = select_json(doc, &rule.selector);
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

// serde_json::Value normally keeps only the last occurrence of a key.
// Reject ambiguity before applying selectors, even inside nested arrays.
struct Document(Value);

impl<'de> serde::Deserialize<'de> for Document {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        de.deserialize_any(DocumentVisitor)
    }
}

struct DocumentVisitor;

impl<'de> serde::de::Visitor<'de> for DocumentVisitor {
    type Value = Document;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a JSON value with unique object keys")
    }

    fn visit_map<M: serde::de::MapAccess<'de>>(self, mut map: M) -> Result<Document, M::Error> {
        let mut object = serde_json::Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if object.contains_key(&key) {
                return Err(serde::de::Error::custom("duplicate JSON object key"));
            }
            object.insert(key, map.next_value::<Document>()?.0);
        }
        Ok(Document(Value::Object(object)))
    }

    fn visit_seq<S: serde::de::SeqAccess<'de>>(self, mut seq: S) -> Result<Document, S::Error> {
        let mut array = Vec::new();
        while let Some(value) = seq.next_element::<Document>()? {
            array.push(value.0);
        }
        Ok(Document(Value::Array(array)))
    }

    fn visit_unit<E>(self) -> Result<Document, E> {
        Ok(Document(Value::Null))
    }
    fn visit_str<E>(self, v: &str) -> Result<Document, E> {
        Ok(Document(v.into()))
    }
    fn visit_bool<E>(self, v: bool) -> Result<Document, E> {
        Ok(Document(v.into()))
    }
    fn visit_i64<E>(self, v: i64) -> Result<Document, E> {
        Ok(Document(v.into()))
    }
    fn visit_u64<E>(self, v: u64) -> Result<Document, E> {
        Ok(Document(v.into()))
    }
    fn visit_f64<E>(self, v: f64) -> Result<Document, E> {
        Ok(Document(v.into()))
    }
}

pub(super) fn parse_document(text: &str) -> Result<Value, serde_json::Error> {
    serde_json::from_str::<Document>(text).map(|doc| doc.0)
}

fn read_json(root: &Path, path: &str) -> Result<Value, Box<Outcome>> {
    let full = root.join(path);
    let text = match std::fs::read_to_string(&full) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(Box::new(Outcome::fail(
                format!("`{path}` does not exist"),
                vec![Finding::at(path, None, None, "missing JSON file")],
            )));
        }
        Err(e) => {
            return Err(Box::new(Outcome::fail(
                format!("cannot read `{path}`: {e}"),
                vec![Finding::at(path, None, None, e.to_string())],
            )));
        }
    };

    let doc = match parse_document(&text) {
        Ok(v) => v,
        Err(e) => {
            return Err(Box::new(Outcome::fail(
                format!("`{path}` is not valid JSON"),
                vec![Finding::at(
                    path,
                    Some(e.line()),
                    Some(e.column()),
                    format!("JSON parse error: {e}"),
                )],
            )));
        }
    };

    Ok(doc)
}

pub(super) fn check_contract(
    docs: &Documents<'_>,
    spec_rel: &str,
    plan: &JsonContractPlan,
    model: &SemanticModel,
) -> Outcome {
    let path = &plan.path;
    let doc = match docs.get(path) {
        Ok(doc) => doc,
        Err(o) => return o.clone(),
    };
    let at = format!("{path}#{}", plan.pointer);
    let fail = |why: &str| {
        Outcome::fail(
            format!("{at}: {why}"),
            vec![Finding::at(path, None, None, format!("{at}: {why}"))],
        )
    };
    let Some(value) = doc.pointer(&plan.pointer) else {
        return fail("JSON Pointer does not resolve");
    };
    let items = if plan.each {
        match value.as_array() {
            Some(arr) if !arr.is_empty() => arr.as_slice(),
            _ => return fail("expected a non-empty array for 'each'"),
        }
    } else {
        std::slice::from_ref(value)
    };
    let mut findings = Vec::new();
    let mut failed = 0;
    for (i, item) in items.iter().enumerate() {
        let location = if plan.each {
            format!("{at}/{i}")
        } else {
            at.clone()
        };
        let value = match Val::from_json_at(item, &plan.ty, model, &location) {
            Ok(v) => v,
            Err(msg) => {
                findings.push(Finding::at(path, None, None, msg));
                failed += 1;
                continue;
            }
        };
        let mut ctx = EvalCtx::new(model);
        ctx.vars.insert(plan.binding.clone(), value);
        let before = findings.len();
        for assertion in &plan.ensures {
            let reason = match eval_expr(&assertion.expr, &ctx) {
                Ok(Val::Bool(true)) => continue,
                Ok(Val::Bool(false)) => "false".into(),
                Ok(_) => "expected Bool".into(),
                Err(e) => e.message,
            };
            findings.push(Finding::at(
                spec_rel,
                Some(assertion.line),
                None,
                format!("{location}: ensure {} ({reason})", assertion.source),
            ));
        }
        failed += usize::from(findings.len() != before);
    }
    let n = items.len();
    if failed == 0 {
        Outcome::pass(format!(
            "{at}: {n} value(s) satisfy {} and {} condition(s) each",
            plan.ty.display(),
            plan.ensures.len()
        ))
    } else {
        Outcome::fail(
            format!("{at}: {failed} of {n} value(s) failed the contract"),
            findings,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diag::Source;
    use crate::engine::Status;

    fn check(spec: &str, text: &str) -> Vec<Outcome> {
        let compiled = crate::compile::compile(&Source::new("gate.meta", spec));
        assert!(!compiled.has_errors(), "{:?}", compiled.diagnostics);
        let gate = compiled.gate.unwrap();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("report.json"), text).unwrap();
        let docs = Documents::new(&gate, dir.path());
        gate.requirements
            .iter()
            .flat_map(|r| &r.checks)
            .filter_map(|c| match &c.kind {
                CheckKind::JsonContract(plan) => {
                    Some(check_contract(&docs, "gate.meta", plan, &gate.model))
                }
                _ => None,
            })
            .collect()
    }

    const RELEASE: &str = include_str!("../../examples/release/gate.meta");
    const REPORT: &str = include_str!("../../examples/release/report.json");

    #[test]
    fn release_policy_checks_every_item_and_cross_item_coverage() {
        let good = check(RELEASE, REPORT);
        assert_eq!(good.len(), 2);
        assert!(good.iter().all(|o| o.status == Status::Pass));
        let bad = check(RELEASE, &REPORT.replace(": 2,", ": 1,"));
        assert_eq!(bad[0].status, Status::Fail);
        let finding = &bad[0].findings[0];
        assert!(finding
            .message
            .contains("#/deployments/1: ensure d.approvals"));
        assert_eq!(finding.file.as_deref(), Some("gate.meta"));
        assert_eq!(
            finding.line.unwrap(),
            RELEASE
                .lines()
                .position(|l| l.contains("ensure d.approvals"))
                .unwrap()
                + 1
        );
        let missing = check(RELEASE, &REPORT.replace("Production", "Preview"));
        assert_eq!(missing[0].status, Status::Pass);
        assert_eq!(missing[1].status, Status::Fail);
    }

    #[test]
    fn malformed_or_empty_evidence_never_passes_each() {
        for text in [
            "{",
            "{}",
            r#"{"deployments":[]}"#,
            r#"{"deployments":false}"#,
            r#"{"deployments":[{}]}"#,
        ] {
            assert_eq!(check(RELEASE, text)[0].status, Status::Fail, "{text}");
        }
        for value in ["-1", "2.5", "null", r#""two""#] {
            let bad = check(RELEASE, &REPORT.replace(": 2,", &format!(": {value},")));
            for o in bad {
                assert_eq!(o.status, Status::Fail);
                assert!(o.findings[0].message.contains("#/deployments/1/approvals"));
            }
        }
    }

    #[test]
    fn duplicate_keys_fail_even_if_the_last_value_passes() {
        let input = REPORT.replace("\"approvals\": 2", "\"approvals\": 0, \"approvals\": 2");
        let result = check(RELEASE, &input);
        assert!(result[0].findings[0]
            .message
            .contains("duplicate JSON object key"));
    }

    #[test]
    fn escaped_pointers_and_refined_function_arguments() {
        let spec = r#"type Positive = Int where self > 0
fn ok(x: Positive) -> Bool = true
spec x {
    json "report.json" at "/a~1b/~0" as n: Int { ensure ok(n) }
}"#;
        assert_eq!(check(spec, r#"{"a/b":{"~":1}}"#)[0].status, Status::Pass);
        let failed = check(spec, r#"{"a/b":{"~":0}}"#);
        assert_eq!(failed[0].status, Status::Fail);
        assert!(failed[0].findings[0].message.contains("violates Positive"));
    }
}
