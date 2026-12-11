//! Nominal symmetry reduction for `symmetric type` enums.
//!
//! When an enum is declared `symmetric type Node = N1 | N2 | N3`, all of its
//! variants are interchangeable identities. During state-space exploration every
//! state is canonicalized to the lexicographically smallest member of its
//! symmetry orbit, giving up to an `N!` reduction in reachable states.
//!
//! Soundness guard: if a machine references a literal variant of a symmetric
//! enum (e.g. `N1` directly instead of a parameter or quantifier), that enum's
//! symmetry is broken; we report `W0545` and disable reduction for it rather
//! than risking an unsound verdict.

use std::collections::{BTreeMap, BTreeSet};

use crate::diag::{Diagnostic, Span};
use crate::sema::check::SemanticModel;
use crate::sema::eval::{Val, THREADS_KEY};
use crate::sema::types::Ty;
use crate::syntax::ast::*;

/// Active symmetric enum domains for one state machine.
#[derive(Clone, Debug, Default)]
pub(crate) struct SymmetrySpec {
    /// `(enum_name, canonical_variants)` for each sound symmetric enum used by the machine.
    pub domains: Vec<(String, Vec<String>)>,
}

impl SymmetrySpec {
    pub fn is_active(&self) -> bool {
        !self.domains.is_empty()
    }

    /// Inspect `mac` and `model` to determine which symmetric enums can be
    /// reduced soundly. Emits `W0545` for any symmetric enum whose variants are
    /// referenced literally inside the machine.
    pub fn for_machine(
        mac: &MachineDecl,
        model: &SemanticModel,
        exprs: &[&Expr],
        diags: &mut Vec<Diagnostic>,
    ) -> Self {
        let mut sym_enums: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (name, edef) in &model.enums {
            if edef.symmetric && edef.variants.len() >= 2 {
                sym_enums.insert(name.clone(), edef.variants.clone());
            }
        }
        if sym_enums.is_empty() {
            return SymmetrySpec::default();
        }

        // Only consider symmetric enums that actually appear in the machine's types.
        let mut used = BTreeSet::new();
        for f in &mac.state {
            if let Some(ty) = model.resolve_type_expr_pure(&f.ty) {
                collect_enum_tys(&ty, &mut used);
            }
        }
        for act in &mac.actions {
            for p in &act.params {
                if let Some(ty) = model.resolve_type_expr_pure(&p.ty) {
                    collect_enum_tys(&ty, &mut used);
                }
            }
        }
        sym_enums.retain(|k, _| used.contains(k));
        if sym_enums.is_empty() {
            return SymmetrySpec::default();
        }

        // Soundness check: detect any literal reference to a symmetric variant
        // in any machine expression or function called by the machine.
        let mut broken: BTreeMap<String, (String, Span)> = BTreeMap::new();
        let mut seen_fns = BTreeSet::new();
        for e in exprs {
            find_literal_variants(e, model, &sym_enums, &mut seen_fns, &mut broken);
        }
        for (ename, (vname, span)) in &broken {
            diags.push(
                Diagnostic::warning(
                    "W0545",
                    format!(
                        "symmetry of `{ename}` is broken in machine `{}` by literal variant `{vname}`; symmetry reduction disabled for `{ename}`",
                        mac.name.name
                    ),
                    *span,
                )
                .help("refer to symmetric values only through action parameters or `forall`/`exists` quantifiers"),
            );
            sym_enums.remove(ename);
        }

        SymmetrySpec {
            domains: sym_enums.into_iter().collect(),
        }
    }

    /// Canonicalize `state` under every active symmetric enum domain.
    pub fn canonicalize(&self, state: &BTreeMap<String, Val>) -> BTreeMap<String, Val> {
        let mut cur = state.clone();
        for (ename, variants) in &self.domains {
            cur = canonicalize_enum(&cur, ename, variants);
        }
        cur
    }
}

fn collect_enum_tys(ty: &Ty, out: &mut BTreeSet<String>) {
    match ty {
        Ty::Enum(n) => {
            out.insert(n.clone());
        }
        Ty::List(a) | Ty::Set(a) | Ty::Option(a) => collect_enum_tys(a, out),
        Ty::Map(k, v) => {
            collect_enum_tys(k, out);
            collect_enum_tys(v, out);
        }
        Ty::Refined { base, .. } => collect_enum_tys(base, out),
        Ty::AnonRecord(fs) => {
            for f in fs.values() {
                collect_enum_tys(f, out);
            }
        }
        _ => {}
    }
}

