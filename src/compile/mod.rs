//! Compilation pipeline: parses `.meta` source, runs static type & refinement
//! analysis (`sema`), runs compile-time formal verification (`verify`),
//! validates every regex/glob/template/policy, and lowers the verified model
//! into an executable [`Gate`].

mod arch;
mod checks;
mod exec;
pub mod prelude;

use std::collections::{HashMap, HashSet};
use std::path::Path;

use globset::{Glob, GlobBuilder, GlobSet, GlobSetBuilder};
use regex::{Regex, RegexBuilder};

use crate::diag::{suggest, Diagnostic, Source, Span};
use crate::ir::*;
use crate::sema::{self, SemanticModel};
use crate::syntax::ast::{self, Value};
use crate::syntax::parse;
use crate::verify::{self, ProofCertificate};

pub struct Compiled {
    pub gate: Option<Gate>,
    pub diagnostics: Vec<Diagnostic>,
}

impl Compiled {
    pub fn has_errors(&self) -> bool {
        self.diagnostics.iter().any(Diagnostic::is_error)
    }
}

/// Parse, formally verify, and compile an in-memory spec.
pub fn compile(src: &Source) -> Compiled {
    compile_with_dir(src, None)
}

/// Parse, resolve `include`s relative to `base_dir`, formally verify, and
/// compile a spec into an executable [`Gate`].
pub fn compile_with_dir(src: &Source, base_dir: Option<&Path>) -> Compiled {
    compile_with_overrides(src, base_dir, &verify::VerifyOverrides::default())
}

/// Like [`compile_with_dir`], overriding machine search bounds from CLI flags.
pub fn compile_with_overrides(
    src: &Source,
    base_dir: Option<&Path>,
    overrides: &verify::VerifyOverrides,
) -> Compiled {
    compile_with_trace(src, base_dir, overrides, None).compiled
}

/// Compilation output bundled with an optional captured verification trace and
/// the map of recursively included files (available even if verification failed,
/// so counterexample traces can be stamped with the exact spec digest).
pub struct CompiledWithTrace {
    pub compiled: Compiled,
    pub trace: Option<verify::TraceCapture>,
    pub included_files: std::collections::BTreeMap<String, String>,
}

/// Compile and verify while optionally extracting a concrete typed trace.
pub fn compile_with_trace(
    src: &Source,
    base_dir: Option<&Path>,
    overrides: &verify::VerifyOverrides,
    trace_req: Option<&verify::TraceRequest>,
) -> CompiledWithTrace {
    let parsed = parse(&src.text);
    if parsed.diagnostics.iter().any(Diagnostic::is_error) {
        return CompiledWithTrace {
            compiled: Compiled {
                gate: None,
                diagnostics: parsed.diagnostics,
            },
            trace: None,
            included_files: std::collections::BTreeMap::new(),
        };
    }

    let mut diags = parsed.diagnostics;
    let analyzed = sema::analyze(&parsed.file, base_dir);
    diags.extend(analyzed.diagnostics);
    let included_files = analyzed.model.included_files.clone();

    // Determine tier early so the verifier knows whether unreachable actions are errors or warnings.
    let early_tier = detect_tier(&parsed.file).unwrap_or(Tier::Standard);
    let sema_failed = diags.iter().any(Diagnostic::is_error);

    let (proof, captured_trace) = if !sema_failed {
        let (verified, cap) = verify::verify_model_with_trace(
            &analyzed.model,
            early_tier != Tier::Prototype,
            overrides,
            trace_req,
        );
        diags.extend(verified.diagnostics);
        (verified.proof, cap)
    } else {
        (ProofCertificate::default(), None)
    };

    let mut cx = Cx {
        src,
        env: HashMap::new(),
        env_order: Vec::new(),
        diags,
        tier: Tier::Standard,
        model: analyzed.model,
        proof,
    };
    let gate = cx.file(&parsed.file);
    let failed = cx.diags.iter().any(Diagnostic::is_error);
    let mut diagnostics = cx.diags;
    diagnostics.sort_by_key(|d| (d.span.start, !d.is_error()));
    CompiledWithTrace {
        compiled: Compiled {
            gate: if failed { None } else { gate },
            diagnostics,
        },
        trace: captured_trace,
        included_files,
    }
}

