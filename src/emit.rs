//! `meta compile --emit ...`: alternative outputs generated from a spec.
//!
//! The spec is the single source of truth; documentation and CI wiring are
//! derived from it so they can never drift.

use crate::ir::*;

pub const REPO_URL: &str = "https://github.com/karamage/meta-lang";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Emit {
    Plan,
    Json,
    Markdown,
    GithubActions,
}

impl Emit {
    pub const NAMES: [&'static str; 4] = ["plan", "json", "markdown", "github-actions"];

    pub fn parse(s: &str) -> Option<Emit> {
        Some(match s {
            "plan" => Emit::Plan,
            "json" => Emit::Json,
            "markdown" | "md" => Emit::Markdown,
            "github-actions" | "gha" => Emit::GithubActions,
            _ => return None,
        })
    }
}

pub fn emit(gate: &Gate, spec_rel: &str, what: Emit) -> String {
    match what {
        Emit::Plan => plan(gate, spec_rel),
        Emit::Json => {
            let v = serde_json::json!({ "schema": 1, "spec": spec_rel, "gate": gate });
            serde_json::to_string_pretty(&v).expect("gate serializes") + "\n"
        }
        Emit::Markdown => markdown(gate, spec_rel),
        Emit::GithubActions => github_actions(gate, spec_rel),
    }
}

fn phase(c: &Check) -> &'static str {
    if c.is_ruler() {
        "ruler"
    } else if c.is_exec() {
        "exec"
    } else {
        "static"
    }
}

fn details(c: &Check) -> String {
    match &c.kind {
        CheckKind::Run(p) => timeout_note(p),
        CheckKind::Cases(p) => timeout_note(&p.run),
        CheckKind::Forall(p) => format!("{} runs, seed {}{}", p.runs, p.seed, {
            let t = timeout_note(&p.run);
            if t.is_empty() {
                t
            } else {
                format!(", {t}")
            }
        }),
        _ => String::new(),
    }
}

fn timeout_note(p: &RunPlan) -> String {
    if p.explicit_timeout {
        format!(
            "timeout {}",
            crate::engine::process::fmt_duration(std::time::Duration::from_millis(p.timeout_ms))
        )
    } else {
        String::new()
    }
}

fn protected_list(gate: &Gate, spec_rel: &str) -> Vec<String> {
    let mut v = vec![spec_rel.to_string(), crate::lock::LOCK_FILE.to_string()];
    v.extend(gate.protect.include.iter().cloned());
    v
}

fn plan(gate: &Gate, spec_rel: &str) -> String {
    let mut out = format!(
        "gate {} (tier {}, base {})\n",
        gate.name,
        gate.tier.name(),
        gate.base.as_deref().unwrap_or("HEAD")
    );
    out.push_str(&format!(
        "protected: {}\n",
        protected_list(gate, spec_rel).join(", ")
    ));
    out.push_str(&format!(
        "{} checks in {} requirements\n",
        gate.check_count(),
        gate.requirements.len()
    ));
    for r in &gate.requirements {
        out.push_str(&format!("\n{}  (line {})\n", r.display_name(), r.line));
        for c in &r.checks {
            let d = details(c);
            let mut flags = Vec::new();
            if !d.is_empty() {
                flags.push(d);
            }
            if c.advisory {
                flags.push("advisory".into());
            }
            let flags = if flags.is_empty() {
                String::new()
            } else {
                format!("  [{}]", flags.join(", "))
            };
            out.push_str(&format!("  {:<6} {}{flags}\n", phase(c), c.label));
        }
    }
    out
}

fn md_escape(s: &str) -> String {
    s.replace('|', "\\|")
}

fn markdown(gate: &Gate, spec_rel: &str) -> String {
    let mut out = format!("# {}: Quality Gate Specification\n\n", gate.name);
    out.push_str(&format!(
        "> Generated from [`{spec_rel}`]({spec_rel}) by [meta-lang]({REPO_URL}). Do not edit by hand; change the spec and regenerate.\n\n"
    ));
    out.push_str("| | |\n|---|---|\n");
    out.push_str(&format!("| Tier | `{}` |\n", gate.tier.name()));
    out.push_str(&format!(
        "| Diff base | `{}` |\n",
        gate.base.as_deref().unwrap_or("HEAD")
    ));
    out.push_str(&format!(
        "| Protected (agents may not change) | {} |\n",
        protected_list(gate, spec_rel)
            .iter()
            .map(|p| format!("`{p}`"))
            .collect::<Vec<_>>()
            .join(", ")
    ));
    out.push_str(&format!(
        "| Requirements | {} |\n| Checks | {} |\n\n",
        gate.requirements.iter().filter(|r| !r.synthetic).count(),
        gate.check_count()
    ));

    out.push_str("## Requirements\n\n");
    for r in gate
        .requirements
        .iter()
        .filter(|r| !(r.synthetic && r.id.as_deref() == Some("RULER")))
    {
        let heading = match (&r.id, &r.title) {
            (Some(id), Some(t)) => format!("{id}: {t}"),
            (Some(id), None) => id.clone(),
            (None, Some(t)) => t.clone(),
            (None, None) => format!("Requirement at line {}", r.line),
        };
        out.push_str(&format!("### {heading}\n\n"));
        if let Some(doc) = &r.doc {
            out.push_str(doc.trim());
            out.push_str("\n\n");
        }
        out.push_str("| Check | Phase | If it fails |\n|---|---|---|\n");
        for c in &r.checks {
            out.push_str(&format!(
                "| `{}`{} | {} | {} |\n",
                md_escape(&c.label),
                if c.advisory { " *(advisory)*" } else { "" },
                phase(c),
                md_escape(&c.effective_hint())
            ));
        }
        out.push('\n');
    }
    out.push_str("## Gate integrity\n\n");
    out.push_str("Every run first verifies that the protected files are unchanged since the diff base and match the hashes pinned in `meta.lock`. If they do not, command checks are skipped and the gate fails.\n");
    out
}

fn github_actions(gate: &Gate, spec_rel: &str) -> String {
    let base_note = gate.base.as_deref().unwrap_or("HEAD");
    format!(
        r#"# Generated by `meta compile {spec_rel} --emit github-actions`.
name: quality-gate

on:
  pull_request:
  push:
    branches: [main]

jobs:
  gate:
    name: meta check ({name})
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0 # the gate diffs against the base branch

      - uses: dtolnay/rust-toolchain@stable

      - name: Install meta
        run: cargo install --locked --git {REPO_URL} meta-lang

      - name: Quality gate
        run: |
          BASE="{base_note}"
          if [ -n "${{{{ github.base_ref }}}}" ]; then BASE="origin/${{{{ github.base_ref }}}}"; fi
          meta check {spec_rel} --format github --base "$BASE"
"#,
        name = gate.name,
    )
}
