//! Turning reports and diagnostics into text for humans, agents and machines.

pub mod agent;
pub mod github;
pub mod human;

use serde_json::json;

use crate::diag::{self, Diagnostic, Source};
use crate::engine::Report;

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
}

impl Format {
    pub const NAMES: [&'static str; 4] = ["human", "agent", "json", "github"];

    pub fn parse(s: &str) -> Option<Format> {
        Some(match s {
            "human" => Format::Human,
            "agent" => Format::Agent,
            "json" => Format::Json,
            "github" => Format::Github,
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
    }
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
        Format::Json => {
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
                    "SPEC ERROR: the gate spec `{}` does not compile, so the quality gate cannot run.\n\
                     The spec is protected; do not edit it to make the gate pass. Stop and report these errors to a human.\n\n",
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

pub fn plural(n: usize) -> &'static str {
    if n == 1 {
        ""
    } else {
        "s"
    }
}
