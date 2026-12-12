//! Compiling & validating architectural decision records (`adr`),
//! `component` boundaries, and auditable temporary `waive` blocks.

use std::collections::{HashMap, HashSet};

use super::{globset_of, Cx};
use crate::diag::{suggest, Diagnostic, Span};
use crate::ir::*;
use crate::syntax::ast;

impl Cx<'_> {
    pub(super) fn compile_adrs(&mut self, raw: &[&ast::AdrDecl]) -> Vec<Adr> {
        let mut seen: HashMap<String, Span> = HashMap::new();
        let mut out = Vec::new();
        for a in raw {
            if let Some(prev) = seen.get(&a.id.name) {
                let first = self.line(*prev);
                self.err(
                    Diagnostic::error(
                        "E0601",
                        format!("duplicate ADR id `{}`", a.id.name),
                        a.id.span,
                    )
                    .note(format!("first declared on line {first}")),
                );
                continue;
            }
            seen.insert(a.id.name.clone(), a.id.span);
            let status = match &a.status {
                None => "active".to_string(),
                Some(id) if matches!(id.name.as_str(), "active" | "challenged") => {
                    if id.name == "challenged" {
                        self.err(
                            Diagnostic::warning(
                                "W0609",
                                format!("ADR `{}` has status `challenged`", a.id.name),
                                id.span,
                            )
                            .help("review this decision or update its status back to `active` once resolved"),
                        );
                    }
                    id.name.clone()
                }
                Some(id) => {
                    self.err(
                        Diagnostic::error(
                            "E0611",
                            format!("unknown ADR status `{}`", id.name),
                            id.span,
                        )
                        .help("expected `active` or `challenged`"),
                    );
                    "active".to_string()
                }
            };
            out.push(Adr {
                id: a.id.name.clone(),
                title: a.title.value.clone(),
                statement: a.statement.as_ref().map(|s| s.value.clone()),
                rationale: a.rationale.as_ref().map(|s| s.value.clone()),
                rejected: a
                    .rejected
                    .iter()
                    .map(|(slug, reason, _)| RejectedAlternative {
                        slug: slug.name.clone(),
                        reason: reason.value.clone(),
                    })
                    .collect(),
                governs: a.governs.iter().map(|i| i.name.clone()).collect(),
                status,
                line: self.line(a.span),
            });
        }
        out
    }

    pub(super) fn compile_components(
        &mut self,
        raw: &[&ast::ComponentDecl],
        adr_ids: &HashSet<String>,
    ) -> Vec<Component> {
        let mut seen: HashMap<String, Span> = HashMap::new();
        let mut out = Vec::new();
        for c in raw {
            if let Some(prev) = seen.get(&c.id.name) {
                let first = self.line(*prev);
                self.err(
                    Diagnostic::error(
                        "E0602",
                        format!("duplicate component id `{}`", c.id.name),
                        c.id.span,
                    )
                    .note(format!("first declared on line {first}")),
                );
                continue;
            }
            seen.insert(c.id.name.clone(), c.id.span);

            if c.external && !c.owns.is_empty() {
                self.err(
                    Diagnostic::error(
                        "E0606",
                        format!("external component `{}` cannot declare `owns`", c.id.name),
                        c.id.span,
                    )
                    .help("use `packages \"pkg\"` for external components"),
                );
            }
            if !c.external && !c.packages.is_empty() {
                self.err(
                    Diagnostic::error(
                        "E0606",
                        format!(
                            "internal component `{}` cannot declare `packages`",
                            c.id.name
                        ),
                        c.id.span,
                    )
                    .help("mark the component `external` or use `owns \"glob\"`"),
                );
            }

            let owns_globs = self.globs(&c.owns);
            let owns = self.fileset(&owns_globs, &[]);

            let mut packages = Vec::new();
            for v in &c.packages {
                match self.resolve(v) {
                    Some(super::Resolved::Str(s)) => packages.push(s),
                    Some(super::Resolved::List(ls)) => packages.extend(ls),
                    Some(other) => self.err(Diagnostic::error(
                        "E0201",
                        format!("expected a package name string, found {}", other.kind()),
                        v.span(),
                    )),
                    None => {}
                }
            }

            let mut verified_by = Vec::new();
            for v in &c.verified_by {
                if let Some(p) = self.path(v) {
                    verified_by.push(p);
                }
            }

            let mut forbids = Vec::new();
            for f in &c.forbids {
                let mut per_ids = Vec::new();
                for adr_ref in &f.per {
                    self.validate_adr_ref(adr_ref, adr_ids);
                    per_ids.push(adr_ref.name.clone());
                }
                for target in &f.targets {
                    forbids.push(ComponentForbidSpec {
                        target: target.name.clone(),
                        per: per_ids.clone(),
                        reason: f.reason.as_ref().map(|r| r.value.clone()),
                        line: self.line(f.span),
                    });
                }
            }

            let mut lock_symbols = Vec::new();
            for ls in &c.lock_symbols {
                let file = ls.file.as_ref().and_then(|v| self.path(v));
                lock_symbols.push(LockSymbolSpec {
                    symbol: ls.symbol.value.clone(),
                    file,
                    line: self.line(ls.span),
                });
            }

            if c.internal && c.parent.is_none() {
                self.err(
                    Diagnostic::warning(
                        "W0612",
                        format!(
                            "component `{}` is marked `internal` without a `parent`",
                            c.id.name
                        ),
                        c.id.span,
                    )
                    .help("add `parent <component>` so `internal` restricts imports to that parent subtree"),
                );
            }

            out.push(Component {
                id: c.id.name.clone(),
                title: c.title.as_ref().map(|t| t.value.clone()),
                doc: c.doc.as_ref().map(|d| d.value.clone()),
                parent: c.parent.as_ref().map(|p| p.name.clone()),
                external: c.external,
                internal: c.internal,
                owns,
                packages,
                uses: c.uses.iter().map(|i| i.name.clone()).collect(),
                forbids,
                lock_symbols,
                lock_labels: c.lock_labels.iter().map(|s| s.value.clone()).collect(),
                verified_by,
                line: self.line(c.span),
            });
        }

        // Cross-reference validation across components
        let comp_ids: HashSet<String> = out.iter().map(|c| c.id.clone()).collect();
        let comp_list: Vec<&str> = comp_ids.iter().map(String::as_str).collect();
        for c in raw {
            if let Some(p) = &c.parent {
                if !comp_ids.contains(&p.name) {
                    let mut d = Diagnostic::error(
                        "E0604",
                        format!("unknown parent component `{}`", p.name),
                        p.span,
                    );
                    if let Some(s) = suggest(&p.name, comp_list.iter().copied()) {
                        d = d.help(format!("did you mean `{s}`?"));
                    }
                    self.err(d);
                }
            }
            let use_set: HashSet<&str> = c.uses.iter().map(|i| i.name.as_str()).collect();
            for u in &c.uses {
                if !comp_ids.contains(&u.name) {
                    let mut d = Diagnostic::error(
                        "E0604",
                        format!("unknown component `{}` in `uses`", u.name),
                        u.span,
                    );
                    if let Some(s) = suggest(&u.name, comp_list.iter().copied()) {
                        d = d.help(format!("did you mean `{s}`?"));
                    }
                    self.err(d);
                }
            }
            for f in &c.forbids {
                for t in &f.targets {
                    if !comp_ids.contains(&t.name) {
                        let mut d = Diagnostic::error(
                            "E0604",
                            format!("unknown component `{}` in `forbids`", t.name),
                            t.span,
                        );
                        if let Some(s) = suggest(&t.name, comp_list.iter().copied()) {
                            d = d.help(format!("did you mean `{s}`?"));
                        }
                        self.err(d);
                    } else if use_set.contains(t.name.as_str()) {
                        self.err(Diagnostic::error(
                            "E0607",
                            format!(
                                "component `{}` both `uses` and `forbids` `{}`",
                                c.id.name, t.name
                            ),
                            t.span,
                        ));
                    }
                }
            }
        }

        // Detect cycles in `parent`
        let parent_map: HashMap<&str, &str> = out
            .iter()
            .filter_map(|c| c.parent.as_deref().map(|p| (c.id.as_str(), p)))
            .collect();
        for c in raw {
            let mut cur = c.id.name.as_str();
            let mut visited = HashSet::new();
            while let Some(&p) = parent_map.get(cur) {
                if !visited.insert(cur) {
                    self.err(Diagnostic::error(
                        "E0608",
                        format!("component `{}` has a cycle in `parent`", c.id.name),
                        c.id.span,
                    ));
                    break;
                }
                cur = p;
            }
        }

        out
    }

    pub(super) fn compile_waivers(&mut self, raw: &[&ast::WaiveDecl]) -> Vec<Waiver> {
        let mut out = Vec::new();
        for w in raw {
            let scope = w.scope.as_ref().and_then(|v| {
                let globs = self.globs(std::slice::from_ref(v));
                if globs.is_empty() {
                    None
                } else {
                    Some(self.fileset(&globs, &[]))
                }
            });
            let expires = w.expires.as_ref().map(|e| {
                if !is_iso_date(&e.value) {
                    self.err(
                        Diagnostic::error(
                            "E0610",
                            format!("invalid waiver expiration date `{}`", e.value),
                            e.span,
                        )
                        .help("use ISO date format `YYYY-MM-DD`, e.g. `expires \"2027-06-01\"`"),
                    );
                }
                e.value.clone()
            });
            out.push(Waiver {
                target: w.target.value.clone(),
                scope,
                reason: w.reason.value.clone(),
                expires,
                line: self.line(w.span),
            });
        }
        out
    }

    pub(super) fn validate_adr_ref(&mut self, ident: &ast::Ident, adr_ids: &HashSet<String>) {
        if !adr_ids.contains(&ident.name) {
            let mut d = Diagnostic::error(
                "E0603",
                format!("unknown ADR `{}` in `per` clause", ident.name),
                ident.span,
            );
            if let Some(s) = suggest(&ident.name, adr_ids.iter().map(String::as_str)) {
                d = d.help(format!("did you mean `{s}`?"));
            }
            self.err(d);
        }
    }

    pub(super) fn validate_adr_governs(
        &mut self,
        raw_adrs: &[&ast::AdrDecl],
        comp_ids: &HashSet<String>,
        req_ids: &HashSet<String>,
    ) {
        let mut all_targets: Vec<&str> = comp_ids
            .iter()
            .chain(req_ids.iter())
            .map(String::as_str)
            .collect();
        all_targets.sort();
        for a in raw_adrs {
            for g in &a.governs {
                if !comp_ids.contains(&g.name) && !req_ids.contains(&g.name) {
                    let mut d = Diagnostic::warning(
                        "W0605",
                        format!(
                            "ADR `{}` governs unknown component or requirement `{}`",
                            a.id.name, g.name
                        ),
                        g.span,
                    );
                    if let Some(s) = suggest(&g.name, all_targets.iter().copied()) {
                        d = d.help(format!("did you mean `{s}`?"));
                    }
                    self.err(d);
                }
            }
        }
    }

    /// Synthesize executable gate checks from `component` declarations
    /// (inherited `forbids` with subtree expansion, `lock symbol`, `lock label`,
    /// and `verified_by` existence).
    pub(super) fn synthesize_component_requirement(
        &self,
        components: &[Component],
        adrs: &[Adr],
    ) -> Option<Requirement> {
        let mut checks = Vec::new();
        let by_id: HashMap<&str, &Component> =
            components.iter().map(|c| (c.id.as_str(), c)).collect();

        // Build subtree ownership globs and external package lists per component.
        let subtree_owns = |root_id: &str| -> (FileSet, Vec<String>) {
            let mut inc = Vec::new();
            let mut exc = Vec::new();
            let mut pkgs = Vec::new();
            let mut stack = vec![root_id];
            let mut seen = HashSet::new();
            while let Some(cid) = stack.pop() {
                if !seen.insert(cid) {
                    continue;
                }
                if let Some(comp) = by_id.get(cid) {
                    inc.extend(comp.owns.include.iter().cloned());
                    exc.extend(comp.owns.exclude.iter().cloned());
                    pkgs.extend(comp.packages.iter().cloned());
                }
                for child in components {
                    if child.parent.as_deref() == Some(cid) {
                        stack.push(child.id.as_str());
                    }
                }
            }
            let fs = FileSet {
                include_set: globset_of(inc.iter().map(String::as_str)),
                exclude_set: globset_of(exc.iter().map(String::as_str)),
                include: inc,
                exclude: exc,
            };
            (fs, pkgs)
        };

        for comp in components {
            if comp.external {
                continue;
            }
            // Collect effective forbids (own + ancestors)
            let mut effective_forbids: Vec<ComponentForbidSpec> = Vec::new();
            let mut cur = Some(comp);
            let mut visited = HashSet::new();
            while let Some(c) = cur {
                if !visited.insert(c.id.as_str()) {
                    break;
                }
                effective_forbids.extend(c.forbids.iter().cloned());
                cur = c.parent.as_deref().and_then(|p| by_id.get(p).copied());
            }

            if !comp.owns.is_empty() {
                for f in effective_forbids {
                    let (target_files, target_packages) = subtree_owns(&f.target);
                    let mut governing = f.per.clone();
                    for a in adrs {
                        if a.governs.iter().any(|g| g == &comp.id || g == &f.target)
                            && !governing.contains(&a.id)
                        {
                            governing.push(a.id.clone());
                        }
                    }
                    checks.push(Check {
                        label: format!("component `{}` must not import `{}`", comp.id, f.target),
                        kind: CheckKind::ComponentForbid {
                            component: comp.id.clone(),
                            files: comp.owns.clone(),
                            target: f.target.clone(),
                            target_files,
                            target_packages,
                            reason: f.reason.clone(),
                        },
                        hint: f.reason,
                        advisory: false,
                        adrs: governing,
                        line: f.line,
                    });
                }
            }

            let comp_adrs: Vec<String> = adrs
                .iter()
                .filter(|a| a.governs.iter().any(|g| g == &comp.id))
                .map(|a| a.id.clone())
                .collect();

            for ls in &comp.lock_symbols {
                let label = match &ls.file {
                    Some(f) => format!(
                        "component `{}` locked symbol `{}` in \"{f}\"",
                        comp.id, ls.symbol
                    ),
                    None => format!("component `{}` locked symbol `{}`", comp.id, ls.symbol),
                };
                checks.push(Check {
                    label,
                    kind: CheckKind::LockSymbol {
                        symbol: ls.symbol.clone(),
                        file: ls.file.clone(),
                    },
                    hint: None,
                    advisory: false,
                    adrs: comp_adrs.clone(),
                    line: ls.line,
                });
            }

            for tag in &comp.lock_labels {
                checks.push(Check {
                    label: format!("component `{}` locked `@meta-label {tag}`", comp.id),
                    kind: CheckKind::LockLabel { tag: tag.clone() },
                    hint: None,
                    advisory: false,
                    adrs: comp_adrs.clone(),
                    line: comp.line,
                });
            }

            if comp.internal {
                if let Some(parent_id) = &comp.parent {
                    let (allowed_files, _) = subtree_owns(parent_id);
                    let (target_files, _) = subtree_owns(&comp.id);
                    if !target_files.is_empty() && !allowed_files.is_empty() {
                        checks.push(Check {
                            label: format!(
                                "internal component `{}` is only imported within `{parent_id}`",
                                comp.id
                            ),
                            kind: CheckKind::ComponentVisibility {
                                component: comp.id.clone(),
                                parent: parent_id.clone(),
                                allowed_files,
                                target_files,
                            },
                            hint: Some(format!(
                                "`{}` is `internal` to `{parent_id}`; route external callers through `{parent_id}`'s public interface.",
                                comp.id
                            )),
                            advisory: false,
                            adrs: comp_adrs.clone(),
                            line: comp.line,
                        });
                    }
                }
            }

            for v in &comp.verified_by {
                checks.push(Check {
                    label: format!("component `{}` bound verifier \"{v}\"", comp.id),
                    kind: CheckKind::LockVerifier {
                        component: comp.id.clone(),
                        path: v.clone(),
                    },
                    hint: Some(format!(
                        "Restore or lock the bound verifier `{v}` for component `{}`.",
                        comp.id
                    )),
                    advisory: false,
                    adrs: comp_adrs.clone(),
                    line: comp.line,
                });
            }
        }

        if checks.is_empty() {
            return None;
        }
        Some(Requirement {
            id: Some("ARCH".into()),
            title: Some("Component boundaries, locked symbols & bound verifiers".into()),
            doc: None,
            line: components.first().map(|c| c.line).unwrap_or(1),
            synthetic: true,
            adrs: Vec::new(),
            checks,
        })
    }
}

fn is_iso_date(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let digits = |r: std::ops::Range<usize>| s[r].parse::<u32>().ok();
    let (Some(y), Some(m), Some(d)) = (digits(0..4), digits(5..7), digits(8..10)) else {
        return false;
    };
    if !(2000..=2100).contains(&y) || !(1..=12).contains(&m) || d < 1 {
        return false;
    }
    let leap = (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0);
    let max_day = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    d <= max_day
}
