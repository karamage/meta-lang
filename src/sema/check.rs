//! Include resolution, symbol table construction, and static type checker for
//! `meta-lang` formal models (`type`, `fn`, `law`, `decision`, `machine`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::diag::{suggest, Diagnostic, Span};
use crate::sema::types::{EnumDef, FnSig, RecordDef, Ty};
use crate::syntax::ast::*;
use crate::syntax::parse;

#[derive(Clone, Debug, Default)]
pub struct SemanticModel {
    pub enums: BTreeMap<String, EnumDef>,
    pub variant_owner: BTreeMap<String, String>,
    pub records: BTreeMap<String, RecordDef>,
    pub aliases: BTreeMap<String, Ty>,
    pub type_spans: BTreeMap<String, Span>,
    pub fns: BTreeMap<String, FnSig>,
    pub proof_exhaustive: bool,
    pub laws: Vec<(Option<String>, LawDecl)>,
    pub decisions: Vec<(Option<String>, DecisionDecl)>,
    pub machines: Vec<(Option<String>, MachineDecl)>,
    pub merged_items: Vec<Item>,
    /// Exact included file texts loaded during semantic analysis, keyed by
    /// normalized relative path (sorted for deterministic spec digest hashing).
    pub included_files: BTreeMap<String, String>,
    /// Functions defined in included files: their spans index those files,
    /// not the spec.
    pub included_fns: std::collections::BTreeSet<String>,
}

impl SemanticModel {
    /// A decision table is a total function: `(params) -> ret`.
    pub fn decision_signature(&self, name: &str) -> Option<(Vec<(String, Ty)>, Ty)> {
        let (_, d) = self.decisions.iter().find(|(_, d)| d.name.name == name)?;
        let params = d
            .params
            .iter()
            .map(|p| {
                let ty = self.resolve_type_expr_pure(&p.ty).unwrap_or(Ty::Unknown);
                (p.name.name.clone(), ty)
            })
            .collect();
        let ret = self
            .resolve_type_expr_pure(&d.ret_ty)
            .unwrap_or(Ty::Unknown);
        Some((params, ret))
    }

    pub fn resolve_type_expr_pure(&self, te: &TypeExpr) -> Option<Ty> {
        match te {
            TypeExpr::Named(id) => match id.name.as_str() {
                "Int" => Some(Ty::Int),
                "Bool" => Some(Ty::Bool),
                "Str" | "String" => Some(Ty::Str),
                other => {
                    if self.enums.contains_key(other) {
                        Some(Ty::Enum(other.to_string()))
                    } else if self.records.contains_key(other) {
                        Some(Ty::Record(other.to_string()))
                    } else {
                        self.aliases.get(other).cloned()
                    }
                }
            },
            TypeExpr::Generic { name, args, .. } => match (name.name.as_str(), args.len()) {
                ("List", 1) => Some(Ty::List(Box::new(self.resolve_type_expr_pure(&args[0])?))),
                ("Set", 1) => Some(Ty::Set(Box::new(self.resolve_type_expr_pure(&args[0])?))),
                ("Map", 2) => Some(Ty::Map(
                    Box::new(self.resolve_type_expr_pure(&args[0])?),
                    Box::new(self.resolve_type_expr_pure(&args[1])?),
                )),
                ("Option", 1) => Some(Ty::Option(Box::new(self.resolve_type_expr_pure(&args[0])?))),
                _ => None,
            },
            TypeExpr::Refined {
                base, binder, pred, ..
            } => {
                let b = self.resolve_type_expr_pure(base)?;
                Some(Ty::Refined {
                    alias: None,
                    base: Box::new(b),
                    binder: binder.name.clone(),
                    pred: pred.clone(),
                })
            }
        }
    }
}

