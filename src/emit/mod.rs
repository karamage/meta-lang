//! `meta compile --emit ...`: multi-target code & specification generation from
//! a verified `.meta` specification.
//!
//! Supported targets:
//! - `plan`: verification certificate + execution plan
//! - `json`: machine-readable Gate IR + ProofCertificate JSON
//! - `markdown` (`md`): living spec with Mermaid `stateDiagram-v2` & truth tables
//! - `tla`: TLA+ (`.tla`) formal specification module for TLC / Apalache
//! - `smt2`: SMT-LIB2 (`.smt2`) proof obligations for Z3 / cvc5
//! - `agent-prompt` (`prompt`): implementation contract prompt for AI coding agents
//! - `github-actions` (`gha`): GitHub Actions CI workflow

use std::collections::{BTreeMap, BTreeSet};

use crate::ir::*;
use crate::sema::{SemanticModel, Ty};
use crate::syntax::ast::{Expr, QuantDomain};
use crate::syntax::pretty;

pub mod coverage;
mod html;
pub mod itf;
mod scaffold;
mod smt;
#[cfg(test)]
mod tests;
mod tla;

pub const REPO_URL: &str = "https://github.com/karamage/meta-lang";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Emit {
    Plan,
    Json,
    Markdown,
    Tla,
    Smt2,
    Dot,
    Html,
    ScaffoldPy,
    ScaffoldTs,
    ScaffoldGo,
    ScaffoldRust,
    AgentPrompt,
    GithubActions,
}

impl Emit {
    pub const NAMES: [&'static str; 13] = [
        "plan",
        "json",
        "markdown",
        "tla",
        "smt2",
        "dot",
        "html",
        "scaffold-py",
        "scaffold-ts",
        "scaffold-go",
        "scaffold-rust",
        "agent-prompt",
        "github-actions",
    ];

    pub fn parse(s: &str) -> Option<Emit> {
        Some(match s {
            "plan" => Emit::Plan,
            "json" => Emit::Json,
            "markdown" | "md" => Emit::Markdown,
            "tla" | "tlaplus" => Emit::Tla,
            "smt2" | "smt" | "smtlib2" => Emit::Smt2,
            "dot" | "graphviz" => Emit::Dot,
            "html" | "explorer" => Emit::Html,
            "scaffold-py" | "scaffold-python" => Emit::ScaffoldPy,
            "scaffold-ts" | "scaffold-typescript" => Emit::ScaffoldTs,
            "scaffold-go" => Emit::ScaffoldGo,
            "scaffold-rust" | "scaffold-rs" => Emit::ScaffoldRust,
            "agent-prompt" | "prompt" | "agent" => Emit::AgentPrompt,
            "github-actions" | "gha" => Emit::GithubActions,
            _ => return None,
        })
    }
}

/// The exported text, and for `tla` / `smt2` what it covers.
pub struct Emitted {
    pub text: String,
    pub coverage: Option<coverage::Coverage>,
}

/// Like [`emit`], also returning what a TLA+ or SMT-LIB export translated.
pub fn emit_with_coverage(gate: &Gate, spec_rel: &str, what: Emit) -> Emitted {
    match what {
        Emit::Tla => {
            let (text, cov) = tla::tla(gate, spec_rel);
            Emitted {
                text,
                coverage: Some(cov),
            }
        }
        Emit::Smt2 => {
            let (text, cov) = smt::smt2(gate, spec_rel);
            Emitted {
                text,
                coverage: Some(cov),
            }
        }
        _ => Emitted {
            text: emit(gate, spec_rel, what),
            coverage: None,
        },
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
        Emit::Tla => tla::tla(gate, spec_rel).0,
        Emit::Dot => dot(gate, spec_rel),
        Emit::Html => html::html(gate, spec_rel),
        Emit::ScaffoldPy => scaffold::scaffold(gate, spec_rel, scaffold::ScaffoldLang::Python),
        Emit::ScaffoldTs => scaffold::scaffold(gate, spec_rel, scaffold::ScaffoldLang::TypeScript),
        Emit::ScaffoldGo => scaffold::scaffold(gate, spec_rel, scaffold::ScaffoldLang::Go),
        Emit::ScaffoldRust => scaffold::scaffold(gate, spec_rel, scaffold::ScaffoldLang::Rust),
        Emit::Smt2 => smt::smt2(gate, spec_rel).0,
        Emit::AgentPrompt => agent_prompt(gate, spec_rel),
        Emit::GithubActions => github_actions(gate, spec_rel),
    }
}

