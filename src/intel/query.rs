//! `meta map`, `meta inspect` (token-budgeted context envelope with
//! deterministic shedding), and `meta history` (decision rationale + Git
//! provenance).

use std::path::Path;
use std::process::Command;

use serde::Serialize;

use crate::intel::estimate_tokens;
use crate::ir::{Adr, CheckKind, Component, Gate};
use crate::lock::LOCK_FILE;

#[derive(Debug, Clone, Serialize)]
pub struct SystemMap {
    pub spec: String,
    pub gate: String,
    pub tier: String,
    pub lock_present: bool,
    pub protected: Vec<String>,
    pub components: Vec<MapComponent>,
    pub layers: Vec<Vec<String>>,
    pub adrs: Vec<MapAdr>,
    pub formal_models: Vec<MapModel>,
    pub requirements: Vec<MapReq>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cognition: Option<MapCognition>,
}

/// Cognition Index coverage shown on the map.
#[derive(Debug, Clone, Serialize)]
pub struct MapCognition {
    pub index: String,
    pub entries: usize,
    pub in_scope: usize,
    pub fresh: usize,
    pub stale: usize,
    pub missing: usize,
    pub invalid: usize,
    pub index_tokens: usize,
    pub compression: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct MapComponent {
    pub id: String,
    pub title: Option<String>,
    pub doc: Option<String>,
    pub parent: Option<String>,
    pub external: bool,
    pub owns: Vec<String>,
    pub packages: Vec<String>,
    pub uses: Vec<String>,
    pub forbids: Vec<(String, Vec<String>)>,
    pub lock_symbols: Vec<String>,
    pub lock_labels: Vec<String>,
    pub verified_by: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MapAdr {
    pub id: String,
    pub title: String,
    pub status: String,
    pub governs: Vec<String>,
    pub rejected_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct MapModel {
    pub kind: &'static str,
    pub name: String,
    pub verdict: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct MapReq {
    pub id: Option<String>,
    pub title: Option<String>,
    pub checks: usize,
    pub adrs: Vec<String>,
}

pub fn build_map(gate: &Gate, spec_rel: &str, root: &Path) -> SystemMap {
    let lock_present = root.join(LOCK_FILE).exists();
    let mut protected = vec![spec_rel.to_string(), LOCK_FILE.to_string()];
    protected.extend(gate.protect.include.iter().cloned());

    let components = gate
        .components
        .iter()
        .map(|c| MapComponent {
            id: c.id.clone(),
            title: c.title.clone(),
            doc: c.doc.clone(),
            parent: c.parent.clone(),
            external: c.external,
            owns: c.owns.include.clone(),
            packages: c.packages.clone(),
            uses: c.uses.clone(),
            forbids: c
                .forbids
                .iter()
                .map(|f| (f.target.clone(), f.per.clone()))
                .collect(),
            lock_symbols: c.lock_symbols.iter().map(|s| s.symbol.clone()).collect(),
            lock_labels: c.lock_labels.clone(),
            verified_by: c.verified_by.clone(),
        })
        .collect();

    let mut layers = Vec::new();
    for req in &gate.requirements {
        for ch in &req.checks {
            if let CheckKind::Layers { layers: ls } = &ch.kind {
                layers.push(ls.iter().map(|l| l.label.clone()).collect());
            }
        }
    }

    let adrs = gate
        .adrs
        .iter()
        .map(|a| MapAdr {
            id: a.id.clone(),
            title: a.title.clone(),
            status: a.status.clone(),
            governs: a.governs.clone(),
            rejected_count: a.rejected.len(),
        })
        .collect();

    let mut formal_models = Vec::new();
    for l in &gate.proof.laws {
        formal_models.push(MapModel {
            kind: "law",
            name: l.name.clone(),
            verdict: l.verdict(),
        });
    }
    for d in &gate.proof.decisions {
        formal_models.push(MapModel {
            kind: "decision",
            name: d.name.clone(),
            verdict: d.verdict(),
        });
    }
    for m in &gate.proof.machines {
        formal_models.push(MapModel {
            kind: "machine",
            name: m.name.clone(),
            verdict: m.verdict(),
        });
    }

    let requirements = gate
        .requirements
        .iter()
        .filter(|r| !r.synthetic)
        .map(|r| MapReq {
            id: r.id.clone(),
            title: r.title.clone(),
            checks: r.checks.len(),
            adrs: r.adrs.clone(),
        })
        .collect();

    SystemMap {
        spec: spec_rel.to_string(),
        gate: gate.name.clone(),
        tier: gate.tier.name().to_string(),
        lock_present,
        protected,
        components,
        layers,
        adrs,
        formal_models,
        requirements,
        cognition: map_cognition(gate, root),
    }
}

fn map_cognition(gate: &Gate, root: &Path) -> Option<MapCognition> {
    let scope = crate::intel::index::resolve_scope(Some(gate), None);
    if scope.implicit && !root.join(&scope.index).exists() {
        return None;
    }
    let ws = crate::engine::workspace::Workspace::scan(root, "HEAD");
    let (s, _, _) = crate::intel::index::stats(&ws, &scope);
    Some(MapCognition {
        index: s.index,
        entries: s.entries,
        in_scope: s.in_scope,
        fresh: s.fresh,
        stale: s.stale,
        missing: s.missing,
        invalid: s.invalid,
        index_tokens: s.index_tokens,
        compression: s.compression,
    })
}

pub fn render_map_markdown(m: &SystemMap) -> String {
    let mut out = format!(
        "# System map: {} (tier {}, spec `{}`)\n\n",
        m.gate, m.tier, m.spec
    );
    out.push_str(&format!(
        "- Lockfile: `{}` ({})\n",
        LOCK_FILE,
        if m.lock_present { "present" } else { "missing" }
    ));
    out.push_str(&format!("- Protected ruler: {}\n", m.protected.join(", ")));

    let internal: Vec<&MapComponent> = m.components.iter().filter(|c| !c.external).collect();
    let external: Vec<&MapComponent> = m.components.iter().filter(|c| c.external).collect();

    if !internal.is_empty() {
        out.push_str("\n## Components\n");
        for c in internal {
            let title = c
                .title
                .as_deref()
                .map(|t| format!(" — {t}"))
                .unwrap_or_default();
            out.push_str(&format!("- **`{}`**{title}", c.id));
            if !c.owns.is_empty() {
                out.push_str(&format!("  owns `{}`", c.owns.join("`, `")));
            }
            out.push('\n');
            if let Some(d) = &c.doc {
                out.push_str(&format!("  - {d}\n"));
            }
            if !c.uses.is_empty() {
                out.push_str(&format!("  - uses: {}\n", c.uses.join(", ")));
            }
            if !c.forbids.is_empty() {
                let fs = c
                    .forbids
                    .iter()
                    .map(|(t, per)| {
                        if per.is_empty() {
                            t.clone()
                        } else {
                            format!("{t} (per {})", per.join(", "))
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                out.push_str(&format!("  - forbids: {fs}\n"));
            }
        }
    }

    if !external.is_empty() {
        out.push_str("\n## External dependencies\n");
        for c in external {
            out.push_str(&format!(
                "- **`{}`** (packages: {})\n",
                c.id,
                c.packages.join(", ")
            ));
        }
    }

    if !m.layers.is_empty() {
        out.push_str("\n## Architecture layers (low -> high)\n");
        for ls in &m.layers {
            out.push_str(&format!("- {}\n", ls.join(" -> ")));
        }
    }

    if !m.adrs.is_empty() {
        out.push_str("\n## Architectural decisions (`adr`)\n");
        for a in &m.adrs {
            let rej = if a.rejected_count > 0 {
                format!(", {} rejected alt(s)", a.rejected_count)
            } else {
                String::new()
            };
            out.push_str(&format!(
                "- **`{}`** ({}{rej}): {}\n",
                a.id, a.status, a.title
            ));
        }
    }

    if !m.formal_models.is_empty() {
        out.push_str("\n## Verified formal models\n");
        for fm in &m.formal_models {
            out.push_str(&format!(
                "- **{} `{}`**: {}\n",
                fm.kind, fm.name, fm.verdict
            ));
        }
    }

    if let Some(c) = &m.cognition {
        out.push_str(&format!(
            "\n## Cognition Index (`{}`)\n- {} entries, {} fresh of {} in scope; {} stale, {} missing, {} invalid\n- ~{} tokens ({:.1}x compression of the covered source). Read it with `meta index show` (or MCP `meta_index_overview`) before searching the code.\n",
            c.index, c.entries, c.fresh, c.in_scope, c.stale, c.missing, c.invalid, c.index_tokens, c.compression
        ));
    }

    if !m.requirements.is_empty() {
        out.push_str("\n## Requirements\n");
        for r in &m.requirements {
            let id = r.id.as_deref().unwrap_or("-");
            let title = r.title.as_deref().unwrap_or("");
            out.push_str(&format!("- **`{id}`** {title} ({} check(s))\n", r.checks));
        }
    }
    out
}

pub fn render_map_mermaid(m: &SystemMap) -> String {
    render_map_mermaid_with_violations(m, &[])
}

pub fn render_map_mermaid_with_violations(
    m: &SystemMap,
    violations: &[(String, String)],
) -> String {
    let mut out = String::from("flowchart LR\n");
    for c in &m.components {
        let lbl = c.title.as_deref().unwrap_or(&c.id).replace('"', "'");
        if c.external {
            out.push_str(&format!("  {}[[\"{} (ext)\"]]\n", sanitize(&c.id), lbl));
        } else {
            out.push_str(&format!("  {}[\"{}\"]\n", sanitize(&c.id), lbl));
        }
    }
    let mut edge_idx = 0usize;
    let mut forbid_styles = Vec::new();
    let mut viol_styles = Vec::new();
    for c in &m.components {
        for u in &c.uses {
            out.push_str(&format!("  {} --> {}\n", sanitize(&c.id), sanitize(u)));
            edge_idx += 1;
        }
        for (f, _) in &c.forbids {
            let violated = violations.iter().any(|(a, b)| a == &c.id && b == f);
            if violated {
                out.push_str(&format!(
                    "  {} == \"VIOLATION\" ==> {}\n",
                    sanitize(&c.id),
                    sanitize(f)
                ));
                viol_styles.push(edge_idx);
            } else {
                out.push_str(&format!(
                    "  {} -. forbids .-> {}\n",
                    sanitize(&c.id),
                    sanitize(f)
                ));
                forbid_styles.push(edge_idx);
            }
            edge_idx += 1;
        }
    }
    for idx in forbid_styles {
        out.push_str(&format!(
            "  linkStyle {idx} stroke:#e04f3e,stroke-width:2px,stroke-dasharray:5 5\n"
        ));
    }
    for idx in viol_styles {
        out.push_str(&format!(
            "  linkStyle {idx} stroke:#dc2626,stroke-width:4px\n"
        ));
    }
    if m.components.is_empty() && !m.layers.is_empty() {
        for (li, ls) in m.layers.iter().enumerate() {
            for (i, layer) in ls.iter().enumerate() {
                let id = format!("L{li}_{i}");
                out.push_str(&format!("  {id}[\"{}\"]\n", layer.replace('"', "'")));
                if i > 0 {
                    out.push_str(&format!("  L{li}_{} --> {id}\n", i - 1));
                }
            }
        }
    }
    out
}

#[derive(Debug, Clone, Serialize)]
pub struct InspectPayload {
    pub query: String,
    pub matched_kind: String,
    pub matched_id: String,
    pub tokens: usize,
    pub max_tokens: usize,
    pub markdown: String,
    pub omitted: Vec<String>,
}

/// Inspect any `component`, `adr`, `req`, `machine`, `decision`, or `law` with
/// deterministic token-budget shedding.
pub fn inspect_entity(
    gate: &Gate,
    query: &str,
    max_tokens: usize,
    snippets: bool,
    root: &Path,
) -> Option<InspectPayload> {
    let mut sections: Vec<(String, String)> = Vec::new();
    let (kind, id);

    if let Some(c) = gate.component(query) {
        kind = "component".to_string();
        id = c.id.clone();
        sections.extend(component_sections(gate, c, snippets, root));
    } else if let Some(a) = gate.adr(query) {
        kind = "adr".to_string();
        id = a.id.clone();
        sections.extend(adr_sections(gate, a));
    } else if let Some(r) = gate
        .requirements
        .iter()
        .find(|r| r.id.as_deref() == Some(query))
    {
        kind = "req".to_string();
        id = query.to_string();
        let mut head = format!("# Requirement `{id}`\n");
        if let Some(t) = &r.title {
            head.push_str(&format!("**{t}**\n"));
        }
        if let Some(d) = &r.doc {
            head.push_str(&format!("\n{d}\n"));
        }
        sections.push(("header".into(), head));
        let mut checks_md = String::from("\n## Checks\n");
        for ch in &r.checks {
            checks_md.push_str(&format!(
                "- [line {}] `{}` ({})\n",
                ch.line,
                ch.label,
                ch.kind.name()
            ));
        }
        sections.push(("checks".into(), checks_md));
        let adrs = gate.governing_adrs(&r.adrs, Some(&id));
        if !adrs.is_empty() {
            sections.push(("adrs".into(), render_adrs_section(&adrs)));
        }
    } else if let Some(m) = gate.proof.machines.iter().find(|m| m.name == query) {
        kind = "machine".to_string();
        id = m.name.clone();
        let mut head = format!("# Machine `{}`\n\nVerdict: {}\n", m.name, m.verdict());
        head.push_str(&format!(
            "- States explored: {}, transitions: {}, conformance traces: {}\n",
            m.reachable_states,
            m.transitions_explored,
            m.traces.len()
        ));
        sections.push(("header".into(), head));
        if !m.invariants_proved.is_empty() {
            let mut invs = String::from("\n## Invariants\n");
            for inv in &m.invariants_proved {
                invs.push_str(&format!("- `{inv}`\n"));
            }
            sections.push(("invariants".into(), invs));
        }
    } else if let Some(d) = gate.proof.decisions.iter().find(|d| d.name == query) {
        kind = "decision".to_string();
        id = d.name.clone();
        let head = format!(
            "# Decision Table `{}`\n\nVerdict: {}\n- Policy: {}, rows: {}, combinations proved: {}\n",
            d.name, d.verdict(), d.policy, d.row_count, d.combinations_proved
        );
        sections.push(("header".into(), head));
    } else {
        let l = gate.proof.laws.iter().find(|l| l.name == query)?;
        kind = "law".to_string();
        id = l.name.clone();
        let head = format!("# Law `{}`\n\nVerdict: {}\n", l.name, l.verdict());
        sections.push(("header".into(), head));
    }

    // Apply deterministic token budget shedding (always preserve section 0)
    let mut markdown = String::new();
    let mut omitted = Vec::new();
    for (idx, (sec_name, body)) in sections.into_iter().enumerate() {
        let candidate = format!("{markdown}{body}");
        if idx == 0 || max_tokens == 0 || estimate_tokens(&candidate) <= max_tokens {
            markdown = candidate;
        } else {
            omitted.push(sec_name);
        }
    }
    if !omitted.is_empty() {
        markdown.push_str(&format!(
            "\n---\n*Omitted due to `--max-tokens {max_tokens}`: {}. Rerun with `--max-tokens 0` for full output.*\n",
            omitted.join(", ")
        ));
    }

    let tokens = estimate_tokens(&markdown);
    Some(InspectPayload {
        query: query.to_string(),
        matched_kind: kind,
        matched_id: id,
        tokens,
        max_tokens,
        markdown,
        omitted,
    })
}

fn component_sections(
    gate: &Gate,
    c: &Component,
    snippets: bool,
    root: &Path,
) -> Vec<(String, String)> {
    let mut secs = Vec::new();
    let mut head = format!("# Component `{}`", c.id);
    if let Some(t) = &c.title {
        head.push_str(&format!(" — {t}"));
    }
    head.push('\n');
    if let Some(d) = &c.doc {
        head.push_str(&format!("\n{d}\n"));
    }
    if !c.owns.is_empty() {
        head.push_str(&format!(
            "\n- **Owns:** `{}`\n",
            c.owns.include.join("`, `")
        ));
    }
    if !c.packages.is_empty() {
        head.push_str(&format!(
            "- **External packages:** `{}`\n",
            c.packages.join("`, `")
        ));
    }
    if !c.uses.is_empty() {
        head.push_str(&format!("- **Uses:** {}\n", c.uses.join(", ")));
    }
    if !c.forbids.is_empty() {
        let fs = c
            .forbids
            .iter()
            .map(|f| f.target.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        head.push_str(&format!("- **Forbids:** {fs}\n"));
    }
    secs.push(("header".into(), head));

    let adrs = gate.governing_adrs(&[], Some(&c.id));
    if !adrs.is_empty() {
        secs.push(("governing_adrs".into(), render_adrs_section(&adrs)));
    }

    if !c.lock_symbols.is_empty() || !c.lock_labels.is_empty() || !c.verified_by.is_empty() {
        let mut anchors = String::from("\n## Anchors & Verifiers\n");
        for s in &c.lock_symbols {
            anchors.push_str(&format!(
                "- locked symbol `{}`{}\n",
                s.symbol,
                s.file
                    .as_ref()
                    .map(|f| format!(" in `{f}`"))
                    .unwrap_or_default()
            ));
        }
        for l in &c.lock_labels {
            anchors.push_str(&format!("- locked `@meta-label {l}`\n"));
        }
        for v in &c.verified_by {
            anchors.push_str(&format!("- verified_by `{v}`\n"));
        }
        secs.push(("anchors".into(), anchors));
    }

    if snippets && (!c.lock_symbols.is_empty() || !c.lock_labels.is_empty()) {
        let ws = crate::engine::workspace::Workspace::scan(root, "HEAD");
        let mut snip = String::from("\n## Source Snippets\n");
        let mut any = false;
        for ls in &c.lock_symbols {
            let resolved = crate::engine::arch::resolve_symbol(&ws, &ls.symbol, ls.file.as_deref());
            if let Some(sym) = resolved.first() {
                if let Some(text) = ws.read_text(&sym.file) {
                    let lines: Vec<&str> = text.lines().collect();
                    let start = sym.line.saturating_sub(2);
                    let end = (sym.line + 25).min(lines.len());
                    let excerpt = lines[start..end]
                        .iter()
                        .enumerate()
                        .map(|(i, l)| format!("{:>4} | {l}", start + i + 1))
                        .collect::<Vec<_>>()
                        .join("\n");
                    snip.push_str(&format!(
                        "\n### `{}` in `{}:{}`\n```\n{excerpt}\n```\n",
                        sym.name, sym.file, sym.line
                    ));
                    any = true;
                }
            }
        }
        for tag in &c.lock_labels {
            let resolved = crate::engine::arch::resolve_label(&ws, tag);
            if let Some(lbl) = resolved.first() {
                if let Some(text) = ws.read_text(&lbl.file) {
                    let lines: Vec<&str> = text.lines().collect();
                    let start = lbl.line.saturating_sub(1);
                    let end = lbl.end_line.min(start + 40).min(lines.len());
                    let excerpt = lines[start..end]
                        .iter()
                        .enumerate()
                        .map(|(i, l)| format!("{:>4} | {l}", start + i + 1))
                        .collect::<Vec<_>>()
                        .join("\n");
                    snip.push_str(&format!(
                        "\n### `@meta-label {tag}` in `{}:{}-{}`\n```\n{excerpt}\n```\n",
                        lbl.file, lbl.line, lbl.end_line
                    ));
                    any = true;
                }
            }
        }
        if any {
            secs.push(("snippets".into(), snip));
        }
    }

    secs
}

fn adr_sections(gate: &Gate, a: &Adr) -> Vec<(String, String)> {
    let mut head = format!("# ADR `{}` — {}\n\nStatus: `{}`\n", a.id, a.title, a.status);
    if let Some(s) = &a.statement {
        head.push_str(&format!("\n**Statement:** {s}\n"));
    }
    if let Some(r) = &a.rationale {
        head.push_str(&format!("\n**Rationale:** {r}\n"));
    }
    let mut secs = vec![("header".into(), head)];
    if !a.rejected.is_empty() {
        let mut rej = String::from("\n## Rejected alternatives\n");
        for r in &a.rejected {
            rej.push_str(&format!("- **`{}`**: {}\n", r.slug, r.reason));
        }
        secs.push(("rejected_alternatives".into(), rej));
    }
    if !a.governs.is_empty() {
        let mut gov = String::from("\n## Governs\n");
        for g in &a.governs {
            let kind = if gate.component(g).is_some() {
                "component"
            } else {
                "req"
            };
            gov.push_str(&format!("- `{kind}.{g}`\n"));
        }
        secs.push(("governs".into(), gov));
    }
    secs
}

fn render_adrs_section(adrs: &[&Adr]) -> String {
    let mut out = String::from("\n## Governing Decisions\n");
    for a in adrs {
        out.push_str(&format!(
            "- **{}** ({}): {}\n",
            a.id,
            a.status,
            a.statement.as_deref().unwrap_or(&a.title)
        ));
        if let Some(r) = &a.rationale {
            out.push_str(&format!("  - Rationale: {r}\n"));
        }
        for rej in &a.rejected {
            out.push_str(&format!("  - Rejected `{}`: {}\n", rej.slug, rej.reason));
        }
    }
    out
}

#[derive(Debug, Clone, Serialize)]
pub struct GitCommitRef {
    pub sha: String,
    pub date: String,
    pub author: String,
    pub subject: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct HistoryReport {
    pub id: String,
    pub kind: String,
    pub summary: String,
    pub adrs: Vec<Adr>,
    pub commits: Vec<GitCommitRef>,
}

pub fn build_history(
    gate: &Gate,
    spec_rel: &str,
    root: &Path,
    id: &str,
    commits_limit: usize,
) -> Option<HistoryReport> {
    let (kind, summary, adrs, paths): (&str, String, Vec<Adr>, Vec<String>) =
        if let Some(a) = gate.adr(id) {
            (
                "adr",
                a.statement.clone().unwrap_or_else(|| a.title.clone()),
                vec![a.clone()],
                vec![spec_rel.to_string()],
            )
        } else if let Some(c) = gate.component(id) {
            let mut paths = vec![spec_rel.to_string()];
            for g in &c.owns.include {
                let prefix = g.split('*').next().unwrap_or("").trim_end_matches('/');
                if !prefix.is_empty() && root.join(prefix).exists() {
                    paths.push(prefix.to_string());
                }
            }
            let adrs = gate
                .governing_adrs(&[], Some(&c.id))
                .into_iter()
                .cloned()
                .collect();
            (
                "component",
                c.doc
                    .clone()
                    .or_else(|| c.title.clone())
                    .unwrap_or_else(|| c.id.clone()),
                adrs,
                paths,
            )
        } else {
            let r = gate
                .requirements
                .iter()
                .find(|r| r.id.as_deref() == Some(id))?;
            let adrs = gate
                .governing_adrs(&r.adrs, Some(id))
                .into_iter()
                .cloned()
                .collect();
            (
                "req",
                r.title.clone().unwrap_or_else(|| id.to_string()),
                adrs,
                vec![spec_rel.to_string()],
            )
        };

    let commits = git_log_for_paths(root, &paths, commits_limit);
    Some(HistoryReport {
        id: id.to_string(),
        kind: kind.to_string(),
        summary,
        adrs,
        commits,
    })
}

pub fn render_history_markdown(h: &HistoryReport) -> String {
    let mut out = format!("# History: `{}` ({})\n\n{}\n", h.id, h.kind, h.summary);
    if !h.adrs.is_empty() {
        out.push_str("\n## Decisions & Rejected Alternatives\n");
        for a in &h.adrs {
            out.push_str(&format!("- **{}** — {}\n", a.id, a.title));
            if let Some(s) = &a.statement {
                out.push_str(&format!("  - Statement: {s}\n"));
            }
            if let Some(r) = &a.rationale {
                out.push_str(&format!("  - Rationale: {r}\n"));
            }
            for rej in &a.rejected {
                out.push_str(&format!("  - Rejected `{}`: {}\n", rej.slug, rej.reason));
            }
        }
    }
    if !h.commits.is_empty() {
        out.push_str("\n## Git provenance\n");
        for c in &h.commits {
            out.push_str(&format!(
                "- `{}` {} ({}) — {}\n",
                c.sha, c.date, c.author, c.subject
            ));
        }
    }
    out
}

fn git_log_for_paths(root: &Path, paths: &[String], limit: usize) -> Vec<GitCommitRef> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(root).args([
        "log",
        "-n",
        &limit.to_string(),
        "--date=short",
        "--format=%h\t%ad\t%an\t%s",
        "--",
    ]);
    for p in paths {
        cmd.arg(p);
    }
    let Ok(out) = cmd.output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let mut parts = line.splitn(4, '\t');
            Some(GitCommitRef {
                sha: parts.next()?.to_string(),
                date: parts.next()?.to_string(),
                author: parts.next()?.to_string(),
                subject: parts.next()?.to_string(),
            })
        })
        .collect()
}

fn sanitize(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}