fn detect_tier(file: &ast::File) -> Option<Tier> {
    for item in &file.items {
        if let ast::Item::Spec(s) = item {
            for si in &s.items {
                if let ast::SpecItem::Tier(id, _) = si {
                    return Tier::parse(&id.name);
                }
            }
        }
    }
    None
}

#[derive(Clone, Debug)]
enum Resolved {
    Str(String),
    Regex { pattern: String, flags: String },
    List(Vec<String>),
}

impl Resolved {
    fn kind(&self) -> &'static str {
        match self {
            Resolved::Str(_) => "a string",
            Resolved::Regex { .. } => "a regex",
            Resolved::List(_) => "a list",
        }
    }
}

struct Binding {
    value: Resolved,
    span: Span,
    used: bool,
    builtin: bool,
}

struct Cx<'a> {
    src: &'a Source,
    env: HashMap<String, Binding>,
    env_order: Vec<String>,
    diags: Vec<Diagnostic>,
    tier: Tier,
    model: SemanticModel,
    proof: ProofCertificate,
}

pub(super) const RESERVED_COLUMNS: [&str; 4] = ["exit", "stdout", "stderr", "stdin"];

impl<'a> Cx<'a> {
    pub(super) fn err(&mut self, d: Diagnostic) {
        self.diags.push(d);
    }

    pub(super) fn line(&self, span: Span) -> usize {
        self.src.line_col(span.start).0
    }

    pub(super) fn slice(&self, span: Span) -> String {
        self.src.slice(span).to_string()
    }

    pub(super) fn slices(&self, values: &[Value]) -> String {
        values
            .iter()
            .map(|v| self.slice(v.span()))
            .collect::<Vec<_>>()
            .join(", ")
    }

    // ---- top level -----------------------------------------------------

