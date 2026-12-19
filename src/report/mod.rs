//! Turning reports, formal proof certificates, and compiler diagnostics into
//! text for humans, AI agents, GitHub Actions, and SARIF 2.1.0 consumers.

pub mod agent;
pub mod evidence;
pub mod github;
pub mod human;
pub mod sarif;

use serde_json::json;

use crate::diag::{self, Diagnostic, Source};
use crate::engine::Report;
use crate::ir::Gate;
use crate::style::{paint, Tone};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// Colored, compact terminal output.
    Human,
    /// Plain text written to be fed straight back into a coding agent.
    Agent,
    /// Machine-readable JSON (schema version 1).
    Json,
    /// GitHub Actions workflow commands plus a plain human report.
    Github,
    /// SARIF 2.1.0 JSON for GitHub Code Scanning and IDE viewers.
    Sarif,
    /// One JSON diagnostic object per line (pipeable to `meta contract - --stdin-format json`).
    Ndjson,
}

impl Format {
    pub const NAMES: [&'static str; 6] = ["human", "agent", "json", "github", "sarif", "ndjson"];

    pub fn parse(s: &str) -> Option<Format> {
        Some(match s {
            "human" => Format::Human,
            "agent" => Format::Agent,
            "json" => Format::Json,
            "github" => Format::Github,
            "sarif" => Format::Sarif,
            "ndjson" => Format::Ndjson,
            _ => return None,
        })
    }
}

pub struct RenderOptions {
    pub color: bool,
    pub verbose: bool,
}

pub fn render(report: &Report, format: Format, opts: &RenderOptions) -> String {
    match format {
        Format::Human => human::render(report, opts),
        Format::Agent => agent::render(report),
        Format::Json => serde_json::to_string_pretty(report).expect("report serializes") + "\n",
        Format::Github => {
            let mut s = github::render(report);
            s.push_str(&human::render(
                report,
                &RenderOptions {
                    color: false,
                    verbose: opts.verbose,
                },
            ));
            s
        }
        Format::Sarif => sarif::render(report),
        Format::Ndjson => render_ndjson(report),
    }
}

fn render_ndjson(report: &Report) -> String {
    let mut out = String::new();
    for req in &report.requirements {
        let req_id = req.id.as_deref().unwrap_or("");
        for ch in &req.checks {
            if !matches!(
                ch.status,
                crate::engine::Status::Fail | crate::engine::Status::Warn
            ) {
                continue;
            }
            let severity = match ch.status {
                crate::engine::Status::Fail => "error",
                _ => "warning",
            };
            if ch.findings.is_empty() {
                let row = json!({
                    "severity": severity,
                    "req": req_id,
                    "rule": ch.kind,
                    "label": ch.label,
                    "message": ch.summary,
                    "hint": ch.hint,
                    "adrs": ch.adrs,
                });
                out.push_str(&serde_json::to_string(&row).expect("ndjson"));
                out.push('\n');
            } else {
                for f in &ch.findings {
                    let row = json!({
                        "severity": severity,
                        "req": req_id,
                        "rule": ch.kind,
                        "label": ch.label,
                        "file": f.file,
                        "line": f.line,
                        "column": f.column,
                        "message": f.message,
                        "snippet": f.snippet,
                        "hint": ch.hint,
                        "adrs": ch.adrs,
                    });
                    out.push_str(&serde_json::to_string(&row).expect("ndjson"));
                    out.push('\n');
                }
            }
        }
    }
    out
}

/// Render the `meta verify` formal verification certificate.
pub fn render_verify(
    gate: &Gate,
    spec_rel: &str,
    format: Format,
    color: bool,
    run: &evidence::VerifyRun<'_>,
) -> String {
    let p = &gate.proof;
    match format {
        Format::Json | Format::Ndjson => {
            serde_json::to_string_pretty(&json!({
                "schema": 1,
                "spec": spec_rel,
                "gate": gate.name,
                "tier": gate.tier,
                "verified": true,
                "proof": p,
                "evidence": evidence::evidence_json(gate, spec_rel, run),
            }))
            .expect("json")
                + "\n"
        }
        Format::Sarif => sarif::render_diagnostics(&[], &Source::new(spec_rel, "")),
        Format::Agent => {
            let mut out = format!(
                "SPEC VERIFIED: `{}` (spec {}, tier {})\nSUMMARY: {}\n",
                gate.name,
                spec_rel,
                gate.tier.name(),
                p.summary_line()
            );
            for l in &p.laws {
                out.push_str(&format!("- law {}: {}\n", l.name, l.verdict()));
            }
            for d in &p.decisions {
                out.push_str(&format!("- decision {}: {}\n", d.name, d.verdict()));
            }
            for m in &p.machines {
                out.push_str(&format!(
                    "- machine {}: {}; {} conformance trace(s) synthesized\n",
                    m.name,
                    m.verdict(),
                    m.traces.len()
                ));
            }
            out.push_str(&evidence::agent_followups(gate, run));
            out
        }
        Format::Human | Format::Github => {
            let c = color && format == Format::Human;
            let mut out = format!(
                "{} {}  {}\n\n",
                paint("meta verify", Tone::Accent, c),
                paint(&gate.name, Tone::Strong, c),
                paint(
                    &format!("tier {} · {}", gate.tier.name(), spec_rel),
                    Tone::Dim,
                    c
                )
            );
            let mut rows: Vec<(String, String)> = Vec::new();
            if p.types_checked + p.functions_checked > 0 {
                rows.push((
                    "types".into(),
                    format!(
                        "{} inhabited, {} typechecked",
                        count(p.types_checked, "type"),
                        count(p.functions_checked, "function")
                    ),
                ));
            }
            for l in &p.laws {
                rows.push((format!("law {}", l.name), l.verdict()));
            }
            for d in &p.decisions {
                rows.push((format!("decision {}", d.name), d.verdict()));
            }
            for m in &p.machines {
                rows.push((format!("machine {}", m.name), m.verdict()));
            }
            let width = rows
                .iter()
                .map(|(k, _)| k.chars().count())
                .max()
                .unwrap_or(0);
            for (label, detail) in &rows {
                out.push_str(&format!(
                    "  {} {}  {}\n",
                    paint("✓", Tone::Ok, c),
                    paint(&format!("{label:<width$}"), Tone::Strong, c),
                    paint(detail, Tone::Dim, c)
                ));
            }
            if rows.is_empty() {
                out.push_str(&format!(
                    "  {}\n",
                    paint(
                        "no types, laws, decision tables or machines to verify",
                        Tone::Dim,
                        c
                    )
                ));
            }
            let mut tally = Vec::new();
            for (n, what) in [
                (p.laws.len(), "law"),
                (p.decisions.len(), "decision table"),
                (p.machines.len(), "machine"),
            ] {
                if n > 0 {
                    tally.push(count(n, what));
                }
            }
            tally.push(format!("{:.1}ms", p.duration_us as f64 / 1000.0));
            out.push_str(&format!(
                "\n  {}  {}\n",
                paint("SPEC VERIFIED", Tone::Ok, c),
                paint(&tally.join(" · "), Tone::Dim, c)
            ));
            out
        }
    }
}

fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", plural(n))
}