pub struct Analyzed {
    pub model: SemanticModel,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn analyze(file: &File, base_dir: Option<&Path>) -> Analyzed {
    let mut checker = Checker {
        model: SemanticModel::default(),
        diags: Vec::new(),
        machine_actions: None,
    };

    // 1. Expand `include` directives depth-first with cycle detection.
    let mut visited = BTreeSet::new();
    let expanded = checker.expand_includes(&file.items, base_dir, base_dir, &mut visited);
    checker.model.merged_items = expanded.clone();

    // 2. Collect all `type`, `fn`, `law`, `decision`, and `machine` declarations.
    let mut raw_types: Vec<TypeDecl> = Vec::new();
    let mut raw_fns: Vec<FnDecl> = Vec::new();

    let mut contracts = Vec::new();
    for item in &expanded {
        match item {
            Item::Type(t) => raw_types.push(t.clone()),
            Item::Fn(f) => raw_fns.push(f.clone()),
            Item::Law(l) => checker.model.laws.push((None, l.clone())),
            Item::Spec(s) => {
                for si in &s.items {
                    match si {
                        SpecItem::Check(Check {
                            kind: CheckKind::JsonContract(c),
                            ..
                        }) => contracts.push(c),
                        SpecItem::ProofExhaustive(span) => {
                            if checker.model.proof_exhaustive {
                                checker.diags.push(Diagnostic::error(
                                    "E0302",
                                    "duplicate proof policy",
                                    *span,
                                ));
                            }
                            checker.model.proof_exhaustive = true;
                        }
                        SpecItem::Type(t) => raw_types.push(t.clone()),
                        SpecItem::Fn(f) => raw_fns.push(f.clone()),
                        SpecItem::Law(l) => checker.model.laws.push((None, l.clone())),
                        SpecItem::Decision(d) => checker.model.decisions.push((None, d.clone())),
                        SpecItem::Machine(m) => checker.model.machines.push((None, m.clone())),
                        SpecItem::Req(r) => {
                            let rid = r.id.as_ref().map(|i| i.name.clone());
                            for ri in &r.items {
                                match ri {
                                    ReqItem::Check(Check {
                                        kind: CheckKind::JsonContract(c),
                                        ..
                                    }) => contracts.push(c),
                                    ReqItem::Law(l) => {
                                        checker.model.laws.push((rid.clone(), l.clone()))
                                    }
                                    ReqItem::Decision(d) => {
                                        checker.model.decisions.push((rid.clone(), d.clone()))
                                    }
                                    ReqItem::Machine(m) => {
                                        checker.model.machines.push((rid.clone(), m.clone()))
                                    }
                                    _ => {}
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    // 3. Register type shells first (enums & record names), then resolve aliases/fields & refinements.
    checker.register_types(&raw_types);

    // 4. Register function signatures, then typecheck function bodies.
    checker.register_and_check_fns(&raw_fns);

    // 5. Typecheck refinement predicates on types now that functions & types are known.
    checker.check_type_refinements(&raw_types);

    for c in contracts {
        checker.check_type_expr_refinements(&c.ty);
        let ty = checker.resolve_type_expr(&c.ty);
        let env = BTreeMap::from([(c.binding.name.clone(), ty)]);
        for expr in &c.ensures {
            let actual = checker.infer_expr(expr, &env);
            checker.expect_ty(&Ty::Bool, &actual, expr.span(), "JSON 'ensure' condition");
        }
    }

    // 6. Typecheck laws, decision tables, and state machines.
    // Lowering connects certificates to declarations by kind and name.
    // Reject ambiguous identities before any proof or conformance plan exists.
    let mut declared = BTreeSet::new();
    let laws = checker.model.laws.clone();
    for (_, law) in &laws {
        if !declared.insert(("law", &law.name.name)) {
            checker.diags.push(Diagnostic::error(
                "E0224",
                format!("duplicate law '{}'", law.name.name),
                law.name.span,
            ));
        }
        checker.check_law(law);
    }

    let decisions = checker.model.decisions.clone();
    for (_, dec) in &decisions {
        if !declared.insert(("decision", &dec.name.name))
            || checker.model.fns.contains_key(&dec.name.name)
            || BUILTIN_FNS.contains(&dec.name.name.as_str())
        {
            checker.diags.push(Diagnostic::error(
                "E0224",
                format!(
                    "decision '{}' conflicts with another decision or function",
                    dec.name.name
                ),
                dec.name.span,
            ));
        }
        checker.check_decision(dec);
    }

    let machines = checker.model.machines.clone();
    for (_, mac) in &machines {
        if !declared.insert(("machine", &mac.name.name)) {
            checker.diags.push(Diagnostic::error(
                "E0224",
                format!("duplicate machine '{}'", mac.name.name),
                mac.name.span,
            ));
        }
        checker.check_machine(mac);
    }

    Analyzed {
        model: checker.model,
        diagnostics: checker.diags,
    }
}

pub(super) struct Checker {
    pub(super) model: SemanticModel,
    pub(super) diags: Vec<Diagnostic>,
    /// Inside a `machine`: each action with its step labels, so `running(a)`
    /// and `at(a.label)` can be resolved. `None` outside machines.
    pub(super) machine_actions: Option<BTreeMap<String, (bool, Vec<String>)>>,
}

const BUILTIN_TYPES: &[&str] = &["Int", "Bool", "Str", "List", "Set", "Option"];
pub(super) const BUILTIN_FNS: &[&str] = &[
    "Some",
    "abs",
    "min",
    "max",
    "clamp",
    "len",
    "is_empty",
    "sum",
    "contains",
    "starts_with",
    "ends_with",
    "is_some",
    "is_none",
    "unwrap_or",
    "insert",
    "remove",
    "append",
    "set_at",
    "map",
    "put",
    "get",
    "get_or",
    "keys",
    "values",
    "running",
    "at",
    "enabled",
];

impl Checker {
    fn expand_includes(
        &mut self,
        items: &[Item],
        base_dir: Option<&Path>,
        root_dir: Option<&Path>,
        visited: &mut BTreeSet<PathBuf>,
    ) -> Vec<Item> {
        let mut out = Vec::new();
        for item in items {
            if let Item::Include(path_lit, span) = item {
                let Some(dir) = base_dir else {
                    self.diags.push(Diagnostic::error(
                        "E0210",
                        format!(
                            "cannot resolve `include \"{}\"` without a file directory",
                            path_lit.value
                        ),
                        *span,
                    ));
                    continue;
                };
                if Path::new(&path_lit.value).is_absolute() || path_lit.value.contains("..") {
                    self.diags.push(
                        Diagnostic::error(
                            "E0210",
                            format!(
                                "include path `{}` must stay within the workspace",
                                path_lit.value
                            ),
                            path_lit.span,
                        )
                        .help("use a relative path without `..`"),
                    );
                    continue;
                }
                let target = dir.join(&path_lit.value);
                let canon = std::fs::canonicalize(&target).unwrap_or_else(|_| target.clone());
                if !visited.insert(canon.clone()) {
                    self.diags.push(Diagnostic::error(
                        "E0211",
                        format!("circular `include` detected for `{}`", path_lit.value),
                        *span,
                    ));
                    continue;
                }
                let text = match std::fs::read_to_string(&target) {
                    Ok(t) => t,
                    Err(e) => {
                        self.diags.push(Diagnostic::error(
                            "E0212",
                            format!("cannot read included file `{}`: {e}", path_lit.value),
                            path_lit.span,
                        ));
                        visited.remove(&canon);
                        continue;
                    }
                };
                let parsed = parse(&text);
                if parsed.diagnostics.iter().any(Diagnostic::is_error) {
                    self.diags.push(Diagnostic::error(
                        "E0213",
                        format!("included file `{}` contains syntax errors", path_lit.value),
                        path_lit.span,
                    ));
                    visited.remove(&canon);
                    continue;
                }
                let rel_key = root_dir
                    .and_then(|r| {
                        let r_canon = std::fs::canonicalize(r).unwrap_or_else(|_| r.to_path_buf());
                        canon.strip_prefix(&r_canon).ok()
                    })
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_else(|| path_lit.value.replace('\\', "/"));
                self.model.included_files.insert(rel_key, text);
                let child_dir = target.parent();
                let child_items =
                    self.expand_includes(&parsed.file.items, child_dir, root_dir, visited);
                for ci in child_items {
                    if matches!(ci, Item::Spec(_)) {
                        self.diags.push(
                            Diagnostic::error(
                                "E0214",
                                format!("included file `{}` must define shared `type`, `fn`, `law`, or `let` items, not a `spec`", path_lit.value),
                                path_lit.span,
                            ),
                        );
                    } else {
                        if let Item::Fn(f) = &ci {
                            self.model.included_fns.insert(f.name.name.clone());
                        }
                        out.push(ci);
                    }
                }
                visited.remove(&canon);
            } else {
                out.push(item.clone());
            }
        }
        out
    }

    fn register_types(&mut self, decls: &[TypeDecl]) {
        // First pass: check duplicate names and register enum definitions & empty record shells.
        for t in decls {
            if BUILTIN_TYPES.contains(&t.name.name.as_str()) {
                self.diags.push(Diagnostic::error(
                    "E0240",
                    format!("cannot redefine built-in type `{}`", t.name.name),
                    t.name.span,
                ));
                continue;
            }
            if let Some(&prev) = self.model.type_spans.get(&t.name.name) {
                self.diags.push(
                    Diagnostic::error(
                        "E0240",
                        format!("type `{}` is defined more than once", t.name.name),
                        t.name.span,
                    )
                    .secondary(prev, "first defined here"),
                );
                continue;
            }
            self.model
                .type_spans
                .insert(t.name.name.clone(), t.name.span);

            match &t.def {
                TypeDef::Enum(variants) => {
                    let mut vnames = Vec::new();
                    for v in variants {
                        if let Some(prev_enum) = self.model.variant_owner.get(&v.name) {
                            self.diags.push(Diagnostic::error(
                                "E0241",
                                format!(
                                    "enum variant `{}` is already used by `{prev_enum}`",
                                    v.name
                                ),
                                v.span,
                            ));
                        } else {
                            self.model
                                .variant_owner
                                .insert(v.name.clone(), t.name.name.clone());
                            vnames.push(v.name.clone());
                        }
                    }
                    self.model.enums.insert(
                        t.name.name.clone(),
                        EnumDef {
                            name: t.name.name.clone(),
                            variants: vnames,
                            symmetric: t.symmetric,
                            span: t.span,
                        },
                    );
                }
                TypeDef::Record(_) => {
                    self.model.records.insert(
                        t.name.name.clone(),
                        RecordDef {
                            name: t.name.name.clone(),
                            fields: BTreeMap::new(),
                            field_order: Vec::new(),
                            span: t.span,
                        },
                    );
                }
                TypeDef::Alias(_) => {}
            }
        }

        // Second pass: resolve aliases (supporting chains of non-cyclic aliases).
        for t in decls {
            if let TypeDef::Alias(te) = &t.def {
                let mut resolving = BTreeSet::new();
                resolving.insert(t.name.name.clone());
                let mut resolved = self.resolve_type_with_aliases(te, decls, &mut resolving);
                if let Ty::Refined { alias, .. } = &mut resolved {
                    *alias = Some(t.name.name.clone());
                }
                self.model.aliases.insert(t.name.name.clone(), resolved);
            }
        }

        // Third pass: resolve record fields.
        for t in decls {
            if let TypeDef::Record(fields) = &t.def {
                let mut fmap = BTreeMap::new();
                let mut order = Vec::new();
                for f in fields {
                    if fmap.contains_key(&f.name.name) {
                        self.diags.push(Diagnostic::error(
                            "E0243",
                            format!(
                                "duplicate field `{}` in type `{}`",
                                f.name.name, t.name.name
                            ),
                            f.name.span,
                        ));
                        continue;
                    }
                    let fty = self.resolve_type_expr(&f.ty);
                    fmap.insert(f.name.name.clone(), fty);
                    order.push(f.name.name.clone());
                }
                if let Some(rdef) = self.model.records.get_mut(&t.name.name) {
                    rdef.fields = fmap;
                    rdef.field_order = order;
                }
            }
        }
    }

    fn resolve_type_with_aliases(
        &mut self,
        te: &TypeExpr,
        decls: &[TypeDecl],
        resolving: &mut BTreeSet<String>,
    ) -> Ty {
        match te {
            TypeExpr::Named(id) => match id.name.as_str() {
                "Int" => Ty::Int,
                "Bool" => Ty::Bool,
                "Str" | "String" => Ty::Str,
                other => {
                    if self.model.enums.contains_key(other) {
                        return Ty::Enum(other.to_string());
                    }
                    if self.model.records.contains_key(other) {
                        return Ty::Record(other.to_string());
                    }
                    if let Some(existing) = self.model.aliases.get(other) {
                        return existing.clone();
                    }
                    if let Some(decl) = decls.iter().find(|d| d.name.name == other) {
                        if !resolving.insert(other.to_string()) {
                            self.diags.push(Diagnostic::error(
                                "E0242",
                                format!("cyclic type alias involving `{other}`"),
                                id.span,
                            ));
                            return Ty::Unknown;
                        }
                        if let TypeDef::Alias(rhs) = &decl.def {
                            let res = self.resolve_type_with_aliases(rhs, decls, resolving);
                            resolving.remove(other);
                            return res;
                        }
                    }
                    self.unknown_type_diag(id);
                    Ty::Unknown
                }
            },
            TypeExpr::Generic { name, args, span } => self.resolve_generic(name, args, *span),
            TypeExpr::Refined {
                base, binder, pred, ..
            } => {
                let b = self.resolve_type_with_aliases(base, decls, resolving);
                Ty::Refined {
                    alias: None,
                    base: Box::new(b),
                    binder: binder.name.clone(),
                    pred: pred.clone(),
                }
            }
        }
    }

    pub(super) fn resolve_type_expr(&mut self, te: &TypeExpr) -> Ty {
        match te {
            TypeExpr::Named(id) => match id.name.as_str() {
                "Int" => Ty::Int,
                "Bool" => Ty::Bool,
                "Str" | "String" => Ty::Str,
                other => {
                    if self.model.enums.contains_key(other) {
                        Ty::Enum(other.to_string())
                    } else if self.model.records.contains_key(other) {
                        Ty::Record(other.to_string())
                    } else if let Some(a) = self.model.aliases.get(other) {
                        a.clone()
                    } else {
                        self.unknown_type_diag(id);
                        Ty::Unknown
                    }
                }
            },
            TypeExpr::Generic { name, args, span } => self.resolve_generic(name, args, *span),
            TypeExpr::Refined {
                base, binder, pred, ..
            } => {
                let b = self.resolve_type_expr(base);
                Ty::Refined {
                    alias: None,
                    base: Box::new(b),
                    binder: binder.name.clone(),
                    pred: pred.clone(),
                }
            }
        }
    }

    fn resolve_generic(&mut self, name: &Ident, args: &[TypeExpr], span: Span) -> Ty {
        match (name.name.as_str(), args.len()) {
            ("List", 1) => Ty::List(Box::new(self.resolve_type_expr(&args[0]))),
            ("Set", 1) => Ty::Set(Box::new(self.resolve_type_expr(&args[0]))),
            ("Map", 2) => Ty::Map(
                Box::new(self.resolve_type_expr(&args[0])),
                Box::new(self.resolve_type_expr(&args[1])),
            ),
            ("Option", 1) => Ty::Option(Box::new(self.resolve_type_expr(&args[0]))),
            ("Map", _) => {
                self.diags.push(Diagnostic::error(
                    "E0244",
                    "`Map` takes exactly 2 type arguments (`Map<K, V>`)",
                    span,
                ));
                Ty::Unknown
            }
            ("List" | "Set" | "Option", _) => {
                self.diags.push(Diagnostic::error(
                    "E0244",
                    format!("`{}` takes exactly 1 type argument", name.name),
                    span,
                ));
                Ty::Unknown
            }
            _ => {
                self.diags.push(
                    Diagnostic::error(
                        "E0244",
                        format!("unknown generic type `{}`", name.name),
                        name.span,
                    )
                    .help("built-in generic types are `List<T>`, `Set<T>`, `Map<K, V>` and `Option<T>`"),
                );
                Ty::Unknown
            }
        }
    }

    fn unknown_type_diag(&mut self, id: &Ident) {
        let mut cands: Vec<&str> = BUILTIN_TYPES.to_vec();
        cands.extend(self.model.type_spans.keys().map(String::as_str));
        let mut d = Diagnostic::error("E0244", format!("unknown type `{}`", id.name), id.span);
        if let Some(s) = suggest(&id.name, cands) {
            d = d.help(format!("did you mean `{s}`?"));
        }
        self.diags.push(d);
    }

    fn check_type_refinements(&mut self, decls: &[TypeDecl]) {
        for t in decls {
            match &t.def {
                TypeDef::Alias(te) => self.check_type_expr_refinements(te),
                TypeDef::Record(fields) => {
                    for f in fields {
                        self.check_type_expr_refinements(&f.ty);
                    }
                }
                TypeDef::Enum(_) => {}
            }
        }
    }

    fn check_type_expr_refinements(&mut self, te: &TypeExpr) {
        match te {
            TypeExpr::Named(_) => {}
            TypeExpr::Generic { args, .. } => {
                for a in args {
                    self.check_type_expr_refinements(a);
                }
            }
            TypeExpr::Refined {
                base, binder, pred, ..
            } => {
                self.check_type_expr_refinements(base);
                let base_ty = self.resolve_type_expr(base);
                let mut env = BTreeMap::new();
                env.insert(binder.name.clone(), base_ty.clone());
                env.insert("self".into(), base_ty);
                let pred_ty = self.infer_expr(pred, &env);
                self.expect_ty(
                    &Ty::Bool,
                    &pred_ty,
                    pred.span(),
                    "`where` refinement predicate",
                );
            }
        }
    }

    fn register_and_check_fns(&mut self, decls: &[FnDecl]) {
        for f in decls {
            if BUILTIN_FNS.contains(&f.name.name.as_str()) {
                self.diags.push(Diagnostic::error(
                    "E0220",
                    format!("cannot redefine built-in function `{}`", f.name.name),
                    f.name.span,
                ));
                continue;
            }
            if let Some(prev) = self.model.fns.get(&f.name.name) {
                self.diags.push(
                    Diagnostic::error(
                        "E0220",
                        format!("function `{}` is defined more than once", f.name.name),
                        f.name.span,
                    )
                    .secondary(prev.span, "first defined here"),
                );
                continue;
            }
            let mut params = Vec::new();
            let mut seen = BTreeSet::new();
            for p in &f.params {
                if !seen.insert(p.name.name.clone()) {
                    self.diags.push(Diagnostic::error(
                        "E0221",
                        format!("duplicate parameter `{}`", p.name.name),
                        p.name.span,
                    ));
                }
                self.check_type_expr_refinements(&p.ty);
                params.push((p.name.name.clone(), self.resolve_type_expr(&p.ty)));
            }
            self.check_type_expr_refinements(&f.ret_ty);
            let ret_ty = self.resolve_type_expr(&f.ret_ty);
            self.model.fns.insert(
                f.name.name.clone(),
                FnSig {
                    name: f.name.name.clone(),
                    params,
                    ret_ty,
                    body: f.body.clone(),
                    span: f.span,
                },
            );
        }

        for f in decls {
            if let Some(sig) = self.model.fns.get(&f.name.name).cloned() {
                let mut env = BTreeMap::new();
                for (pname, pty) in &sig.params {
                    env.insert(pname.clone(), pty.clone());
                }
                let body_ty = self.infer_expr(&f.body, &env);
                self.expect_ty(
                    &sig.ret_ty,
                    &body_ty,
                    f.body.span(),
                    &format!("return value of `fn {}`", f.name.name),
                );
            }
        }
    }

    fn check_law(&mut self, law: &LawDecl) {
        let env = BTreeMap::new();
        let ty = self.infer_expr(&law.body, &env);
        self.expect_ty(
            &Ty::Bool,
            &ty,
            law.body.span(),
            &format!("`law {}` body", law.name.name),
        );
    }

    fn check_decision(&mut self, dec: &DecisionDecl) {
        let mut param_tys = Vec::new();
        let mut env = BTreeMap::new();
        for p in &dec.params {
            self.check_type_expr_refinements(&p.ty);
            let ty = self.resolve_type_expr(&p.ty);
            if env.insert(p.name.name.clone(), ty.clone()).is_some() {
                self.diags.push(Diagnostic::error(
                    "E0501",
                    format!(
                        "duplicate parameter `{}` in decision `{}`",
                        p.name.name, dec.name.name
                    ),
                    p.name.span,
                ));
            }
            param_tys.push((p.name.name.clone(), ty));
        }
        self.check_type_expr_refinements(&dec.ret_ty);
        let ret_ty = self.resolve_type_expr(&dec.ret_ty);

        if dec.header.len() != param_tys.len() {
            self.diags.push(Diagnostic::error(
                "E0501",
                format!(
                    "decision `{}` has {} parameter(s), but table header has {} input column(s)",
                    dec.name.name,
                    param_tys.len(),
                    dec.header.len()
                ),
                dec.span,
            ));
        } else {
            for (h, (pname, _)) in dec.header.iter().zip(&param_tys) {
                if &h.name != pname {
                    self.diags.push(
                        Diagnostic::error(
                            "E0501",
                            format!(
                                "table column `{}` does not match parameter `{pname}`",
                                h.name
                            ),
                            h.span,
                        )
                        .help(format!("rename column header to `{pname}`")),
                    );
                }
            }
        }

        if dec.rows.is_empty() {
            self.diags.push(Diagnostic::error(
                "E0502",
                format!("decision table `{}` has no rows", dec.name.name),
                dec.span,
            ));
        }

        for row in &dec.rows {
            for (pat, (_, pty)) in row.pats.iter().zip(&param_tys) {
                self.check_pat(pat, pty);
            }
            let out_ty = self.infer_expr(&row.output, &env);
            self.expect_ty(
                &ret_ty,
                &out_ty,
                row.output.span(),
                &format!("output cell in decision `{}`", dec.name.name),
            );
        }
    }

    pub(super) fn check_pat(&mut self, pat: &DecisionPat, expected: &Ty) {
        let base = expected.base();
        if matches!(base, Ty::Unknown) {
            return;
        }
        match pat {
            DecisionPat::Wildcard(_) => {}
            DecisionPat::Bool(_, sp) => {
                if !matches!(base, Ty::Bool) {
                    self.diags.push(Diagnostic::error(
                        "E0503",
                        format!("boolean pattern is not valid for `{}`", expected.display()),
                        *sp,
                    ));
                }
            }
            DecisionPat::Int(_, sp)
            | DecisionPat::Range { span: sp, .. }
            | DecisionPat::Compare { span: sp, .. } => {
                if !matches!(base, Ty::Int) {
                    self.diags.push(Diagnostic::error(
                        "E0503",
                        format!("numeric pattern is not valid for `{}`", expected.display()),
                        *sp,
                    ));
                }
            }
            DecisionPat::Str(s) => {
                if !matches!(base, Ty::Str) {
                    self.diags.push(Diagnostic::error(
                        "E0503",
                        format!("string pattern is not valid for `{}`", expected.display()),
                        s.span,
                    ));
                }
            }
            DecisionPat::Some(inner, sp) => match base {
                Ty::Option(t) => self.check_pat(inner, t),
                _ => self.diags.push(Diagnostic::error(
                    "E0503",
                    format!(
                        "`Some(...)` pattern requires `Option<T>`, found `{}`",
                        expected.display()
                    ),
                    *sp,
                )),
            },
            DecisionPat::Ident(id) => {
                if id.name == "None" {
                    if !matches!(base, Ty::Option(_)) {
                        self.diags.push(Diagnostic::error(
                            "E0503",
                            format!(
                                "`None` pattern requires `Option<T>`, found `{}`",
                                expected.display()
                            ),
                            id.span,
                        ));
                    }
                    return;
                }
                match base {
                    Ty::Enum(ename) => {
                        if let Some(edef) = self.model.enums.get(ename) {
                            if !edef.variants.contains(&id.name) {
                                let mut d = Diagnostic::error(
                                    "E0503",
                                    format!("`{}` is not a variant of `{ename}`", id.name),
                                    id.span,
                                );
                                if let Some(s) =
                                    suggest(&id.name, edef.variants.iter().map(String::as_str))
                                {
                                    d = d.help(format!("did you mean `{s}`?"));
                                }
                                self.diags.push(d);
                            }
                        }
                    }
                    _ => {
                        self.diags.push(Diagnostic::error(
                            "E0503",
                            format!(
                                "identifier pattern `{}` is not valid for `{}`",
                                id.name,
                                expected.display()
                            ),
                            id.span,
                        ));
                    }
                }
            }
            DecisionPat::Or(alts, _) => {
                for a in alts {
                    self.check_pat(a, expected);
                }
            }
        }
    }

    fn check_machine(&mut self, mac: &MachineDecl) {
        if mac.state.is_empty() {
            self.diags.push(Diagnostic::error(
                "E0520",
                format!(
                    "state machine `{}` must declare a `state {{ ... }}` block",
                    mac.name.name
                ),
                mac.name.span,
            ));
            return;
        }

        let mut state_fields = BTreeMap::new();
        for f in &mac.state {
            self.check_type_expr_refinements(&f.ty);
            let ty = self.resolve_type_expr(&f.ty);
            if state_fields.insert(f.name.name.clone(), ty).is_some() {
                self.diags.push(Diagnostic::error(
                    "E0520",
                    format!("duplicate state field `{}`", f.name.name),
                    f.name.span,
                ));
            }
        }
        let state_record_ty = Ty::AnonRecord(state_fields.clone());

        // Check `init` assigns every state field exactly once.
        let mut init_seen = BTreeSet::new();
        let empty_env = BTreeMap::new();
        for (fname, fexpr) in &mac.init {
            if !init_seen.insert(fname.name.clone()) {
                self.diags.push(Diagnostic::error(
                    "E0521",
                    format!("field `{}` initialized more than once", fname.name),
                    fname.span,
                ));
            }
            if let Some(expected_ty) = state_fields.get(&fname.name) {
                let got = self.infer_expr(fexpr, &empty_env);
                self.expect_ty(
                    expected_ty,
                    &got,
                    fexpr.span(),
                    &format!("`init` value for `{}`", fname.name),
                );
            } else {
                let mut d = Diagnostic::error(
                    "E0521",
                    format!("unknown state field `{}` in `init`", fname.name),
                    fname.span,
                );
                if let Some(s) = suggest(&fname.name, state_fields.keys().map(String::as_str)) {
                    d = d.help(format!("did you mean `{s}`?"));
                }
                self.diags.push(d);
            }
        }
        for fname in state_fields.keys() {
            if !init_seen.contains(fname) {
                self.diags.push(Diagnostic::error(
                    "E0521",
                    format!("`init` is missing state field `{fname}`"),
                    mac.init_span,
                ));
            }
        }

        // State fields are directly in scope.
        let state_env = state_fields.clone();

        self.machine_actions = Some(
            mac.actions
                .iter()
                .map(|a| {
                    let labels = a
                        .steps
                        .iter()
                        .filter_map(|st| st.label.as_ref().map(|l| l.name.clone()))
                        .collect();
                    (a.name.name.clone(), (a.is_multi_step(), labels))
                })
                .collect(),
        );
        self.check_machine_body(mac, &state_fields, &state_env, &state_record_ty);
        self.check_machine_scenarios(mac, &state_env);
        self.machine_actions = None;
    }

    fn check_machine_body(
        &mut self,
        mac: &MachineDecl,
        state_fields: &BTreeMap<String, Ty>,
        state_env: &BTreeMap<String, Ty>,
        state_record_ty: &Ty,
    ) {
        if let Some(term) = &mac.terminal {
            let ty = self.infer_expr(term, state_env);
            self.expect_ty(&Ty::Bool, &ty, term.span(), "`terminal` predicate");
        }

        // Invariants, properties, reachability goals and transition rules share one namespace.
        let mut seen_props: BTreeMap<String, &'static str> = BTreeMap::new();
        let mut claim_name = |checker: &mut Self, name: &Ident, kind: &'static str| {
            if let Some(prev) = seen_props.insert(name.name.clone(), kind) {
                checker.diags.push(Diagnostic::error(
                    "E0525",
                    format!(
                        "`{}` is already defined as {} `{prev}` in machine `{}`",
                        name.name,
                        if prev == "invariant" { "an" } else { "a" },
                        mac.name.name
                    ),
                    name.span,
                ));
            }
        };

        for inv in &mac.invariants {
            claim_name(self, &inv.name, "invariant");
            let ty = self.infer_expr(&inv.expr, state_env);
            self.expect_ty(
                &Ty::Bool,
                &ty,
                inv.expr.span(),
                &format!("invariant `{}`", inv.name.name),
            );
        }
        for r in &mac.reachables {
            claim_name(self, &r.name, "reachable");
            let ty = self.infer_expr(&r.expr, state_env);
            self.expect_ty(
                &Ty::Bool,
                &ty,
                r.expr.span(),
                &format!("reachability goal `{}`", r.name.name),
            );
        }
        for t in &mac.transitions {
            claim_name(self, &t.name, "transition");
            let mut env = state_env.clone();
            env.insert("old".into(), state_record_ty.clone());
            let ty = self.infer_expr(&t.expr, &env);
            self.expect_ty(
                &Ty::Bool,
                &ty,
                t.expr.span(),
                &format!("transition rule `{}`", t.name.name),
            );
        }
        for prop in &mac.properties {
            claim_name(self, &prop.name, "property");
            for e in prop.formula.exprs() {
                let ty = self.infer_expr(e, state_env);
                self.expect_ty(
                    &Ty::Bool,
                    &ty,
                    e.span(),
                    &format!("property `{}`", prop.name.name),
                );
            }
            self.check_temporal_well_formed(&prop.formula, prop.span);
            if !prop.assumes.is_empty() {
                if !prop.formula.is_liveness() {
                    self.diags.push(Diagnostic::error(
                        "E0527",
                        format!(
                            "`assume` on property `{}` applies only to liveness properties",
                            prop.name.name
                        ),
                        prop.span,
                    ));
                }
                let action_names: BTreeSet<&str> =
                    mac.actions.iter().map(|a| a.name.name.as_str()).collect();
                let mut seen_assumed = BTreeSet::new();
                for ov in &prop.assumes {
                    if !action_names.contains(ov.action.name.as_str()) {
                        let mut d = Diagnostic::error(
                            "E0527",
                            format!(
                                "`assume` on property `{}` names unknown action `{}`",
                                prop.name.name, ov.action.name
                            ),
                            ov.action.span,
                        );
                        if let Some(s) = suggest(&ov.action.name, action_names.iter().copied()) {
                            d = d.help(format!("did you mean `{s}`?"));
                        }
                        self.diags.push(d);
                    } else if !seen_assumed.insert(ov.action.name.clone()) {
                        self.diags.push(Diagnostic::error(
                            "E0527",
                            format!(
                                "`assume` on property `{}` names action `{}` more than once",
                                prop.name.name, ov.action.name
                            ),
                            ov.action.span,
                        ));
                    }
                }
            }
        }

        // Check quantitative `expect prob(...)` / `expect cost(...)` declarations.
        let declared_costs: BTreeSet<&str> = mac
            .actions
            .iter()
            .flat_map(|a| a.costs.iter().map(|(c, _, _)| c.name.as_str()))
            .collect();
        for ex in &mac.expects {
            match &ex.metric {
                QuantMetric::Prob(pred) => {
                    let ty = self.infer_expr(pred, state_env);
                    self.expect_ty(&Ty::Bool, &ty, pred.span(), "`expect prob(...)`");
                }
                QuantMetric::Cost { counter, .. } => {
                    if !declared_costs.contains(counter.name.as_str()) {
                        let mut d = Diagnostic::error(
                            "E0529",
                            format!(
                                "`expect cost({})` references unknown cost counter `{}` in machine `{}`",
                                counter.name, counter.name, mac.name.name
                            ),
                            counter.span,
                        );
                        if let Some(s) = suggest(&counter.name, declared_costs.iter().copied()) {
                            d = d.help(format!("did you mean `{s}`?"));
                        } else {
                            d = d.help("declare costs on actions with `action foo() cost latency = 20 { ... }`");
                        }
                        self.diags.push(d);
                    }
                }
            }
        }

        if mac.actions.is_empty() {
            self.diags.push(Diagnostic::error(
                "E0522",
                format!("state machine `{}` has no `action`s", mac.name.name),
                mac.name.span,
            ));
        }

        let mut seen_actions = BTreeSet::new();
        for act in &mac.actions {
            if !seen_actions.insert(act.name.name.clone()) {
                self.diags.push(Diagnostic::error(
                    "E0522",
                    format!(
                        "duplicate action `{}` in `{}`",
                        act.name.name, mac.name.name
                    ),
                    act.name.span,
                ));
            }
            let mut act_env = state_env.clone();
            for p in &act.params {
                self.check_type_expr_refinements(&p.ty);
                let pty = self.resolve_type_expr(&p.ty);
                if state_fields.contains_key(&p.name.name) {
                    self.diags.push(Diagnostic::error(
                        "E0524",
                        format!(
                            "parameter `{}` of action `{}` shadows a state field",
                            p.name.name, act.name.name
                        ),
                        p.name.span,
                    ));
                }
                act_env.insert(p.name.name.clone(), pty);
            }
            if let Some(req) = &act.require {
                let ty = self.infer_expr(req, &act_env);
                self.expect_ty(
                    &Ty::Bool,
                    &ty,
                    req.span(),
                    &format!("`require` guard of action `{}`", act.name.name),
                );
            }

            // Thread-local variables of a multi-step action.
            let mut local_tys: BTreeMap<String, Ty> = BTreeMap::new();
            for l in &act.locals {
                self.check_type_expr_refinements(&l.ty);
                let lty = self.resolve_type_expr(&l.ty);
                if act_env.contains_key(&l.name.name) || local_tys.contains_key(&l.name.name) {
                    self.diags.push(Diagnostic::error(
                        "E0524",
                        format!(
                            "local `{}` of action `{}` shadows a state field, parameter or local",
                            l.name.name, act.name.name
                        ),
                        l.name.span,
                    ));
                }
                let got = self.infer_expr(&l.init, &act_env);
                self.expect_ty(
                    &lty,
                    &got,
                    l.init.span(),
                    &format!("initial value of local `{}`", l.name.name),
                );
                local_tys.insert(l.name.name.clone(), lty);
            }
            if !act.locals.is_empty() && !act.is_multi_step() {
                self.diags.push(
                    Diagnostic::error(
                        "E0524",
                        format!(
                            "action `{}` declares `var` locals but has only one step",
                            act.name.name
                        ),
                        act.locals[0].span,
                    )
                    .help("locals carry values between steps; in a single step use `let x = e in ...`"),
                );
            }
            for (k, v) in &local_tys {
                act_env.insert(k.clone(), v.clone());
            }

            if act.steps.is_empty() && act.ensure.is_none() {
                self.diags.push(
                    Diagnostic::error(
                        "E0523",
                        format!(
                            "action `{}` has neither `step {{ ... }}` nor `ensure`",
                            act.name.name
                        ),
                        act.name.span,
                    )
                    .help("add a `step { field = expr }` transition block or an `ensure` postcondition"),
                );
            }
            if act.is_multi_step() {
                if let Some(ens) = &act.ensure {
                    self.diags.push(
                        Diagnostic::error(
                            "E0524",
                            format!(
                                "multi-step action `{}` cannot have an `ensure`",
                                act.name.name
                            ),
                            ens.span(),
                        )
                        .help("other actions interleave between its steps, so there is no single pre-state; state the rule as a `transition` or an `invariant`"),
                    );
                }
            }

            let mut seen_labels = BTreeSet::new();
            for st in &act.steps {
                if let Some(l) = &st.label {
                    if !seen_labels.insert(l.name.clone()) {
                        self.diags.push(Diagnostic::error(
                            "E0524",
                            format!(
                                "duplicate step label `{}` in action `{}`",
                                l.name, act.name.name
                            ),
                            l.span,
                        ));
                    }
                }
                let mut step_env = act_env.clone();
                for (cvar, cexpr) in &st.choices {
                    let cty = self.infer_expr(cexpr, &step_env);
                    let elem_ty = match cty.base() {
                        Ty::List(inner) | Ty::Set(inner) => (**inner).clone(),
                        Ty::Map(k, _) => (**k).clone(),
                        Ty::Range => Ty::Int,
                        Ty::Unknown => Ty::Unknown,
                        other => {
                            self.diags.push(Diagnostic::error(
                                "E0233",
                                format!(
                                    "`choose` requires a `List`, `Set`, `Map` or `Range`, found `{}`",
                                    other.display()
                                ),
                                cexpr.span(),
                            ));
                            Ty::Unknown
                        }
                    };
                    step_env.insert(cvar.name.clone(), elem_ty);
                }
                if let Some(aw) = &st.await_ {
                    let ty = self.infer_expr(aw, &step_env);
                    self.expect_ty(
                        &Ty::Bool,
                        &ty,
                        aw.span(),
                        &format!("`await` in action `{}`", act.name.name),
                    );
                }
                let mut assigned = BTreeSet::new();
                for (fname, fexpr) in &st.assigns {
                    if !assigned.insert(fname.name.clone()) {
                        self.diags.push(Diagnostic::error(
                            "E0523",
                            format!("`{}` is assigned twice in one step", fname.name),
                            fname.span,
                        ));
                    }
                    let target = state_fields
                        .get(&fname.name)
                        .or_else(|| local_tys.get(&fname.name));
                    if let Some(expected_ty) = target {
                        let got = self.infer_expr(fexpr, &step_env);
                        self.expect_ty(
                            expected_ty,
                            &got,
                            fexpr.span(),
                            &format!("`step` assignment to `{}`", fname.name),
                        );
                    } else {
                        let mut d = Diagnostic::error(
                            "E0523",
                            format!("unknown state field `{}` in `step`", fname.name),
                            fname.span,
                        );
                        if let Some(s) = suggest(
                            &fname.name,
                            state_fields
                                .keys()
                                .chain(local_tys.keys())
                                .map(String::as_str),
                        ) {
                            d = d.help(format!("did you mean `{s}`?"));
                        }
                        self.diags.push(d);
                    }
                }
            }
            if let Some(ens) = &act.ensure {
                // Bare names are the post-state; `old.field` is the pre-state.
                let mut ens_env = act_env;
                ens_env.insert("old".into(), state_record_ty.clone());
                let ty = self.infer_expr(ens, &ens_env);
                self.expect_ty(
                    &Ty::Bool,
                    &ty,
                    ens.span(),
                    &format!("`ensure` postcondition of action `{}`", act.name.name),
                );
            }
        }
    }

    fn check_temporal_well_formed(&mut self, formula: &Temporal, span: Span) {
        match formula {
            Temporal::Atom(_) => {}
            Temporal::Possibly(inner) => {
                if inner.has_linear_temporal_op() {
                    self.diags.push(
                        Diagnostic::error(
                            "E0528",
                            "`possibly` cannot contain linear temporal operators (`always`, `eventually`, `until`, `unless`, `leads_to`)",
                            span,
                        )
                        .help("use `possibly p` for reachability of a state predicate `p` (nested `possibly` and boolean connectives are allowed)"),
                    );
                } else {
                    self.check_temporal_well_formed(inner, span);
                }
            }
            Temporal::Not(a) | Temporal::Always(a) | Temporal::Eventually(a) => {
                self.check_temporal_well_formed(a, span);
            }
            Temporal::And(a, b)
            | Temporal::Or(a, b)
            | Temporal::Implies(a, b)
            | Temporal::Until(a, b)
            | Temporal::Unless(a, b)
            | Temporal::LeadsTo(a, b) => {
                self.check_temporal_well_formed(a, span);
                self.check_temporal_well_formed(b, span);
            }
        }
    }
}
