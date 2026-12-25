//! Lowering requirements, formal model conformance bindings, architecture
//! layers, JSON contracts, and static checks.

use std::collections::HashSet;

use regex::Regex;

use super::{import_set, Cx};
use crate::diag::{suggest, Diagnostic, Span};
use crate::ir::*;
use crate::syntax::ast;

impl Cx<'_> {
    // ---- requirements and checks ----------------------------------------

    pub(super) fn req(&mut self, r: &ast::Req, adr_ids: &HashSet<String>) -> Option<Requirement> {
        let id = r.id.as_ref().map(|i| i.name.clone());
        let mut doc: Option<String> = None;
        let mut checks = Vec::new();
        let mut traced = false;
        let mut check_count = 0;
        let mut req_adrs = Vec::new();
        for a in &r.per {
            self.validate_adr_ref(a, adr_ids);
            req_adrs.push(a.name.clone());
        }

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
                            Diagnostic::error(
                                "E0305",
                                "`trace` needs a requirement id to look for",
                                *span,
                            )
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
                        adrs: Vec::new(),
                        line: self.line(*span),
                    });
                }
                ast::ReqItem::Law(l) => {
                    check_count += 1;
                    checks.extend(self.lower_law(l));
                }
                ast::ReqItem::Decision(d) => {
                    check_count += 1;
                    checks.extend(self.lower_decision(d));
                }
                ast::ReqItem::Machine(m) => {
                    check_count += 1;
                    checks.extend(self.lower_machine(m));
                }
                ast::ReqItem::Check(c) => {
                    check_count += 1;
                    if let Some(check) = self.check(c, adr_ids) {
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
                    .help(
                        "add a formal `machine`/`decision`/`law`, a check, or a `trace` to tests",
                    ),
            );
        }
        if self.tier == Tier::Critical && !traced && id.is_some() {
            let span = r.id.as_ref().map(|i| i.span).unwrap_or(r.span);
            self.err(
                Diagnostic::error(
                    "E0411",
                    "critical tier: requirement is not traced to any test",
                    span,
                )
                .help("add `trace \"tests/**\"` so the gate proves a test mentions this requirement id"),
            );
        }

        Some(Requirement {
            id,
            title: r.title.as_ref().map(|t| t.value.clone()),
            doc,
            line: self.line(r.span),
            synthetic: false,
            adrs: req_adrs,
            checks,
        })
    }

    pub(super) fn parse_mods(
        &mut self,
        mods: &[ast::Modifier],
        adr_ids: Option<&HashSet<String>>,
    ) -> (Option<String>, bool, Vec<String>) {
        let mut hint = None;
        let mut advisory = false;
        let mut adrs = Vec::new();
        for m in mods {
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
                ast::Modifier::Per(ids, _) => {
                    for id in ids {
                        if let Some(valid) = adr_ids {
                            self.validate_adr_ref(id, valid);
                        }
                        if !adrs.contains(&id.name) {
                            adrs.push(id.name.clone());
                        }
                    }
                }
            }
        }
        (hint, advisory, adrs)
    }

    pub(super) fn lower_law(&mut self, l: &ast::LawDecl) -> Vec<Check> {
        let Some(vl) = self
            .proof
            .laws
            .iter()
            .find(|v| v.name == l.name.name)
            .cloned()
        else {
            return Vec::new();
        };
        let summary = vl.verdict();
        vec![Check {
            label: format!("law {} ({summary})", l.name.name),
            kind: CheckKind::FormalProof {
                kind: "law",
                name: l.name.name.clone(),
                summary,
            },
            hint: None,
            advisory: false,
            adrs: Vec::new(),
            line: self.line(l.span),
        }]
    }

    pub(super) fn lower_decision(&mut self, d: &ast::DecisionDecl) -> Vec<Check> {
        let (hint, advisory, adrs) = self.parse_mods(&d.mods, None);
        let Some(vd) = self
            .proof
            .decisions
            .iter()
            .find(|v| v.name == d.name.name)
            .cloned()
        else {
            return Vec::new();
        };
        let line = self.line(d.span);
        let summary = vd.verdict();
        let mut out = vec![Check {
            label: format!("decision {} ({summary})", d.name.name),
            kind: CheckKind::FormalProof {
                kind: "decision",
                name: d.name.name.clone(),
                summary,
            },
            hint: hint.clone(),
            advisory,
            adrs: adrs.clone(),
            line,
        }];

        if let Some(bind) = &d.bind {
            if let Some(run) = self.run_base(&bind.cmd, &bind.opts, bind.span) {
                if bind.protocol == ast::BindProtocol::Cli {
                    let param_names: Vec<String> =
                        d.params.iter().map(|p| p.name.name.clone()).collect();
                    self.check_placeholders(&bind.cmd, &param_names);
                }
                let proto_name = match bind.protocol {
                    ast::BindProtocol::Cli => "cli",
                    ast::BindProtocol::Json => "json",
                };
                out.push(Check {
                    label: format!(
                        "decision {} conformance via {proto_name} {} ({} vectors)",
                        d.name.name,
                        self.slice(bind.cmd.span),
                        vd.vectors.len()
                    ),
                    kind: CheckKind::DecisionConform(DecisionConformPlan {
                        decision_name: d.name.name.clone(),
                        protocol: bind.protocol.into(),
                        run,
                        vectors: vd.vectors.clone(),
                        verified: vd,
                    }),
                    hint,
                    advisory,
                    adrs,
                    line: self.line(bind.span),
                });
            }
        }
        out
    }

    pub(super) fn lower_machine(&mut self, m: &ast::MachineDecl) -> Vec<Check> {
        let (hint, advisory, adrs) = self.parse_mods(&m.mods, None);
        let Some(vm) = self
            .proof
            .machines
            .iter()
            .find(|v| v.name == m.name.name)
            .cloned()
        else {
            return Vec::new();
        };
        let line = self.line(m.span);
        let summary = vm.verdict();
        let mut out = vec![Check {
            label: format!("machine {} ({summary})", m.name.name),
            kind: CheckKind::FormalProof {
                kind: "machine",
                name: m.name.name.clone(),
                summary,
            },
            hint: hint.clone(),
            advisory,
            adrs: adrs.clone(),
            line,
        }];

        if let Some(bind) = &m.bind {
            if let Some(run) = self.run_base(&bind.cmd, &bind.opts, bind.span) {
                let proto_name = match bind.protocol {
                    ast::BindProtocol::Cli => "cli",
                    ast::BindProtocol::Json => "json",
                };
                out.push(Check {
                    label: format!(
                        "machine {} conformance via {proto_name} {} ({} traces)",
                        m.name.name,
                        self.slice(bind.cmd.span),
                        vm.traces.len()
                    ),
                    kind: CheckKind::MachineConform(Box::new(MachineConformPlan {
                        protocol: bind.protocol.into(),
                        run,
                        machine: vm,
                    })),
                    hint,
                    advisory,
                    adrs,
                    line: self.line(bind.span),
                });
            }
        }
        out
    }

    pub(super) fn check(&mut self, c: &ast::Check, adr_ids: &HashSet<String>) -> Option<Check> {
        let (hint, advisory, adrs) = self.parse_mods(&c.mods, Some(adr_ids));
        let line = self.line(c.span);
        let (label, kind) = self.check_kind(&c.kind, c.span)?;
        Some(Check {
            label,
            kind,
            hint,
            advisory,
            adrs,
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
                    ast::FilesAssert::MaxMatches(p, n, nspan) => {
                        if *n <= 0 {
                            self.err(
                                Diagnostic::error(
                                    "E0308",
                                    "the number of allowed matches must be positive",
                                    *nspan,
                                )
                                .help("to allow none, write `must not contain ...`"),
                            );
                            return None;
                        }
                        let label = format!(
                            "files {sel_text} must contain {} at most {n} times",
                            self.slice(p.span())
                        );
                        let pattern = self.pattern(p)?;
                        (
                            label,
                            CheckKind::MaxMatches {
                                files: files?,
                                pattern,
                                max: *n as usize,
                            },
                        )
                    }
                    ast::FilesAssert::MaxBytes(n, nspan) => {
                        if *n <= 0 {
                            self.err(Diagnostic::error(
                                "E0308",
                                "size limit must be positive",
                                *nspan,
                            ));
                            return None;
                        }
                        let label = format!("files {sel_text} must have at most {n} bytes");
                        (
                            label,
                            CheckKind::MaxBytes {
                                files: files?,
                                max: *n as usize,
                            },
                        )
                    }
                    ast::FilesAssert::LiveLinks => {
                        let label = format!("files {sel_text} must have live links");
                        (label, CheckKind::LiveLinks { files: files? })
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
                    ast::FilesAssert::AcyclicImports => {
                        let label = format!("files {sel_text} must have acyclic imports");
                        (label, CheckKind::AcyclicImports { files: files? })
                    }
                    ast::FilesAssert::Indexed(target) => {
                        let index = match target {
                            Some(v) => self.path(v)?,
                            None => crate::ir::DEFAULT_INDEX.to_string(),
                        };
                        let label = match target {
                            Some(_) => format!("files {sel_text} must be indexed in {index:?}"),
                            None => format!("files {sel_text} must be indexed"),
                        };
                        (
                            label,
                            CheckKind::Indexed {
                                files: files?,
                                index,
                            },
                        )
                    }
                }
            }
            K::Layers { layers } => {
                if layers.len() < 2 {
                    self.err(
                        Diagnostic::error(
                            "E0315",
                            "`layers` requires at least 2 architecture layers",
                            span,
                        )
                        .help("list layers from lowest (foundation) to highest, e.g. `layers [\"src/domain/**\", \"src/app/**\", \"src/api/**\"]`"),
                    );
                    return None;
                }
                let mut compiled_layers = Vec::new();
                for (idx, val) in layers.iter().enumerate() {
                    let gs = self.globs(std::slice::from_ref(val));
                    if gs.is_empty() {
                        return None;
                    }
                    let label_str = gs
                        .iter()
                        .map(|(g, _)| g.clone())
                        .collect::<Vec<_>>()
                        .join(", ");
                    let files = self.fileset(&gs, &[]);
                    let mut targets = Vec::new();
                    for (g, _) in &gs {
                        // Match direct file/module paths AND Rust `crate::<module>` equivalents!
                        let base_mod = g
                            .trim_end_matches("/**")
                            .trim_end_matches("/*")
                            .trim_end_matches(".rs")
                            .trim_end_matches("/mod");
                        if let Some(set) = import_set(base_mod) {
                            targets.push(ImportTarget {
                                pattern: g.clone(),
                                set,
                            });
                        }
                        if let Some(stripped) = base_mod.strip_prefix("src/") {
                            let rust_mod = format!("crate/{stripped}");
                            if let Some(set) = import_set(&rust_mod) {
                                targets.push(ImportTarget {
                                    pattern: format!("crate::{}", stripped.replace('/', "::")),
                                    set,
                                });
                            }
                        }
                    }
                    compiled_layers.push(LayerSpec {
                        index: idx,
                        label: label_str,
                        files,
                        targets,
                    });
                }
                let names = compiled_layers
                    .iter()
                    .map(|l| l.label.as_str())
                    .collect::<Vec<_>>()
                    .join(" -> ");
                (
                    format!("layers [{names}]"),
                    CheckKind::Layers {
                        layers: compiled_layers,
                    },
                )
            }
            K::JsonContract(c) => {
                let path = self.path(&c.path)?;
                let ty = self.model.resolve_type_expr_pure(&c.ty)?;
                let mut pointer = String::new();
                if let Some(p) = &c.pointer {
                    pointer.clone_from(&p.value);
                    if (!pointer.is_empty() && !pointer.starts_with('/'))
                        || pointer.match_indices('~').any(|(i, _)| {
                            !matches!(pointer.as_bytes().get(i + 1), Some(b'0' | b'1'))
                        })
                    {
                        self.err(Diagnostic::error("E0344", "invalid JSON Pointer", p.span)
                            .help("use /items/0 or the empty string for the root. Escape ~ as ~0 and / as ~1"));
                        return None;
                    }
                }
                let ensures = c
                    .ensures
                    .iter()
                    .map(|expr| JsonAssertion {
                        line: self.line(expr.span()),
                        source: self.slice(expr.span()),
                        expr: expr.clone(),
                    })
                    .collect();
                let mode = if c.each { "each" } else { "as" };
                let label = format!(
                    "json {path:?}#{pointer} {mode} {}: {}",
                    c.binding.name,
                    ty.display()
                );
                (
                    label,
                    CheckKind::JsonContract(JsonContractPlan {
                        path,
                        pointer,
                        each: c.each,
                        binding: c.binding.name.clone(),
                        ty,
                        ensures,
                    }),
                )
            }
            K::Json { path, rules } => {
                let p = self.path(path)?;
                if rules.is_empty() {
                    self.err(Diagnostic::error(
                        "E0314",
                        format!("`json \"{}\"` block has no assertions", p),
                        span,
                    ));
                    return None;
                }
                let mut compiled_rules = Vec::new();
                for r in rules {
                    let op = match &r.op {
                        ast::JsonRuleOp::Exists => CompiledJsonOp::Exists,
                        ast::JsonRuleOp::Absent => CompiledJsonOp::Absent,
                        ast::JsonRuleOp::Eq(v) => CompiledJsonOp::Eq(lower_json_val(v)),
                        ast::JsonRuleOp::Ne(v) => CompiledJsonOp::Ne(lower_json_val(v)),
                        ast::JsonRuleOp::Lt(n) => CompiledJsonOp::Lt(*n),
                        ast::JsonRuleOp::Le(n) => CompiledJsonOp::Le(*n),
                        ast::JsonRuleOp::Gt(n) => CompiledJsonOp::Gt(*n),
                        ast::JsonRuleOp::Ge(n) => CompiledJsonOp::Ge(*n),
                        ast::JsonRuleOp::Contains(s) => CompiledJsonOp::Contains(s.value.clone()),
                        ast::JsonRuleOp::Matches(v) => CompiledJsonOp::Matches(self.pattern(v)?),
                        ast::JsonRuleOp::HasKey(s) => CompiledJsonOp::HasKey(s.value.clone()),
                        ast::JsonRuleOp::NotHasKey(s) => CompiledJsonOp::NotHasKey(s.value.clone()),
                    };
                    compiled_rules.push(CompiledJsonRule {
                        selector: r.selector.value.clone(),
                        op,
                        line: self.line(r.span),
                    });
                }
                let label = format!("json {:?} ({} assertions)", p, compiled_rules.len());
                (
                    label,
                    CheckKind::Json {
                        path: p,
                        rules: compiled_rules,
                    },
                )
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
            K::LockSymbol { symbol, file } => {
                let fp = match file {
                    Some(v) => Some(self.path(v)?),
                    None => None,
                };
                let label = match &fp {
                    Some(f) => format!("lock symbol `{}` in \"{f}\"", symbol.value),
                    None => format!("lock symbol `{}`", symbol.value),
                };
                (
                    label,
                    CheckKind::LockSymbol {
                        symbol: symbol.value.clone(),
                        file: fp,
                    },
                )
            }
            K::LockLabel { tag } => (
                format!("lock label `{}`", tag.value),
                CheckKind::LockLabel {
                    tag: tag.value.clone(),
                },
            ),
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

fn lower_json_val(v: &ast::JsonExpected) -> serde_json::Value {
    match v {
        ast::JsonExpected::Null => serde_json::Value::Null,
        ast::JsonExpected::Bool(b) => serde_json::Value::Bool(*b),
        ast::JsonExpected::Int(n) => serde_json::Value::Number((*n).into()),
        ast::JsonExpected::Str(s) => serde_json::Value::String(s.clone()),
    }
}