fn phase(c: &Check) -> &'static str {
    if c.is_ruler() {
        "ruler"
    } else if matches!(c.kind, CheckKind::FormalProof { .. }) {
        "proof"
    } else if c.is_exec() {
        "exec"
    } else {
        "static"
    }
}

fn contract_label(c: &Check) -> String {
    let mut label = c.label.clone();
    if let CheckKind::JsonContract(plan) = &c.kind {
        for assertion in &plan.ensures {
            label.push_str(&format!(" ensure {}", pretty::expr_top(&assertion.expr)));
        }
    }
    label
}

fn details(c: &Check) -> String {
    match &c.kind {
        CheckKind::Run(p) => timeout_note(p),
        CheckKind::Cases(p) => timeout_note(&p.run),
        CheckKind::DecisionConform(p) => timeout_note(&p.run),
        CheckKind::MachineConform(p) => timeout_note(&p.run),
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

// ============================================================================
// 1. Execution & Proof Plan (`--emit plan`)
// ============================================================================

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
    if gate.proof.requires_exhaustive {
        out.push_str("proof policy: exhaustive\n");
    }
    if gate.proof.has_formal_models() {
        out.push_str(&format!("formal proof: {}\n", gate.proof.summary_line()));
    }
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
            if let CheckKind::JsonContract(plan) = &c.kind {
                for assertion in &plan.ensures {
                    out.push_str(&format!(
                        "         ensure {}  (line {})\n",
                        pretty::expr_top(&assertion.expr),
                        assertion.line
                    ));
                }
            }
        }
    }
    out
}

// ============================================================================
// 2. Living Markdown Spec with Mermaid Diagrams & Truth Tables (`--emit markdown`)
// ============================================================================

fn md_escape(s: &str) -> String {
    s.replace('|', "\\|")
}

