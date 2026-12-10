//! SARIF 2.1.0 output (`--format sarif`) for GitHub Code Scanning & IDE viewers.

use serde_json::{json, Value};

use crate::diag::{Diagnostic, Source};
use crate::engine::{Report, Status};

pub fn render(report: &Report) -> String {
    let mut rules = Vec::new();
    let mut results = Vec::new();
    let mut seen_rules = std::collections::BTreeSet::new();

    for req in &report.requirements {
        let req_id = req.id.clone().unwrap_or_else(|| "SPEC".into());
        for check in &req.checks {
            if !matches!(check.status, Status::Fail | Status::Warn) {
                continue;
            }
            let rule_id = format!("{req_id}/{}", check.kind);
            if seen_rules.insert(rule_id.clone()) {
                rules.push(json!({
                    "id": rule_id,
                    "shortDescription": { "text": req.display_name() },
                    "help": { "text": check.hint },
                }));
            }
            let level = if check.status == Status::Fail {
                "error"
            } else {
                "warning"
            };
            if check.findings.is_empty() {
                results.push(json!({
                    "ruleId": rule_id,
                    "level": level,
                    "message": { "text": format!("{}: {}", check.label, check.summary) },
                    "locations": [{
                        "physicalLocation": {
                            "artifactLocation": { "uri": report.spec },
                            "region": { "startLine": check.line.max(1) }
                        }
                    }]
                }));
            } else {
                for f in &check.findings {
                    let uri = f.file.as_deref().unwrap_or(&report.spec);
                    let mut region = serde_json::Map::new();
                    region.insert(
                        "startLine".into(),
                        json!(f.line.unwrap_or(check.line).max(1)),
                    );
                    if let Some(col) = f.column {
                        region.insert("startColumn".into(), json!(col.max(1)));
                    }
                    results.push(json!({
                        "ruleId": rule_id,
                        "level": level,
                        "message": { "text": format!("{} (fix: {})", f.message, check.hint) },
                        "locations": [{
                            "physicalLocation": {
                                "artifactLocation": { "uri": uri },
                                "region": Value::Object(region)
                            }
                        }]
                    }));
                }
            }
        }
    }

    let doc = json!({
        "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
        "version": "2.1.0",
        "runs": [{
            "tool": {
                "driver": {
                    "name": "meta-lang",
                    "version": env!("CARGO_PKG_VERSION"),
                    "informationUri": "https://github.com/karamage/meta-lang",
                    "rules": rules,
                }
            },
            "results": results,
        }]
    });
    serde_json::to_string_pretty(&doc).expect("sarif json") + "\n"
}

pub fn render_diagnostics(diags: &[Diagnostic], src: &Source) -> String {
    let mut rules = Vec::new();
    let mut results = Vec::new();
    let mut seen = std::collections::BTreeSet::new();

    for d in diags {
        if seen.insert(d.code) {
            rules.push(json!({
                "id": d.code,
                "shortDescription": { "text": d.message },
            }));
        }
        let (line, col) = src.line_col(d.span.start);
        let level = if d.is_error() { "error" } else { "warning" };
        let mut msg = d.message.clone();
        for n in &d.notes {
            msg.push('\n');
            msg.push_str(n);
        }
        if let Some(h) = &d.help {
            msg.push_str(&format!("\nhelp: {h}"));
        }
        results.push(json!({
            "ruleId": d.code,
            "level": level,
            "message": { "text": msg },
            "locations": [{
                "physicalLocation": {
                    "artifactLocation": { "uri": src.name },
                    "region": {
                        "startLine": line.max(1),
                        "startColumn": col.max(1),
                    }
                }
            }]
        }));
    }

    let doc = json!({
        "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
        "version": "2.1.0",
        "runs": [{
            "tool": {
                "driver": {
                    "name": "meta-lang",
                    "version": env!("CARGO_PKG_VERSION"),
                    "informationUri": "https://github.com/karamage/meta-lang",
                    "rules": rules,
                }
            },
            "results": results,
        }]
    });
    serde_json::to_string_pretty(&doc).expect("sarif json") + "\n"
}