    fn file(&mut self, file: &ast::File) -> Option<Gate> {
        for b in prelude::BUILTINS {
            self.env.insert(
                b.name.to_string(),
                Binding {
                    value: Resolved::Regex {
                        pattern: b.pattern.to_string(),
                        flags: b.flags.to_string(),
                    },
                    span: Span::default(),
                    used: false,
                    builtin: true,
                },
            );
        }

        let specs: Vec<&ast::Spec> = file
            .items
            .iter()
            .filter_map(|i| match i {
                ast::Item::Spec(s) => Some(s),
                _ => None,
            })
            .collect();
        if specs.is_empty() {
            self.err(
                Diagnostic::error("E0300", "no `spec` block found", Span::new(0, 0))
                    .help("a gate file needs exactly one `spec <name> { ... }` block"),
            );
            return None;
        }
        for extra in &specs[1..] {
            self.err(
                Diagnostic::error(
                    "E0300",
                    "only one `spec` block is allowed per file",
                    extra.name_span,
                )
                .help("merge the requirements into a single spec"),
            );
        }
        let spec = specs[0];

        // Pre-pass: tier first, so every check is compiled under the right policy.
        let mut tier_seen: Option<Span> = None;
        let mut base: Option<String> = None;
        let mut base_seen: Option<Span> = None;
        for item in &spec.items {
            match item {
                ast::SpecItem::Tier(t, span) => {
                    if let Some(prev) = tier_seen {
                        self.err(
                            Diagnostic::error("E0302", "`tier` is declared more than once", *span)
                                .note(format!("first declared on line {}", self.line(prev))),
                        );
                        continue;
                    }
                    tier_seen = Some(*span);
                    match Tier::parse(&t.name) {
                        Some(tier) => self.tier = tier,
                        None => {
                            let mut d = Diagnostic::error(
                                "E0301",
                                format!("unknown tier `{}`", t.name),
                                t.span,
                            )
                            .label("expected one of: prototype, standard, critical");
                            if let Some(s) = suggest(&t.name, Tier::NAMES) {
                                d = d.help(format!("did you mean `{s}`?"));
                            }
                            self.err(d);
                        }
                    }
                }
                ast::SpecItem::Base(b, span) => {
                    if let Some(prev) = base_seen {
                        self.err(
                            Diagnostic::error("E0302", "`base` is declared more than once", *span)
                                .note(format!("first declared on line {}", self.line(prev))),
                        );
                        continue;
                    }
                    base_seen = Some(*span);
                    if b.value.trim().is_empty() || b.value.starts_with('-') {
                        self.err(Diagnostic::error(
                            "E0303",
                            "`base` must be a git ref such as \"origin/main\"",
                            b.span,
                        ));
                    } else {
                        base = Some(b.value.clone());
                    }
                }
                _ => {}
            }
        }

        // Define `let` bindings from included files first (marked `used = true` so unused warnings stay local), then local file `let`s.
        let merged = self.model.merged_items.clone();
        let included_let_count = merged.len().saturating_sub(file.items.len());
        for (idx, item) in merged.iter().enumerate() {
            if let ast::Item::Let(l) = item {
                let from_include = idx < included_let_count;
                self.define(l, from_include);
            }
        }
        for item in &spec.items {
            if let ast::SpecItem::Let(l) = item {
                self.define(l, false);
            }
        }

        let mut protect_globs: Vec<(String, Span)> = Vec::new();
        let mut requirements = Vec::new();
        let mut loose = Vec::new();
        let mut loose_line = None;
        let mut ids: HashMap<String, Span> = HashMap::new();
        let mut raw_adrs: Vec<&ast::AdrDecl> = Vec::new();
        let mut raw_components: Vec<&ast::ComponentDecl> = Vec::new();
        let mut raw_waivers: Vec<&ast::WaiveDecl> = Vec::new();

        for item in &spec.items {
            match item {
                ast::SpecItem::Adr(a) => raw_adrs.push(a),
                ast::SpecItem::Component(c) => raw_components.push(c),
                ast::SpecItem::Waive(w) => raw_waivers.push(w),
                _ => {}
            }
        }
        let adrs = self.compile_adrs(&raw_adrs);
        let adr_ids: HashSet<String> = adrs.iter().map(|a| a.id.clone()).collect();
        let components = self.compile_components(&raw_components, &adr_ids);
        let waivers = self.compile_waivers(&raw_waivers);

        // Pin component `verified_by` files automatically in `protect` so agents cannot weaken bound tests.
        for comp in &components {
            for v in &comp.verified_by {
                protect_globs.push((v.clone(), Span::default()));
            }
        }

        // Lower top-level `law` items outside `spec` (if any) into loose checks when non-critical.
        for item in &file.items {
            if let ast::Item::Law(l) = item {
                loose_line.get_or_insert(self.line(l.span));
                loose.extend(self.lower_law(l));
            }
        }

        for item in &spec.items {
            match item {
                ast::SpecItem::Protect(values, _) => {
                    protect_globs.extend(self.globs(values));
                }
                ast::SpecItem::Req(r) => {
                    if let Some(id) = &r.id {
                        if let Some(prev) = ids.get(&id.name) {
                            let first = self.line(*prev);
                            self.err(
                                Diagnostic::error(
                                    "E0304",
                                    format!("duplicate requirement id `{}`", id.name),
                                    id.span,
                                )
                                .note(format!("first used on line {first}")),
                            );
                        } else {
                            ids.insert(id.name.clone(), id.span);
                        }
                    }
                    if let Some(req) = self.req(r, &adr_ids) {
                        requirements.push(req);
                    }
                }
                ast::SpecItem::Law(l) => {
                    if self.tier == Tier::Critical {
                        self.err(
                            Diagnostic::error(
                                "E0414",
                                "critical tier: every formal law must belong to a requirement",
                                l.span,
                            )
                            .help("wrap it in `req ID \"title\" { ... }`"),
                        );
                    }
                    loose_line.get_or_insert(self.line(l.span));
                    loose.extend(self.lower_law(l));
                }
                ast::SpecItem::Decision(d) => {
                    if self.tier == Tier::Critical {
                        self.err(
                            Diagnostic::error(
                                "E0414",
                                "critical tier: every decision table must belong to a requirement",
                                d.span,
                            )
                            .help("wrap it in `req ID \"title\" { ... }`"),
                        );
                    }
                    loose_line.get_or_insert(self.line(d.span));
                    loose.extend(self.lower_decision(d));
                }
                ast::SpecItem::Machine(m) => {
                    if self.tier == Tier::Critical {
                        self.err(
                            Diagnostic::error(
                                "E0414",
                                "critical tier: every state machine must belong to a requirement",
                                m.span,
                            )
                            .help("wrap it in `req ID \"title\" { ... }`"),
                        );
                    }
                    loose_line.get_or_insert(self.line(m.span));
                    loose.extend(self.lower_machine(m));
                }
                ast::SpecItem::Check(c) => {
                    if self.tier == Tier::Critical {
                        self.err(
                            Diagnostic::error(
                                "E0414",
                                "critical tier: every check must belong to a requirement",
                                c.span,
                            )
                            .help("wrap the check in `req ID \"title\" { ... }` so failures trace back to a requirement"),
                        );
                    }
                    loose_line.get_or_insert(self.line(c.span));
                    if let Some(check) = self.check(c, &adr_ids) {
                        loose.push(check);
                    }
                }
                ast::SpecItem::Adr(_) | ast::SpecItem::Component(_) | ast::SpecItem::Waive(_) => {}
                _ => {}
            }
        }

        if self.tier == Tier::Critical && protect_globs.is_empty() {
            self.err(
                Diagnostic::error(
                    "E0410",
                    "critical tier requires `protect`: the files the implementing agent must not change",
                    spec.name_span,
                )
                .help("e.g. `protect \"tests/acceptance/**\", \"tsconfig.json\"`, or lower the tier"),
            );
        }

        for name in std::mem::take(&mut self.env_order) {
            let b = &self.env[&name];
            if !b.used && !b.builtin {
                let span = b.span;
                self.err(
                    Diagnostic::warning(
                        "W0103",
                        format!("`{name}` is defined but never used"),
                        span,
                    )
                    .help("remove it, or reference it from a check"),
                );
            }
        }

        let comp_ids: HashSet<String> = components.iter().map(|c| c.id.clone()).collect();
        let req_ids: HashSet<String> = ids.keys().cloned().collect();
        self.validate_adr_governs(&raw_adrs, &comp_ids, &req_ids);

        // Attach ADR `governs` ids onto requirements and their checks.
        for req in &mut requirements {
            if let Some(rid) = &req.id {
                for a in &adrs {
                    if a.governs.iter().any(|g| g == rid) && !req.adrs.contains(&a.id) {
                        req.adrs.push(a.id.clone());
                    }
                }
            }
            for ch in &mut req.checks {
                for aid in &req.adrs {
                    if !ch.adrs.contains(aid) {
                        ch.adrs.push(aid.clone());
                    }
                }
            }
        }

        let protect = self.fileset(&protect_globs, &[]);

        let mut all = Vec::with_capacity(requirements.len() + 3);
        all.push(Requirement {
            id: Some("RULER".into()),
            title: Some("Gate integrity: protected files are unchanged".into()),
            doc: None,
            line: self.line(spec.span),
            synthetic: true,
            adrs: Vec::new(),
            checks: vec![
                Check {
                    label: "protected files are unchanged since the diff base".into(),
                    kind: CheckKind::RulerDiff,
                    hint: None,
                    advisory: false,
                    adrs: Vec::new(),
                    line: self.line(spec.span),
                },
                Check {
                    label: "protected files match meta.lock".into(),
                    kind: CheckKind::RulerLock,
                    hint: None,
                    advisory: false,
                    adrs: Vec::new(),
                    line: self.line(spec.span),
                },
            ],
        });
        if let Some(arch_req) = self.synthesize_component_requirement(&components, &adrs) {
            all.push(arch_req);
        }
        if !loose.is_empty() {
            all.push(Requirement {
                id: None,
                title: Some("Spec-level checks".into()),
                doc: None,
                line: loose_line.unwrap_or(1),
                synthetic: true,
                adrs: Vec::new(),
                checks: loose,
            });
        }
        all.extend(requirements);

        Some(Gate {
            name: spec.name.clone(),
            tier: self.tier,
            base,
            protect,
            proof: std::mem::take(&mut self.proof),
            model: std::mem::take(&mut self.model),
            adrs,
            components,
            waivers,
            requirements: all,
        })
    }