fn find_literal_variants(
    e: &Expr,
    model: &SemanticModel,
    sym: &BTreeMap<String, Vec<String>>,
    seen_fns: &mut BTreeSet<String>,
    broken: &mut BTreeMap<String, (String, Span)>,
) {
    match e {
        Expr::Var(id) => {
            if let Some(ename) = model.variant_owner.get(&id.name) {
                if sym.contains_key(ename) {
                    broken
                        .entry(ename.clone())
                        .or_insert_with(|| (id.name.clone(), id.span));
                }
            }
        }
        Expr::Unary { expr, .. } | Expr::Field { base: expr, .. } => {
            find_literal_variants(expr, model, sym, seen_fns, broken);
        }
        Expr::Binary { lhs, rhs, .. }
        | Expr::Index {
            base: lhs,
            index: rhs,
            ..
        }
        | Expr::Range {
            lo: lhs, hi: rhs, ..
        } => {
            find_literal_variants(lhs, model, sym, seen_fns, broken);
            find_literal_variants(rhs, model, sym, seen_fns, broken);
        }
        Expr::If {
            cond,
            then_branch,
            else_branch,
            ..
        } => {
            find_literal_variants(cond, model, sym, seen_fns, broken);
            find_literal_variants(then_branch, model, sym, seen_fns, broken);
            find_literal_variants(else_branch, model, sym, seen_fns, broken);
        }
        Expr::LetIn { value, body, .. } => {
            find_literal_variants(value, model, sym, seen_fns, broken);
            find_literal_variants(body, model, sym, seen_fns, broken);
        }
        Expr::Call { func, args, .. } => {
            for x in args {
                find_literal_variants(x, model, sym, seen_fns, broken);
            }
            if seen_fns.insert(func.name.clone()) {
                if let Some(sig) = model.fns.get(&func.name) {
                    find_literal_variants(&sig.body, model, sym, seen_fns, broken);
                }
            }
        }
        Expr::List(xs, _) | Expr::Set(xs, _) => {
            for x in xs {
                find_literal_variants(x, model, sym, seen_fns, broken);
            }
        }
        Expr::Map(entries, _) => {
            for (k, v) in entries {
                find_literal_variants(k, model, sym, seen_fns, broken);
                find_literal_variants(v, model, sym, seen_fns, broken);
            }
        }
        Expr::Record { fields, .. } => {
            for (_, v) in fields {
                find_literal_variants(v, model, sym, seen_fns, broken);
            }
        }
        Expr::With { base, updates, .. } => {
            find_literal_variants(base, model, sym, seen_fns, broken);
            for (_, v) in updates {
                find_literal_variants(v, model, sym, seen_fns, broken);
            }
        }
        Expr::Quantifier { bindings, body, .. } => {
            for b in bindings {
                if let QuantDomain::Expr(d) = &b.domain {
                    find_literal_variants(d, model, sym, seen_fns, broken);
                }
            }
            find_literal_variants(body, model, sym, seen_fns, broken);
        }
        Expr::Match {
            scrutinee, arms, ..
        } => {
            find_literal_variants(scrutinee, model, sym, seen_fns, broken);
            for a in arms {
                find_pat_variants(&a.pat, model, sym, broken);
                find_literal_variants(&a.body, model, sym, seen_fns, broken);
            }
        }
        Expr::Int(..) | Expr::Bool(..) | Expr::Str(_) => {}
    }
}

fn find_pat_variants(
    p: &DecisionPat,
    model: &SemanticModel,
    sym: &BTreeMap<String, Vec<String>>,
    broken: &mut BTreeMap<String, (String, Span)>,
) {
    match p {
        DecisionPat::Ident(id) => {
            if let Some(ename) = model.variant_owner.get(&id.name) {
                if sym.contains_key(ename) {
                    broken
                        .entry(ename.clone())
                        .or_insert_with(|| (id.name.clone(), id.span));
                }
            }
        }
        DecisionPat::Some(inner, _) => find_pat_variants(inner, model, sym, broken),
        DecisionPat::Or(alts, _) => {
            for a in alts {
                find_pat_variants(a, model, sym, broken);
            }
        }
        _ => {}
    }
}

