//! `meta contract <FILE...>`: per-file edit obligations for AI coding agents
//! and humans. Works for existing files, directories, test files, and
//! prospective (not-yet-created) paths.

use std::path::Path;

use serde::Serialize;

use crate::engine::arch::{resolve_label, resolve_symbol};
use crate::engine::workspace::Workspace;
use crate::ir::{CheckKind, Gate, RejectedAlternative};
use crate::lock::{self, LOCK_FILE};

#[derive(Debug, Clone, Serialize)]
pub struct ForbiddenRule {
    pub target: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub adrs: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LockedAnchorState {
    pub kind: &'static str,
    pub name: String,
    pub status: &'static str, // "matched" | "changed" | "unlocked" | "missing"
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ContractAdr {
    pub id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub statement: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rationale: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rejected: Vec<RejectedAlternative>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileContract {
    pub file: String,
    pub exists: bool,
    pub protected: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner_doc: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layer: Option<(usize, String)>,
    pub uses: Vec<String>,
    pub must_not_import: Vec<ForbiddenRule>,
    pub rules: Vec<String>,
    pub locked_anchors: Vec<LockedAnchorState>,
    pub verifiers: Vec<String>,
    pub adrs: Vec<ContractAdr>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cognition: Option<crate::intel::index::ContractCognition>,
    pub verify_command: String,
}

pub fn normalize_file(root: &Path, raw: &str) -> String {
    let p = Path::new(raw);
    let rel = if p.is_absolute() {
        p.strip_prefix(root)
            .map(|r| r.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| raw.replace('\\', "/"))
    } else {
        raw.replace('\\', "/")
    };
    rel.trim_start_matches("./").to_string()
}

pub fn build(gate: &Gate, spec_rel: &str, root: &Path, raw_file: &str) -> FileContract {
    let file = normalize_file(root, raw_file);
    let exists = root.join(&file).exists();
    let ws = Workspace::scan(root, "HEAD");
    let locked_entries = std::fs::read_to_string(ws.abs(LOCK_FILE))
        .ok()
        .and_then(|t| lock::parse(&t).ok());

    let protected = file == spec_rel || file == LOCK_FILE || gate.protect.matches(&file);

    // Match most specific owning component
    let mut owners: Vec<&_> = gate
        .components
        .iter()
        .filter(|c| !c.external && !c.owns.is_empty() && c.owns.matches(&file))
        .collect();
    owners.sort_by(|a, b| {
        let sa = a
            .owns
            .include
            .iter()
            .map(|g| g.chars().take_while(|c| *c != '*' && *c != '?').count())
            .max()
            .unwrap_or(0);
        let sb = b
            .owns
            .include
            .iter()
            .map(|g| g.chars().take_while(|c| *c != '*' && *c != '?').count())
            .max()
            .unwrap_or(0);
        sb.cmp(&sa).then_with(|| a.id.cmp(&b.id))
    });
    let owner_comp = owners.first().copied();
    let owner = owner_comp.map(|c| c.id.clone());
    let owner_doc = owner_comp.and_then(|c| c.doc.clone());
    let uses = owner_comp.map(|c| c.uses.clone()).unwrap_or_default();

    let mut must_not_import = Vec::new();
    let mut rules = Vec::new();
    let mut locked_anchors = Vec::new();
    let mut verifiers: Vec<String> = owner_comp
        .map(|c| c.verified_by.clone())
        .unwrap_or_default();
    let mut adr_ids: Vec<String> = Vec::new();
    let mut req_ids: Vec<String> = Vec::new();
    let mut layer = None;

    let mut add_adr = |id: &str| {
        if !adr_ids.iter().any(|x| x == id) {
            adr_ids.push(id.to_string());
        }
    };

    if let Some(c) = owner_comp {
        for a in &gate.adrs {
            if a.governs.iter().any(|g| g == &c.id) {
                add_adr(&a.id);
            }
        }
    }

    for req in &gate.requirements {
        let mut req_touches_file = false;
        for ch in &req.checks {
            match &ch.kind {
                CheckKind::ComponentForbid {
                    component,
                    files,
                    target,
                    reason,
                    ..
                } if files.matches(&file) => {
                    req_touches_file = true;
                    for aid in &ch.adrs {
                        add_adr(aid);
                    }
                    must_not_import.push(ForbiddenRule {
                        target: target.clone(),
                        source: format!("component `{component}`"),
                        adrs: ch.adrs.clone(),
                        reason: reason.clone(),
                    });
                }
                CheckKind::Layers { layers } => {
                    for (idx, l) in layers.iter().enumerate() {
                        if l.files.matches(&file) {
                            req_touches_file = true;
                            layer = Some((idx, l.label.clone()));
                            for aid in &ch.adrs {
                                add_adr(aid);
                            }
                            for higher in &layers[idx + 1..] {
                                must_not_import.push(ForbiddenRule {
                                    target: higher.label.clone(),
                                    source: format!(
                                        "layers (layer {idx} < layer {})",
                                        higher.index
                                    ),
                                    adrs: ch.adrs.clone(),
                                    reason: None,
                                });
                            }
                            break;
                        }
                    }
                }
                CheckKind::NoImport { files, targets } if files.matches(&file) => {
                    req_touches_file = true;
                    for aid in &ch.adrs {
                        add_adr(aid);
                    }
                    for t in targets {
                        must_not_import.push(ForbiddenRule {
                            target: t.pattern.clone(),
                            source: req.display_name(),
                            adrs: ch.adrs.clone(),
                            reason: ch.hint.clone(),
                        });
                    }
                }
                CheckKind::AcyclicImports { files } if files.matches(&file) => {
                    req_touches_file = true;
                    rules.push(format!("{} (no circular imports)", ch.label));
                }
                CheckKind::Contains { files, .. }
                | CheckKind::NotContains { files, .. }
                | CheckKind::MaxMatches { files, .. }
                | CheckKind::MaxLines { files, .. }
                | CheckKind::MaxBytes { files, .. }
                | CheckKind::LiveLinks { files }
                | CheckKind::AddedLines { files, .. }
                    if files.matches(&file) =>
                {
                    req_touches_file = true;
                    for aid in &ch.adrs {
                        add_adr(aid);
                    }
                    rules.push(ch.label.clone());
                }
                CheckKind::LockSymbol {
                    symbol,
                    file: target_file,
                } => {
                    let matches_here = target_file.as_deref() == Some(file.as_str())
                        || (target_file.is_none()
                            && resolve_symbol(&ws, symbol, Some(&file)).len() == 1);
                    if matches_here {
                        req_touches_file = true;
                        let found = resolve_symbol(&ws, symbol, Some(&file));
                        let (status, line) = if let Some(s) = found.first() {
                            let key = lock::symbol_key(&s.file, &s.name);
                            let st = match locked_entries.as_ref().and_then(|e| e.get(&key)) {
                                Some(h) if h == &s.signature_hash => "matched",
                                Some(_) => "changed",
                                None => "unlocked",
                            };
                            (st, Some(s.line))
                        } else {
                            ("missing", None)
                        };
                        locked_anchors.push(LockedAnchorState {
                            kind: "symbol",
                            name: symbol.clone(),
                            status,
                            line,
                        });
                    }
                }
                CheckKind::LockLabel { tag } => {
                    let found: Vec<_> = resolve_label(&ws, tag)
                        .into_iter()
                        .filter(|l| l.file == file)
                        .collect();
                    if !found.is_empty() {
                        req_touches_file = true;
                        let key = lock::label_key(tag);
                        let mut hashes: Vec<&str> =
                            found.iter().map(|l| l.scope_hash.as_str()).collect();
                        hashes.sort();
                        let combined = lock::hash_bytes(hashes.join("\n").as_bytes());
                        let st = match locked_entries.as_ref().and_then(|e| e.get(&key)) {
                            Some(h) if h == &combined => "matched",
                            Some(_) => "changed",
                            None => "unlocked",
                        };
                        locked_anchors.push(LockedAnchorState {
                            kind: "label",
                            name: tag.clone(),
                            status: st,
                            line: found.first().map(|l| l.line),
                        });
                    }
                }
                CheckKind::Run(plan) if req_touches_file => {
                    verifiers.push(plan.cmd.clone());
                }
                _ => {}
            }
        }
        if req_touches_file {
            if let Some(id) = &req.id {
                if !req.synthetic && !req_ids.contains(id) {
                    req_ids.push(id.clone());
                }
            }
        }
    }

    let adrs: Vec<ContractAdr> = adr_ids
        .iter()
        .filter_map(|id| gate.adr(id))
        .map(|a| ContractAdr {
            id: a.id.clone(),
            title: a.title.clone(),
            statement: a.statement.clone(),
            rationale: a.rationale.clone(),
            rejected: a.rejected.clone(),
        })
        .collect();

    let verify_command = if req_ids.is_empty() {
        format!("meta check {spec_rel}")
    } else {
        format!("meta check {spec_rel} --only {}", req_ids.join(","))
    };

    let cognition = crate::intel::index::contract_view(&ws, gate, &file);
    FileContract {
        file,
        exists,
        protected,
        owner,
        owner_doc,
        layer,
        uses,
        must_not_import,
        rules,
        locked_anchors,
        verifiers,
        adrs,
        cognition,
        verify_command,
    }
}

pub fn render_markdown(c: &FileContract) -> String {
    let mut out = format!("# Edit contract: {}\n\n", c.file);
    let mut badges = Vec::new();
    if let Some(o) = &c.owner {
        badges.push(format!("owner `component.{o}`"));
    } else {
        badges.push("unowned".into());
    }
    if let Some((idx, lbl)) = &c.layer {
        badges.push(format!("layer {idx} (`{lbl}`)"));
    }
    if c.protected {
        badges.push("PROTECTED / READ-ONLY RULER".into());
    }
    if !c.exists {
        badges.push("prospective (not yet created)".into());
    }
    out.push_str(&format!("{}\n", badges.join(" | ")));
    if let Some(doc) = &c.owner_doc {
        out.push_str(&format!("> {doc}\n"));
    }

    if c.protected {
        out.push_str("\n## DO NOT EDIT\nThis file is part of the protected ruler (`protect` / `meta.lock`). Coding agents must not modify it.\n");
    }

    if !c.must_not_import.is_empty() {
        out.push_str("\n## Must not import\n");
        for f in &c.must_not_import {
            let per = if f.adrs.is_empty() {
                String::new()
            } else {
                format!(" (per {})", f.adrs.join(", "))
            };
            let why = f
                .reason
                .as_ref()
                .map(|r| format!(" — {r}"))
                .unwrap_or_default();
            out.push_str(&format!("- `{}` — via {}{per}{why}\n", f.target, f.source));
        }
    }

    if !c.uses.is_empty() {
        out.push_str("\n## Allowed dependencies (`uses`)\n");
        out.push_str(&format!(
            "- {}\n",
            c.uses
                .iter()
                .map(|u| format!("`{u}`"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }

    if !c.rules.is_empty() {
        out.push_str("\n## File rules\n");
        for r in &c.rules {
            out.push_str(&format!("- {r}\n"));
        }
    }

    if !c.locked_anchors.is_empty() {
        out.push_str("\n## Locked signatures & sections\n");
        for a in &c.locked_anchors {
            let loc = a.line.map(|l| format!(" (line {l})")).unwrap_or_default();
            out.push_str(&format!(
                "- [{}] {} `{}`{loc}\n",
                a.status.to_uppercase(),
                a.kind,
                a.name
            ));
        }
    }

    if !c.adrs.is_empty() {
        out.push_str("\n## Governing decisions (do not re-propose rejected alternatives)\n");
        for a in &c.adrs {
            let stmt = a.statement.as_deref().unwrap_or(&a.title);
            out.push_str(&format!("- **{}**: {stmt}\n", a.id));
            if let Some(rat) = &a.rationale {
                out.push_str(&format!("  - *Rationale:* {rat}\n"));
            }
            for r in &a.rejected {
                out.push_str(&format!("  - *Rejected `{}`:* {}\n", r.slug, r.reason));
            }
        }
    }

    if let Some(cg) = &c.cognition {
        out.push_str(&format!(
            "\n## Cognition entry ({}, `{}`)\n",
            cg.state, cg.index
        ));
        match &cg.entry {
            Some(e) => out.push_str(&format!("`{e}`\n")),
            None => out.push_str("(no entry yet)\n"),
        }
        for e in &cg.errors {
            out.push_str(&format!("- fix: {e}\n"));
        }
        if !cg.dependents.is_empty() {
            out.push_str(&format!(
                "- Re-check after editing (they list this file in R): {}\n",
                cg.dependents.join(", ")
            ));
        }
        out.push_str(&format!(
            "- After editing, update the entry: `meta index plan {}` then `meta index set {} ...`\n",
            c.file, c.file
        ));
    }

    out.push_str("\n## Verify after editing\n");
    out.push_str(&format!("- Run `{}`\n", c.verify_command));
    for v in &c.verifiers {
        out.push_str(&format!("- Bound verifier: `{v}`\n"));
    }
    if let Some(o) = &c.owner {
        out.push_str(&format!("\nHistory: `meta history {o}`\n"));
    }
    out
}