    pub(super) fn define(&mut self, l: &ast::Let, from_include: bool) {
        if let Some(prev) = self.env.get(&l.name.name) {
            let d = if prev.builtin {
                Diagnostic::error(
                    "E0101",
                    format!(
                        "`{}` is a built-in pattern and cannot be redefined",
                        l.name.name
                    ),
                    l.name.span,
                )
                .help("pick a different name")
            } else {
                let first = self.line(prev.span);
                Diagnostic::error(
                    "E0101",
                    format!("`{}` is defined more than once", l.name.name),
                    l.name.span,
                )
                .note(format!("first defined on line {first}"))
            };
            self.err(d);
            return;
        }
        let Some(value) = self.resolve(&l.value) else {
            return;
        };
        if let Resolved::Regex { pattern, flags } = &value {
            if self.build_regex(pattern, flags, l.value.span()).is_none() {
                return;
            }
        }
        self.env.insert(
            l.name.name.clone(),
            Binding {
                value,
                span: l.name.span,
                used: from_include,
                builtin: false,
            },
        );
        self.env_order.push(l.name.name.clone());
    }

    pub(super) fn lookup(&mut self, ident: &ast::Ident) -> Option<Resolved> {
        if let Some(b) = self.env.get_mut(&ident.name) {
            b.used = true;
            return Some(b.value.clone());
        }
        let candidates: Vec<String> = self.env.keys().cloned().collect();
        let mut d = Diagnostic::error(
            "E0102",
            format!("cannot find `{}` in this spec", ident.name),
            ident.span,
        )
        .label("not defined");
        if let Some(s) = suggest(&ident.name, candidates.iter().map(String::as_str)) {
            d = d.help(format!("did you mean `{s}`?"));
        } else if ident
            .name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c == '_')
        {
            d = d.help("string values must be quoted, e.g. \"src/**\"; names refer to `let` bindings or built-ins");
        }
        self.err(d);
        None
    }

    pub(super) fn resolve(&mut self, v: &Value) -> Option<Resolved> {
        match v {
            Value::Str(s) => Some(Resolved::Str(s.value.clone())),
            Value::Regex(r) => Some(Resolved::Regex {
                pattern: r.pattern.clone(),
                flags: r.flags.clone(),
            }),
            Value::Ref(i) => self.lookup(i),
            Value::List(items, _) => {
                let mut out = Vec::new();
                for item in items {
                    match self.resolve(item)? {
                        Resolved::Str(s) => out.push(s),
                        Resolved::List(l) => out.extend(l),
                        other => {
                            self.err(Diagnostic::error(
                                "E0201",
                                format!("lists may only contain strings, found {}", other.kind()),
                                item.span(),
                            ));
                            return None;
                        }
                    }
                }
                Some(Resolved::List(out))
            }
        }
    }

    // ---- values ----------------------------------------------------------

    pub(super) fn globs(&mut self, values: &[Value]) -> Vec<(String, Span)> {
        let mut out = Vec::new();
        for v in values {
            match self.resolve(v) {
                Some(Resolved::Str(s)) => out.push((s, v.span())),
                Some(Resolved::List(l)) => out.extend(l.into_iter().map(|s| (s, v.span()))),
                Some(other) => self.err(
                    Diagnostic::error(
                        "E0201",
                        format!("expected a file glob, found {}", other.kind()),
                        v.span(),
                    )
                    .help("globs are strings such as \"src/**/*.ts\""),
                ),
                None => {}
            }
        }
        out.into_iter()
            .filter_map(|(g, span)| self.validate_glob(&g, span).map(|g| (g, span)))
            .collect()
    }

    pub(super) fn validate_glob(&mut self, glob: &str, span: Span) -> Option<String> {
        let g = glob.strip_prefix("./").unwrap_or(glob).to_string();
        if g.is_empty() {
            self.err(Diagnostic::error("E0202", "empty glob", span));
            return None;
        }
        if g.starts_with('/') || g.split('/').any(|seg| seg == "..") {
            self.err(
                Diagnostic::error("E0203", format!("glob `{glob}` escapes the gate root"), span)
                    .help("globs are relative to the directory containing the spec; `..` and absolute paths are not allowed"),
            );
            return None;
        }
        match build_glob(&g) {
            Ok(_) => Some(g),
            Err(e) => {
                self.err(
                    Diagnostic::error("E0202", format!("invalid glob `{glob}`"), span)
                        .note(e.to_string()),
                );
                None
            }
        }
    }

    pub(super) fn fileset(
        &mut self,
        include: &[(String, Span)],
        exclude: &[(String, Span)],
    ) -> FileSet {
        FileSet {
            include: include.iter().map(|(g, _)| g.clone()).collect(),
            exclude: exclude.iter().map(|(g, _)| g.clone()).collect(),
            include_set: globset_of(include.iter().map(|(g, _)| g.as_str())),
            exclude_set: globset_of(exclude.iter().map(|(g, _)| g.as_str())),
        }
    }

    pub(super) fn selection(&mut self, sel: &ast::Selection) -> Option<FileSet> {
        let errors = self.error_count();
        let inc = self.globs(&sel.include);
        let exc = self.globs(&sel.except);
        if self.error_count() > errors {
            return None;
        }
        Some(self.fileset(&inc, &exc))
    }

    pub(super) fn error_count(&self) -> usize {
        self.diags.iter().filter(|d| d.is_error()).count()
    }

    pub(super) fn path(&mut self, v: &Value) -> Option<String> {
        match self.resolve(v)? {
            Resolved::Str(s) => {
                let p = s.strip_prefix("./").unwrap_or(&s).to_string();
                if p.starts_with('/') || p.split('/').any(|seg| seg == "..") {
                    self.err(Diagnostic::error(
                        "E0203",
                        format!("path `{s}` escapes the gate root"),
                        v.span(),
                    ));
                    return None;
                }
                Some(p)
            }
            other => {
                self.err(Diagnostic::error(
                    "E0201",
                    format!("expected a file path string, found {}", other.kind()),
                    v.span(),
                ));
                None
            }
        }
    }

    pub(super) fn pattern(&mut self, v: &Value) -> Option<Pattern> {
        let source = self.slice(v.span());
        match self.resolve(v)? {
            Resolved::Regex { pattern, flags } => {
                let regex = self.build_regex(&pattern, &flags, v.span())?;
                Some(Pattern { source, regex })
            }
            Resolved::Str(s) => {
                if s.is_empty() {
                    self.err(Diagnostic::error(
                        "E0205",
                        "empty search string matches everything",
                        v.span(),
                    ));
                    return None;
                }
                let regex =
                    Regex::new(&regex::escape(&s)).expect("escaped literal is a valid regex");
                Some(Pattern { source, regex })
            }
            Resolved::List(_) => {
                self.err(
                    Diagnostic::error(
                        "E0201",
                        "expected a regex or string, found a list",
                        v.span(),
                    )
                    .help("combine alternatives into one regex: /a|b|c/"),
                );
                None
            }
        }
    }

    pub(super) fn build_regex(&mut self, pattern: &str, flags: &str, span: Span) -> Option<Regex> {
        let mut b = RegexBuilder::new(pattern);
        for f in flags.chars() {
            match f {
                'i' => b.case_insensitive(true),
                'm' => b.multi_line(true),
                's' => b.dot_matches_new_line(true),
                'x' => b.ignore_whitespace(true),
                'U' => b.swap_greed(true),
                other => {
                    self.err(
                        Diagnostic::error("E0204", format!("unknown regex flag `{other}`"), span)
                            .help("supported flags: i (case-insensitive), m (multi-line), s (dot matches newline), x (verbose), U (lazy)"),
                    );
                    return None;
                }
            };
        }
        if pattern.is_empty() {
            self.err(Diagnostic::error(
                "E0205",
                "empty regex matches everything",
                span,
            ));
            return None;
        }
        match b.size_limit(1 << 22).build() {
            Ok(r) => Some(r),
            Err(e) => {
                let detail = e.to_string();
                let last = detail.lines().last().unwrap_or("").trim();
                let last = last.strip_prefix("error: ").unwrap_or(last).to_string();
                self.err(
                    Diagnostic::error("E0205", "invalid regex", span)
                        .label(last)
                        .note("regexes use Rust `regex` syntax (no look-around or backreferences)"),
                );
                None
            }
        }
    }
}

pub fn build_glob(pattern: &str) -> Result<Glob, globset::Error> {
    GlobBuilder::new(pattern).literal_separator(true).build()
}

pub fn globset_of<'s>(patterns: impl IntoIterator<Item = &'s str>) -> GlobSet {
    let mut b = GlobSetBuilder::new();
    for p in patterns {
        if let Ok(g) = build_glob(p) {
            b.add(g);
        }
    }
    b.build().unwrap_or_else(|_| GlobSet::empty())
}

/// An import pattern matches the module itself and anything beneath it.
pub(super) fn import_set(pattern: &str) -> Option<GlobSet> {
    let normalized = pattern.replace("::", "/");
    let p = normalized.trim_end_matches('/');
    let mut b = GlobSetBuilder::new();
    b.add(build_glob(p).ok()?);
    if !p.ends_with("**") {
        b.add(build_glob(&format!("{p}/**")).ok()?);
    }
    b.build().ok()
}

pub(super) fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

#[cfg(test)]
mod tests;