fn markdown(gate: &Gate, spec_rel: &str) -> String {
    let mut out = format!("# {}: Verified Specification & Quality Gate\n\n", gate.name);
    out.push_str(&format!(
        "> Generated from [`{spec_rel}`]({spec_rel}) by [meta-lang]({REPO_URL}). Every formal model below passed compile-time verification.\n\n"
    ));
    out.push_str("| Property | Value |\n|---|---|\n");
    out.push_str(&format!("| Tier | `{}` |\n", gate.tier.name()));
    out.push_str(&format!(
        "| Diff base | `{}` |\n",
        gate.base.as_deref().unwrap_or("HEAD")
    ));
    out.push_str(&format!(
        "| Protected ruler | {} |\n",
        protected_list(gate, spec_rel)
            .iter()
            .map(|p| format!("`{p}`"))
            .collect::<Vec<_>>()
            .join(", ")
    ));
    if gate.proof.has_formal_models() {
        out.push_str(&format!(
            "| Formal proof | {} |\n",
            md_escape(&gate.proof.summary_line())
        ));
    }
    out.push_str(&format!(
        "| Requirements / Checks | {} / {} |\n\n",
        gate.requirements.iter().filter(|r| !r.synthetic).count(),
        gate.check_count()
    ));

    // Domain Types
    if !gate.model.enums.is_empty()
        || !gate.model.aliases.is_empty()
        || !gate.model.records.is_empty()
    {
        out.push_str("## Domain Types\n\n| Type | Definition |\n|---|---|\n");
        for (name, edef) in &gate.model.enums {
            out.push_str(&format!(
                "| `{name}` | `{}` |\n",
                edef.variants.join(" \\| ")
            ));
        }
        for (name, ty) in &gate.model.aliases {
            let desc = match ty {
                Ty::Refined { base, pred, .. } => {
                    format!(
                        "`{} where {}`",
                        base.display(),
                        md_escape(&pretty::expr(pred))
                    )
                }
                other => format!("`{}`", other.display()),
            };
            out.push_str(&format!("| `{name}` | {desc} |\n"));
        }
        for (name, rdef) in &gate.model.records {
            let fields = rdef
                .field_order
                .iter()
                .map(|f| format!("{f}: {}", rdef.fields[f].display()))
                .collect::<Vec<_>>()
                .join(", ");
            out.push_str(&format!("| `{name}` | `{{ {fields} }}` |\n"));
        }
        out.push('\n');
    }

    // Verified State Machines + Mermaid Diagrams!
    if !gate.adrs.is_empty() || !gate.components.is_empty() {
        out.push_str("## Architecture & Governing Decisions\n\n");
        out.push_str("Run `meta contract <file>` before editing any file to inspect its boundaries and locked anchors.\n\n");
        for c in &gate.components {
            if !c.forbids.is_empty() || c.internal {
                let forbids = c
                    .forbids
                    .iter()
                    .map(|f| f.target.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                let vis = if c.internal { " [internal]" } else { "" };
                out.push_str(&format!(
                    "- Component `{}`{vis} (owns `{}`): forbids {}\n",
                    c.id,
                    c.owns.include.join(", "),
                    if forbids.is_empty() {
                        "external callers"
                    } else {
                        &forbids
                    }
                ));
            }
        }
        for a in &gate.adrs {
            out.push_str(&format!(
                "- ADR `{}`: {}\n",
                a.id,
                a.statement.as_deref().unwrap_or(&a.title)
            ));
            for rej in &a.rejected {
                out.push_str(&format!(
                    "  - Do NOT re-propose `{}`: {}\n",
                    rej.slug, rej.reason
                ));
            }
        }
        out.push('\n');
    }

    if !gate.proof.machines.is_empty() {
        out.push_str("## Verified State Machines\n\n");
        for m in &gate.proof.machines {
            out.push_str(&format!("### Machine `{}`\n\n", m.name));
            if let Some(doc) = &m.doc {
                out.push_str(doc.trim());
                out.push_str("\n\n");
            }
            out.push_str(&format!("- **Model Check**: {}\n", m.verdict()));
            if !m.invariants_proved.is_empty() {
                out.push_str(&format!(
                    "- **Invariants**: {}\n",
                    m.invariants_proved
                        .iter()
                        .map(|i| format!("`{i}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            let ticks = |xs: &[String]| {
                xs.iter()
                    .map(|i| format!("`{i}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            if !m.liveness_proved.is_empty() {
                out.push_str(&format!("- **Liveness**: {}\n", ticks(&m.liveness_proved)));
            }
            if !m.transitions_proved.is_empty() {
                out.push_str(&format!(
                    "- **Transition rules**: {}\n",
                    ticks(&m.transitions_proved)
                ));
            }
            for w in &m.reachable_witnesses {
                out.push_str(&format!(
                    "- **Reachable** `{}`: witnessed in {} step(s)\n",
                    w.name, w.steps
                ));
            }
            if let Some(mk) = &m.markov {
                for c in &mk.costs {
                    match (c.p50, c.p95, c.p99) {
                        (Some(p50), Some(p95), Some(p99)) => out.push_str(&format!(
                            "- **Cost `{}`**: mean `{:.2}` (p50 `{:.0}`, p95 `{:.0}`, p99 `{:.0}`)\n",
                            c.name, c.mean, p50, p95, p99
                        )),
                        _ => out.push_str(&format!(
                            "- **Cost `{}`**: mean `{:.2}`\n",
                            c.name, c.mean
                        )),
                    }
                }
                for ex in &mk.expects_proved {
                    out.push_str(&format!("- **Verified SLA**: `{ex}`\n"));
                }
            }
            out.push('\n');

            // Mermaid stateDiagram-v2!
            out.push_str("```mermaid\nstateDiagram-v2\n");
            let init_id = mermaid_id(&m.diagram_initial);
            out.push_str(&format!("  [*] --> {init_id}\n"));
            let mut labeled = std::collections::BTreeSet::new();
            if init_id != m.diagram_initial {
                out.push_str(&format!("  {init_id} : {}\n", m.diagram_initial));
                labeled.insert(init_id.clone());
            }
            for e in &m.diagram_edges {
                let fid = mermaid_id(&e.from);
                let tid = mermaid_id(&e.to);
                if fid != e.from && labeled.insert(fid.clone()) {
                    out.push_str(&format!("  {fid} : {}\n", e.from));
                }
                if tid != e.to && labeled.insert(tid.clone()) {
                    out.push_str(&format!("  {tid} : {}\n", e.to));
                }
                out.push_str(&format!("  {fid} --> {tid} : {}\n", e.action));
            }
            for t in &m.diagram_terminals {
                let tid = mermaid_id(t);
                out.push_str(&format!("  {tid} --> [*]\n"));
            }
            out.push_str("```\n\n");
        }
    }

    // Verified Decision Tables
    if !gate.proof.decisions.is_empty() {
        out.push_str("## Verified Decision Tables\n\n");
        for d in &gate.proof.decisions {
            out.push_str(&format!(
                "### Decision `{}` → `{}`\n\n",
                d.name,
                d.ret_ty.display()
            ));
            if let Some(doc) = &d.doc {
                out.push_str(doc.trim());
                out.push_str("\n\n");
            }
            out.push_str(&format!("{}\n\n", d.verdict()));
            let mut headers: Vec<String> = d.params.iter().map(|(n, _)| format!("`{n}`")).collect();
            headers.push(format!("→ `{}`", d.ret_ty.display()));
            out.push_str(&format!("| {} |\n", headers.join(" | ")));
            out.push_str(&format!("|{}|\n", vec!["---"; headers.len()].join("|")));
            for row in &d.decl.rows {
                let mut cells: Vec<String> = row
                    .pats
                    .iter()
                    .map(|p| format!("`{}`", md_escape(&pretty::pat(p))))
                    .collect();
                cells.push(format!("`{}`", md_escape(&pretty::expr(&row.output))));
                out.push_str(&format!("| {} |\n", cells.join(" | ")));
            }
            out.push('\n');
        }
    }

    if !gate.components.is_empty() {
        out.push_str("## Architecture Components\n\n");
        out.push_str("| Component | Owns / Packages | Uses | Forbids | Locks & Verifiers |\n|---|---|---|---|---|\n");
        for c in &gate.components {
            let scope = if c.external {
                format!("*(external)* `{}`", c.packages.join("`, `"))
            } else {
                format!(
                    "{}`{}`",
                    if c.internal { "*(internal)* " } else { "" },
                    c.owns.include.join("`, `")
                )
            };
            let uses = if c.uses.is_empty() {
                "—".into()
            } else {
                c.uses.join(", ")
            };
            let forbids = if c.forbids.is_empty() {
                "—".into()
            } else {
                c.forbids
                    .iter()
                    .map(|f| {
                        if f.per.is_empty() {
                            f.target.clone()
                        } else {
                            format!("{} (per {})", f.target, f.per.join(", "))
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let mut anchors = Vec::new();
            for s in &c.lock_symbols {
                anchors.push(format!("sym:`{}`", s.symbol));
            }
            for l in &c.lock_labels {
                anchors.push(format!("label:`{l}`"));
            }
            for v in &c.verified_by {
                anchors.push(format!("verifier:`{v}`"));
            }
            let anchors = if anchors.is_empty() {
                "—".into()
            } else {
                anchors.join(", ")
            };
            out.push_str(&format!(
                "| `{}` | {} | {} | {} | {} |\n",
                md_escape(&c.id),
                md_escape(&scope),
                md_escape(&uses),
                md_escape(&forbids),
                md_escape(&anchors)
            ));
        }
        out.push('\n');
    }

    if !gate.adrs.is_empty() {
        out.push_str("## Architectural Decisions (ADRs)\n\n");
        for a in &gate.adrs {
            out.push_str(&format!(
                "### `{}` — {} (`{}`)\n\n",
                a.id,
                md_escape(&a.title),
                a.status
            ));
            if let Some(st) = &a.statement {
                out.push_str(&format!("- **Statement:** {}\n", md_escape(st)));
            }
            if let Some(rat) = &a.rationale {
                out.push_str(&format!("- **Rationale:** {}\n", md_escape(rat)));
            }
            if !a.governs.is_empty() {
                out.push_str(&format!("- **Governs:** `{}`\n", a.governs.join("`, `")));
            }
            for rej in &a.rejected {
                out.push_str(&format!(
                    "- **Rejected `{}`:** {}\n",
                    md_escape(&rej.slug),
                    md_escape(&rej.reason)
                ));
            }
            out.push('\n');
        }
    }

    if !gate.waivers.is_empty() {
        out.push_str("## Temporary Waivers\n\n");
        for w in &gate.waivers {
            let exp = w
                .expires
                .as_deref()
                .map(|e| format!(" (expires `{e}`)"))
                .unwrap_or_default();
            out.push_str(&format!(
                "- **`{}`**{exp}: {}\n",
                md_escape(&w.target),
                md_escape(&w.reason)
            ));
        }
        out.push('\n');
    }

    // Requirements
    out.push_str("## Quality Gate Requirements\n\n");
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
        out.push_str("| Check | Phase | Action on failure |\n|---|---|---|\n");
        for c in &r.checks {
            out.push_str(&format!(
                "| `{}`{} | {} | {} |\n",
                md_escape(&contract_label(c)),
                if c.advisory { " *(advisory)*" } else { "" },
                phase(c),
                md_escape(&c.effective_hint())
            ));
        }
        out.push('\n');
    }

    out.push_str("## Gate Integrity\n\n");
    out.push_str("Every run first verifies that protected files are unchanged since the diff base and match the SHA-256 hashes pinned in `meta.lock`. When tampered with, executable checks are skipped and the gate fails closed.\n");
    out
}

fn mermaid_id(label: &str) -> String {
    let mut s = String::new();
    for c in label.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            s.push(c);
        } else {
            s.push('_');
        }
    }
    let trimmed = s.trim_matches('_');
    if trimmed.is_empty() {
        "State".into()
    } else if trimmed.chars().next().unwrap().is_ascii_digit() {
        format!("S_{trimmed}")
    } else {
        trimmed.to_string()
    }
}

// ============================================================================
// 5. AI Agent Implementation Contract Prompt (`--emit agent-prompt`)
// ============================================================================

fn agent_prompt(gate: &Gate, spec_rel: &str) -> String {
    let mut out = format!(
        "# IMPLEMENTATION CONTRACT: `{}` (tier `{}`)\n\n\
         Your work will be judged deterministically by `meta check {spec_rel} --format agent`.\n\
         Do NOT edit protected ruler files: {}.\n\n",
        gate.name,
        gate.tier.name(),
        protected_list(gate, spec_rel).join(", ")
    );

    if !gate.adrs.is_empty() || !gate.components.is_empty() {
        out.push_str("## Architecture & Governing Decisions\n\n");
        out.push_str("Run `meta contract <file>` before editing any file to inspect its boundaries and locked anchors.\n\n");
        for c in &gate.components {
            if !c.forbids.is_empty() || c.internal {
                let forbids = c
                    .forbids
                    .iter()
                    .map(|f| f.target.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                let vis = if c.internal { " [internal]" } else { "" };
                out.push_str(&format!(
                    "- Component `{}`{vis} (owns `{}`): forbids {}\n",
                    c.id,
                    c.owns.include.join(", "),
                    if forbids.is_empty() {
                        "external callers"
                    } else {
                        &forbids
                    }
                ));
            }
        }
        for a in &gate.adrs {
            out.push_str(&format!(
                "- ADR `{}`: {}\n",
                a.id,
                a.statement.as_deref().unwrap_or(&a.title)
            ));
            for rej in &a.rejected {
                out.push_str(&format!(
                    "  - Do NOT re-propose `{}`: {}\n",
                    rej.slug, rej.reason
                ));
            }
        }
        out.push('\n');
    }

    if !gate.proof.machines.is_empty() {
        out.push_str("## Formal State Machines to Conform To\n\n");
        for m in &gate.proof.machines {
            out.push_str(&format!("### `{}`\n", m.name));
            let fields = m
                .state_fields
                .iter()
                .map(|(k, t)| format!("{k}: {}", t.display()))
                .collect::<Vec<_>>()
                .join(", ");
            out.push_str(&format!("- State: `{{ {fields} }}`\n"));
            for inv in &m.decl.invariants {
                out.push_str(&format!(
                    "- Invariant `{}`: `{}`\n",
                    inv.name.name,
                    pretty::expr(&inv.expr)
                ));
            }
            for prop in &m.decl.properties {
                let f = pretty::temporal(&prop.formula);
                out.push_str(&format!("- Property `{}`: `{f}`\n", prop.name.name));
            }
            for act in &m.decl.actions {
                let ps = act
                    .params
                    .iter()
                    .map(|p| p.name.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                let req = act
                    .require
                    .as_ref()
                    .map(pretty::expr)
                    .unwrap_or_else(|| "true".into());
                out.push_str(&format!(
                    "- Action `{act_name}({ps})`: allowed ONLY when `{req}` (reject with `ok: false` and zero state mutation otherwise)\n",
                    act_name = act.name.name
                ));
            }
            out.push('\n');
        }
    }

    if !gate.proof.decisions.is_empty() {
        out.push_str("## Verified Decision Tables\n\n");
        for d in &gate.proof.decisions {
            out.push_str(&format!("### `{}`\n", d.name));
            for (i, row) in d.decl.rows.iter().enumerate() {
                let inputs = row
                    .pats
                    .iter()
                    .zip(&d.params)
                    .map(|(pat, (pname, _))| format!("{pname} matches `{}`", pretty::pat(pat)))
                    .collect::<Vec<_>>()
                    .join(", ");
                out.push_str(&format!(
                    "- Row {}: when {inputs} => `{}`\n",
                    i + 1,
                    pretty::expr(&row.output)
                ));
            }
            out.push('\n');
        }
    }

    out.push_str("## Quality Gate Checks\n\n");
    for r in gate
        .requirements
        .iter()
        .filter(|r| !(r.synthetic && r.id.as_deref() == Some("RULER")))
    {
        out.push_str(&format!("### {}\n", r.display_name()));
        for c in &r.checks {
            out.push_str(&format!("- {}\n", contract_label(c)));
        }
        out.push('\n');
    }

    out.push_str(&format!(
        "## Verification Loop\n\nRun `meta check {spec_rel} --format agent` until it outputs `QUALITY GATE PASSED`.\n"
    ));
    out
}

// ============================================================================
// 6. GitHub Actions Workflow (`--emit github-actions`)
// ============================================================================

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
          fetch-depth: 0 # required to diff against the target branch

      - name: Install meta-lang
        run: curl -fsSL https://raw.githubusercontent.com/karamage/meta-lang/main/install.sh | sh
        env:
          INSTALL_DIR: /usr/local/bin

      - name: Verify formal specification
        run: meta verify {spec_rel}

      - name: Run quality gate
        run: |
          BASE="{base_note}"
          if [ -n "${{{{ github.base_ref }}}}" ]; then BASE="origin/${{{{ github.base_ref }}}}"; fi
          meta check {spec_rel} --format github --strict --base "$BASE"

      - name: Semantic contract diff (PRs)
        if: github.event_name == 'pull_request'
        run: meta diff --spec {spec_rel} --base "origin/${{{{ github.base_ref }}}}" --fail-on-breaking
"#,
        name = gate.name,
    )
}

fn sanitize_ident(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "Spec".into()
    } else {
        out
    }
}

/// Every `fn` and decision table, callees before callers, so each
/// definition only refers to ones already emitted.
pub(super) fn definition_order(model: &SemanticModel) -> Vec<String> {
    let mut bodies: BTreeMap<String, Vec<&Expr>> = BTreeMap::new();
    for (name, sig) in &model.fns {
        bodies.insert(name.clone(), vec![&sig.body]);
    }
    for (_, d) in &model.decisions {
        bodies.insert(
            d.name.name.clone(),
            d.rows.iter().map(|r| &r.output).collect(),
        );
    }
    fn visit(
        name: &str,
        bodies: &BTreeMap<String, Vec<&Expr>>,
        seen: &mut BTreeSet<String>,
        out: &mut Vec<String>,
    ) {
        if !seen.insert(name.to_string()) {
            return;
        }
        let mut calls = BTreeSet::new();
        for e in bodies.get(name).into_iter().flatten() {
            collect_calls(e, &mut calls);
        }
        for c in calls {
            if bodies.contains_key(&c) {
                visit(&c, bodies, seen, out);
            }
        }
        out.push(name.to_string());
    }
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for name in bodies.keys() {
        visit(name, &bodies, &mut seen, &mut out);
    }
    out
}

pub(super) fn collect_calls(e: &Expr, out: &mut BTreeSet<String>) {
    let mut go = |x: &Expr| collect_calls(x, out);
    match e {
        Expr::Call { func, args, .. } => {
            args.iter().for_each(&mut go);
            out.insert(func.name.clone());
        }
        Expr::Unary { expr, .. } => go(expr),
        Expr::Field { base, .. } => go(base),
        Expr::Binary { lhs, rhs, .. }
        | Expr::Index {
            base: lhs,
            index: rhs,
            ..
        } => {
            go(lhs);
            go(rhs);
        }
        Expr::If {
            cond,
            then_branch,
            else_branch,
            ..
        } => {
            go(cond);
            go(then_branch);
            go(else_branch);
        }
        Expr::LetIn { value, body, .. } => {
            go(value);
            go(body);
        }
        Expr::Quantifier { bindings, body, .. } => {
            for b in bindings {
                if let QuantDomain::Expr(d) = &b.domain {
                    go(d);
                }
            }
            go(body);
        }
        Expr::Range { lo, hi, .. } => {
            go(lo);
            go(hi);
        }
        Expr::List(xs, _) | Expr::Set(xs, _) => xs.iter().for_each(go),
        Expr::Map(entries, _) => entries.iter().for_each(|(k, v)| {
            go(k);
            go(v);
        }),
        Expr::Record { fields, .. } => fields.iter().for_each(|(_, v)| go(v)),
        Expr::With { base, updates, .. } => {
            go(base);
            updates.iter().for_each(|(_, v)| go(v));
        }
        Expr::Match {
            scrutinee, arms, ..
        } => {
            go(scrutinee);
            arms.iter().for_each(|a| go(&a.body));
        }
        Expr::Int(..) | Expr::Bool(..) | Expr::Str(_) | Expr::Var(_) => {}
    }
}

/// `--emit dot`: the full explored state graph of every machine, for Graphviz.
fn dot(gate: &Gate, spec_rel: &str) -> String {
    fn esc(s: &str) -> String {
        s.replace('\\', "\\\\").replace('"', "\\\"")
    }
    let mut out = format!("// Generated from {spec_rel} by meta-lang ({REPO_URL})\n// Render with: dot -Tsvg -o states.svg\n");
    if gate.proof.machines.is_empty() {
        out.push_str("// No `machine` declarations in this spec.\ndigraph meta {}\n");
        return out;
    }
    for vm in &gate.proof.machines {
        let id = sanitize_ident(&vm.name);
        let Some(g) = &vm.graph else {
            out.push_str(&format!(
                "// machine {}: {} states is too many to draw (limit {})\n",
                vm.name,
                vm.reachable_states,
                crate::verify::machine::MAX_DRAWN_STATES
            ));
            continue;
        };
        out.push_str(&format!(
            "digraph {id} {{\n  label=\"machine {} · {}\";\n  labelloc=t;\n  fontname=\"Helvetica\";\n  node [shape=box, style=\"rounded\", fontname=\"Helvetica\", fontsize=10];\n  edge [fontname=\"Helvetica\", fontsize=9];\n  start [shape=point, width=0.15];\n  start -> s0;\n",
            esc(&vm.name),
            esc(&vm.verdict())
        ));
        for (i, label) in g.states.iter().enumerate() {
            let shape = if g.terminal.contains(&i) {
                ", peripheries=2"
            } else {
                ""
            };
            out.push_str(&format!(
                "  s{i} [label=\"{}\"{shape}];\n",
                esc(&label.replace(" ‖ ", "\n‖ "))
            ));
        }
        for (from, to, label) in &g.edges {
            let style = if label.contains(" crashes ") {
                ", style=dashed, color=firebrick"
            } else {
                ""
            };
            out.push_str(&format!(
                "  s{from} -> s{to} [label=\"{}\"{style}];\n",
                esc(label)
            ));
        }
        out.push_str("}\n");
    }
    out
}
