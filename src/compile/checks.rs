//! Lowering requirements and static checks.

use std::collections::HashSet;

use regex::Regex;

use super::{import_set, Cx};
use crate::diag::{suggest, Diagnostic, Span};
use crate::ir::*;
use crate::syntax::ast;

impl Cx<'_> {
    // ---- requirements and checks ----------------------------------------

    pub(super) fn req(&mut self, r: &ast::Req) -> Option<Requirement> {
        let id = r.id.as_ref().map(|i| i.name.clone());
        let mut doc: Option<String> = None;
        let mut checks = Vec::new();
        let mut traced = false;
        let mut check_count = 0;

        if self.tier == Tier::Critical && id.is_none() {
            self.err(
                Diagnostic::error("E0415", "critical tier: requirements need an id", r.span)
                    .help("e.g. `req AUTH-001 \"Sessions expire after 30 minutes\" { ... }`"),
            );
        }

        for item in &r.items {
            match item {
                ast::ReqItem::Doc(s, _) => {
                    doc = Some(match doc.take() {
                        Some(prev) => format!("{prev}\n{}", s.value),
                        None => s.value.clone(),
                    });
                }
                ast::ReqItem::Trace(values, span) => {
                    traced = true;
                    check_count += 1;
                    let Some(id) = &id else {
                        self.err(
                            Diagnostic::error("E0305", "`trace` needs a requirement id to look for", *span)
                                .help("give the requirement an id: `req PAY-001 \"...\" { trace \"tests/**\" }`"),
                        );
                        continue;
                    };
                    let globs = self.globs(values);
                    if globs.len() != values.len() && globs.is_empty() {
                        continue;
                    }
                    let files = self.fileset(&globs, &[]);
                    checks.push(Check {
                        label: format!("{id} is referenced by a test in {}", self.slices(values)),
                        kind: CheckKind::Trace {
                            id: id.clone(),
                            files,
                        },
                        hint: None,
                        advisory: false,
                        line: self.line(*span),
                    });
                }
                ast::ReqItem::Check(c) => {
                    check_count += 1;
                    if let Some(check) = self.check(c) {
                        checks.push(check);
                    }
                }
            }
        }

        if check_count == 0 {
            let name = id
                .clone()
                .map(|i| format!("`{i}`"))
                .unwrap_or_else(|| "this requirement".into());
            self.err(
                Diagnostic::error("E0306", format!("{name} has no checks"), r.span)
                    .note("a requirement that can never fail cannot gate anything")
                    .help("add a check such as `run \"...\" expect exit 0`, or a `trace` to tests"),
            );
        }
        if self.tier == Tier::Critical && !traced && id.is_some() {
            let span = r.id.as_ref().map(|i| i.span).unwrap_or(r.span);
            self.err(
                Diagnostic::error("E0411", "critical tier: requirement is not traced to any test", span)
                    .help("add `trace \"tests/**\"` so the gate proves a test mentions this requirement id"),
            );
        }

        Some(Requirement {
            id,
            title: r.title.as_ref().map(|t| t.value.clone()),
            doc,
            line: self.line(r.span),
            synthetic: false,
            checks,
        })
    }

    pub(super) fn check(&mut self, c: &ast::Check) -> Option<Check> {
        let mut hint = None;
        let mut advisory = false;
        for m in &c.mods {
            match m {
                ast::Modifier::Hint(h, span) => {
                    if hint.is_some() {
                        self.err(Diagnostic::error(
                            "E0307",
                            "a check can only have one `hint`",
                            *span,
                        ));
                    }
                    hint = Some(h.value.clone());
                }
                ast::Modifier::Advisory(span) => {
                    if self.tier == Tier::Critical {
                        self.err(
                            Diagnostic::error(
                                "E0412",
                                "critical tier: `advisory` checks are not allowed",
                                *span,
                            )
                            .note("in critical code a check either blocks or it does not exist"),
                        );
                    }
                    advisory = true;
                }
            }
        }
        let line = self.line(c.span);
        let (label, kind) = self.check_kind(&c.kind, c.span)?;
        Some(Check {
            label,
            kind,
            hint,
            advisory,
            line,
        })
    }

    pub(super) fn check_kind(
        &mut self,
        kind: &ast::CheckKind,
        span: Span,
    ) -> Option<(String, CheckKind)> {
        use ast::CheckKind as K;
        Some(match kind {
            K::FileExists { path } => {
                let label = format!("file {} exists", self.slice(path.span()));
                (label, CheckKind::FileExists(self.path(path)?))
            }
            K::FileAbsent { path } => {
                let label = format!("file {} absent", self.slice(path.span()));
                (label, CheckKind::FileAbsent(self.path(path)?))
            }
            K::Files { sel, assert } => {
                let sel_text = self.selection_text(sel);
                let files = self.selection(sel);
                match assert {
                    ast::FilesAssert::Contain(p) => {
                        let label =
                            format!("files {sel_text} must contain {}", self.slice(p.span()));
                        let pattern = self.pattern(p)?;
                        (
                            label,
                            CheckKind::Contains {
                                files: files?,
                                pattern,
                            },
                        )
                    }
                    ast::FilesAssert::NotContain(p) => {
                        let label =
                            format!("files {sel_text} must not contain {}", self.slice(p.span()));
                        let pattern = self.pattern(p)?;
                        (
                            label,
                            CheckKind::NotContains {
                                files: files?,
                                pattern,
                            },
                        )
                    }
                    ast::FilesAssert::MaxLines(n, nspan) => {
                        if *n <= 0 {
                            self.err(Diagnostic::error(
                                "E0308",
                                "line limit must be positive",
                                *nspan,
                            ));
                            return None;
                        }
                        let label = format!("files {sel_text} must have at most {n} lines");
                        (
                            label,
                            CheckKind::MaxLines {
                                files: files?,
                                max: *n as usize,
                            },
                        )
                    }
                    ast::FilesAssert::NotImport(targets) => {
                        let label =
                            format!("files {sel_text} must not import {}", self.slices(targets));
                        let mut out = Vec::new();
                        for (t, tspan) in self.globs(targets) {
                            let set = import_set(&t);
                            match set {
                                Some(set) => out.push(ImportTarget { pattern: t, set }),
                                None => self.err(Diagnostic::error(
                                    "E0202",
                                    format!("invalid import pattern `{t}`"),
                                    tspan,
                                )),
                            }
                        }
                        if out.is_empty() {
                            return None;
                        }
                        (
                            label,
                            CheckKind::NoImport {
                                files: files?,
                                targets: out,
                            },
                        )
                    }
                }
            }
            K::AddedLines { sel, pattern } => {
                let label = format!(
                    "added lines in {} must not contain {}",
                    self.selection_text(sel),
                    self.slice(pattern.span())
                );
                let files = self.selection(sel);
                let pattern = self.pattern(pattern)?;
                (
                    label,
                    CheckKind::AddedLines {
                        files: files?,
                        pattern,
                    },
                )
            }
            K::Each { template, requires } => {
                let label = format!(
                    "each {} requires {}",
                    self.slice(template.span),
                    requires
                        .iter()
                        .map(|r| self.slice(r.span))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                let tpl = self.template(template, true)?;
                let caps: HashSet<String> = tpl
                    .segments
                    .iter()
                    .filter_map(|s| match s {
                        TemplateSeg::Capture(c) => Some(c.clone()),
                        _ => None,
                    })
                    .collect();
                if caps.is_empty() {
                    self.err(
                        Diagnostic::error("E0309", "template has no `{capture}`", template.span)
                            .help("use `file \"...\" exists` for a single file, or capture a part: \"src/{name}.rs\""),
                    );
                    return None;
                }
                let mut reqs = Vec::new();
                for r in requires {
                    let t = self.template(r, false)?;
                    for seg in &t.segments {
                        if let TemplateSeg::Capture(c) = seg {
                            if !caps.contains(c) {
                                let mut d = Diagnostic::error(
                                    "E0309",
                                    format!("`{{{c}}}` is not captured by the source template"),
                                    r.span,
                                );
                                if let Some(s) = suggest(c, caps.iter().map(String::as_str)) {
                                    d = d.help(format!("did you mean `{{{s}}}`?"));
                                }
                                self.err(d);
                                return None;
                            }
                        }
                    }
                    reqs.push(t);
                }
                (
                    label,
                    CheckKind::Each {
                        template: tpl,
                        requires: reqs,
                    },
                )
            }
            K::Run(run) => {
                let label = format!("run {}", self.slice(run.cmd.span));
                let plan = self.run_plan(run, &[], span)?;
                (label, CheckKind::Run(plan))
            }
            K::Cases {
                cmd,
                opts,
                table,
                expects,
            } => {
                let label = format!("cases {} ({} rows)", self.slice(cmd.span), table.rows.len());
                let plan = self.cases(cmd, opts, table, expects, span)?;
                (label, CheckKind::Cases(plan))
            }
            K::Forall(f) => {
                let bindings = f
                    .bindings
                    .iter()
                    .map(|b| self.slice(b.span))
                    .collect::<Vec<_>>()
                    .join(", ");
                let cmd = f
                    .run
                    .as_ref()
                    .map(|r| self.slice(r.cmd.span))
                    .unwrap_or_default();
                let label = format!("forall {bindings}: run {cmd}");
                let plan = self.forall(f, span)?;
                (label, CheckKind::Forall(plan))
            }
        })
    }

    pub(super) fn selection_text(&self, sel: &ast::Selection) -> String {
        if sel.except.is_empty() {
            self.slices(&sel.include)
        } else {
            format!(
                "{} except {}",
                self.slices(&sel.include),
                self.slices(&sel.except)
            )
        }
    }

    pub(super) fn template(
        &mut self,
        lit: &ast::StrLit,
        allow_wildcards: bool,
    ) -> Option<Template> {
        let s = lit
            .value
            .strip_prefix("./")
            .unwrap_or(&lit.value)
            .to_string();
        if s.starts_with('/') || s.split('/').any(|seg| seg == "..") {
            self.err(Diagnostic::error(
                "E0203",
                "path template escapes the gate root",
                lit.span,
            ));
            return None;
        }
        let mut segments = Vec::new();
        let mut regex = String::from("^");
        let mut lit_buf = String::new();
        let mut seen = HashSet::new();
        let chars: Vec<char> = s.chars().collect();
        let mut i = 0;
        let flush = |lit_buf: &mut String, segments: &mut Vec<TemplateSeg>| {
            if !lit_buf.is_empty() {
                segments.push(TemplateSeg::Lit(std::mem::take(lit_buf)));
            }
        };
        while i < chars.len() {
            let c = chars[i];
            match c {
                '{' => {
                    let Some(close) = chars[i..].iter().position(|&c| c == '}') else {
                        self.err(Diagnostic::error(
                            "E0309",
                            "unclosed `{` in path template",
                            lit.span,
                        ));
                        return None;
                    };
                    let name: String = chars[i + 1..i + close].iter().collect();
                    let valid = name
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                    if !valid {
                        self.err(
                            Diagnostic::error(
                                "E0309",
                                format!("invalid capture name `{{{name}}}`"),
                                lit.span,
                            )
                            .help("capture names use letters, digits and `_`, e.g. {module}"),
                        );
                        return None;
                    }
                    if allow_wildcards {
                        if !seen.insert(name.clone()) {
                            self.err(Diagnostic::error(
                                "E0309",
                                format!("`{{{name}}}` is captured twice"),
                                lit.span,
                            ));
                            return None;
                        }
                        regex.push_str(&format!("(?P<{name}>[^/]+)"));
                    }
                    flush(&mut lit_buf, &mut segments);
                    segments.push(TemplateSeg::Capture(name));
                    i += close + 1;
                }
                '*' | '?' | '[' if !allow_wildcards => {
                    self.err(
                        Diagnostic::error(
                            "E0309",
                            "required path templates cannot contain wildcards",
                            lit.span,
                        )
                        .help("the required path must be concrete once captures are filled in"),
                    );
                    return None;
                }
                '*' => {
                    if chars.get(i + 1) == Some(&'*') {
                        if chars.get(i + 2) == Some(&'/') {
                            regex.push_str("(?:[^/]+/)*");
                            lit_buf.push_str("**/");
                            i += 3;
                        } else {
                            regex.push_str(".*");
                            lit_buf.push_str("**");
                            i += 2;
                        }
                    } else {
                        regex.push_str("[^/]*");
                        lit_buf.push('*');
                        i += 1;
                    }
                }
                '?' => {
                    regex.push_str("[^/]");
                    lit_buf.push('?');
                    i += 1;
                }
                _ => {
                    regex.push_str(&regex::escape(&c.to_string()));
                    lit_buf.push(c);
                    i += 1;
                }
            }
        }
        flush(&mut lit_buf, &mut segments);
        regex.push('$');
        let regex = Regex::new(&regex).expect("template regex is built from escaped parts");
        Some(Template {
            source: s,
            segments,
            regex,
        })
    }
}