fn canonicalize_enum(
    state: &BTreeMap<String, Val>,
    ename: &str,
    canonical: &[String],
) -> BTreeMap<String, Val> {
    let mut active = Vec::new();
    collect_active_variants_state(state, ename, &mut active);
    if active.is_empty() {
        return state.clone();
    }

    // For up to 6 active symmetric values (<= 720 permutations), compute the
    // exact lexicographic minimum across all injections onto `canonical[0..m]`.
    if active.len() <= 6 {
        let m = active.len();
        let mut perm: Vec<usize> = (0..m).collect();
        let mut best: Option<BTreeMap<String, Val>> = None;
        for_each_permutation(&mut perm, &mut |p| {
            let mapping: BTreeMap<&str, &str> = active
                .iter()
                .enumerate()
                .map(|(i, v)| (v.as_str(), canonical[p[i]].as_str()))
                .collect();
            let candidate = apply_mapping_state(state, ename, &mapping);
            if best.as_ref().is_none_or(|b| candidate < *b) {
                best = Some(candidate);
            }
        });
        return best.unwrap_or_else(|| state.clone());
    }

    // Fallback for > 6 active values: deterministic first-occurrence mapping.
    let mapping: BTreeMap<&str, &str> = active
        .iter()
        .enumerate()
        .map(|(i, v)| (v.as_str(), canonical[i].as_str()))
        .collect();
    apply_mapping_state(state, ename, &mapping)
}

fn collect_active_variants_state(
    state: &BTreeMap<String, Val>,
    ename: &str,
    out: &mut Vec<String>,
) {
    for v in state.values() {
        collect_active_variants_val(v, ename, out);
    }
}

fn collect_active_variants_val(val: &Val, ename: &str, out: &mut Vec<String>) {
    match val {
        Val::Enum { ty, variant } if ty == ename => {
            if !out.contains(variant) {
                out.push(variant.clone());
            }
        }
        Val::Record(fs) => {
            for v in fs.values() {
                collect_active_variants_val(v, ename, out);
            }
        }
        Val::List(xs) => {
            for x in xs {
                collect_active_variants_val(x, ename, out);
            }
        }
        Val::Set(xs) => {
            for x in xs {
                collect_active_variants_val(x, ename, out);
            }
        }
        Val::Map(entries) => {
            for (k, v) in entries {
                collect_active_variants_val(k, ename, out);
                collect_active_variants_val(v, ename, out);
            }
        }
        Val::Option(Some(v)) => collect_active_variants_val(v, ename, out),
        _ => {}
    }
}

fn apply_mapping_state(
    state: &BTreeMap<String, Val>,
    ename: &str,
    mapping: &BTreeMap<&str, &str>,
) -> BTreeMap<String, Val> {
    let mut out = BTreeMap::new();
    for (k, v) in state {
        let mut mapped = apply_mapping_val(v, ename, mapping);
        if k == THREADS_KEY {
            if let Val::List(ref mut ts) = mapped {
                ts.sort();
            }
        }
        out.insert(k.clone(), mapped);
    }
    out
}

fn apply_mapping_val(val: &Val, ename: &str, mapping: &BTreeMap<&str, &str>) -> Val {
    match val {
        Val::Enum { ty, variant } if ty == ename => Val::Enum {
            ty: ty.clone(),
            variant: mapping
                .get(variant.as_str())
                .map(|s| (*s).to_string())
                .unwrap_or_else(|| variant.clone()),
        },
        Val::Record(fs) => Val::Record(
            fs.iter()
                .map(|(k, v)| (k.clone(), apply_mapping_val(v, ename, mapping)))
                .collect(),
        ),
        Val::List(xs) => Val::List(
            xs.iter()
                .map(|x| apply_mapping_val(x, ename, mapping))
                .collect(),
        ),
        Val::Set(xs) => Val::Set(
            xs.iter()
                .map(|x| apply_mapping_val(x, ename, mapping))
                .collect(),
        ),
        Val::Map(entries) => Val::Map(
            entries
                .iter()
                .map(|(k, v)| {
                    (
                        apply_mapping_val(k, ename, mapping),
                        apply_mapping_val(v, ename, mapping),
                    )
                })
                .collect(),
        ),
        Val::Option(Some(v)) => Val::Option(Some(Box::new(apply_mapping_val(v, ename, mapping)))),
        other => other.clone(),
    }
}

/// Heap's algorithm for iterating all permutations in place.
fn for_each_permutation<F: FnMut(&[usize])>(a: &mut [usize], f: &mut F) {
    let n = a.len();
    let mut c = vec![0usize; n];
    f(a);
    let mut i = 0;
    while i < n {
        if c[i] < i {
            if i % 2 == 0 {
                a.swap(0, i);
            } else {
                a.swap(c[i], i);
            }
            f(a);
            c[i] += 1;
            i = 0;
        } else {
            c[i] = 0;
            i += 1;
        }
    }
}