/// Render compiler diagnostics in the requested format.
pub fn render_diagnostics(
    diags: &[Diagnostic],
    src: &Source,
    format: Format,
    color: bool,
) -> String {
    let errors = diags.iter().filter(|d| d.is_error()).count();
    let warnings = diags.len() - errors;
    match format {
        Format::Json | Format::Ndjson => {
            let items: Vec<_> = diags
                .iter()
                .map(|d| {
                    let (line, column) = src.line_col(d.span.start);
                    let mut v = serde_json::to_value(d).expect("diagnostic serializes");
                    v["file"] = json!(src.name);
                    v["line"] = json!(line);
                    v["column"] = json!(column);
                    v
                })
                .collect();
            serde_json::to_string_pretty(&json!({
                "schema": 1,
                "spec": src.name,
                "compiled": errors == 0,
                "errors": errors,
                "warnings": warnings,
                "diagnostics": items,
            }))
            .expect("json")
                + "\n"
        }
        Format::Sarif => sarif::render_diagnostics(diags, src),
        Format::Github => {
            let mut out = String::new();
            for d in diags {
                let (line, col) = src.line_col(d.span.start);
                let level = if d.is_error() { "error" } else { "warning" };
                let mut msg = d.message.clone();
                if let Some(h) = &d.help {
                    msg.push_str(&format!("\nhelp: {h}"));
                }
                out.push_str(&format!(
                    "::{level} file={},line={line},col={col},title={}::{}\n",
                    github::escape_property(&src.name),
                    github::escape_property(d.code),
                    github::escape_data(&msg)
                ));
            }
            out.push_str(&plain_diagnostics(diags, src, false, errors, warnings));
            out
        }
        Format::Agent => {
            let mut out = String::new();
            if errors > 0 {
                out.push_str(&format!(
                    "SPEC ERROR: the gate spec `{}` failed formal verification or compilation, so the quality gate cannot run.\n\
                     If the spec is protected, stop and report these errors to a human.\n\n",
                    src.name
                ));
            }
            out.push_str(&plain_diagnostics(diags, src, false, errors, warnings));
            out
        }
        Format::Human => plain_diagnostics(diags, src, color, errors, warnings),
    }
}

fn plain_diagnostics(
    diags: &[Diagnostic],
    src: &Source,
    color: bool,
    errors: usize,
    warnings: usize,
) -> String {
    let mut out = String::new();
    for d in diags {
        out.push_str(&diag::render(d, src, color));
        out.push('\n');
    }
    if errors > 0 {
        let w = if warnings > 0 {
            format!("; {warnings} warning{}", plural(warnings))
        } else {
            String::new()
        };
        out.push_str(&crate::style::paint(
            &format!(
                "error: could not compile `{}` due to {errors} error{}{w}\n",
                src.name,
                plural(errors)
            ),
            crate::style::Tone::Error,
            color,
        ));
    }
    out
}

pub use crate::style::plural;
