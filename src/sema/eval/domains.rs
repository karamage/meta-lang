//! Domain enumeration for quantifiers, verification and test synthesis.
use super::*;

/// Best-effort samples for simulation, export and shrinking.
pub fn sample_type_domain(
    ty: &Ty,
    model: &SemanticModel,
    extra_int_thresholds: &BTreeSet<i64>,
) -> Vec<Val> {
    checked_type_domain(ty, model, extra_int_thresholds).unwrap_or_default()
}

/// Verification must distinguish an invalid predicate from an empty domain.
pub fn checked_type_domain(
    ty: &Ty,
    model: &SemanticModel,
    thresholds: &BTreeSet<i64>,
) -> Result<Vec<Val>, EvalError> {
    candidates_for(ty, &EvalCtx::new(model), thresholds, 0)
}

fn candidates_for(
    ty: &Ty,
    ctx: &EvalCtx,
    extra_int_thresholds: &BTreeSet<i64>,
    depth: usize,
) -> Result<Vec<Val>, EvalError> {
    if depth > 32 {
        return Err(EvalError {
            message: "recursive type has no finite enumeration".into(),
            span: Span::default(),
            related: None,
        });
    }
    let model = ctx.model;
    let nested = |ty: &Ty| candidates_for(ty, ctx, extra_int_thresholds, depth + 1);
    let candidates: Vec<Val> = match ty.base() {
        Ty::Bool => vec![Val::Bool(false), Val::Bool(true)],
        Ty::Enum(ename) => model
            .enums
            .get(ename)
            .map(|edef| {
                edef.variants
                    .iter()
                    .map(|v| Val::Enum {
                        ty: ename.clone(),
                        variant: v.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        Ty::Int => {
            let (lo, hi, mut t) = infer_int_bounds(ty);
            t.extend(extra_int_thresholds.iter().copied());
            let mut points = partition_interval(lo, hi, &t);
            // The default sample window must never hide an explicit boundary.
            for &n in &t {
                points.extend([n.saturating_sub(1), n, n.saturating_add(1)]);
            }
            points.sort_unstable();
            points.dedup();
            points.into_iter().map(Val::Int).collect()
        }
        Ty::Str => {
            let mut strs = BTreeSet::new();
            let mut cur = ty;
            while let Ty::Refined { base, pred, .. } = cur {
                collect_expr_strs(pred, &mut strs);
                cur = base;
            }
            strs.insert(String::new());
            strs.insert("a".into());
            strs.insert("test".into());
            strs.into_iter().map(Val::Str).collect()
        }
        Ty::Option(inner) => {
            let mut out = vec![Val::Option(None)];
            for v in nested(inner)? {
                out.push(Val::Option(Some(Box::new(v))));
            }
            out
        }
        Ty::Record(rname) => {
            let Some(rdef) = model.records.get(rname) else {
                return Ok(Vec::new());
            };
            let mut acc = vec![BTreeMap::new()];
            for fname in &rdef.field_order {
                let fty = &rdef.fields[fname];
                let fvals = nested(fty)?;
                let mut next = Vec::new();
                for map in &acc {
                    for fv in &fvals {
                        if next.len() >= 256 {
                            break;
                        }
                        let mut m = map.clone();
                        m.insert(fname.clone(), fv.clone());
                        next.push(m);
                    }
                }
                acc = next;
            }
            acc.into_iter().map(Val::Record).collect()
        }
        Ty::List(inner) => {
            let elems = nested(inner)?;
            let mut out = vec![Val::List(Vec::new())];
            if let Some(first) = elems.first() {
                out.push(Val::List(vec![first.clone()]));
            }
            out
        }
        Ty::Set(inner) => {
            let elems = nested(inner)?;
            let mut out = vec![Val::Set(BTreeSet::new())];
            if let Some(first) = elems.first() {
                let mut s = BTreeSet::new();
                s.insert(first.clone());
                out.push(Val::Set(s));
            }
            out
        }
        Ty::Map(kty, vty) => {
            let ks = nested(kty)?;
            let vs = nested(vty)?;
            let mut out = vec![Val::Map(BTreeMap::new())];
            if let (Some(k), Some(v)) = (ks.first(), vs.first()) {
                let mut m = BTreeMap::new();
                m.insert(k.clone(), v.clone());
                out.push(Val::Map(m));
            }
            out
        }
        _ => Vec::new(),
    };

    let mut valid = Vec::new();
    for value in candidates {
        if satisfies_in(&value, ty, ctx)? {
            valid.push(value);
        }
    }
    Ok(valid)
}

/// Whether `vals` is every inhabitant of `ty` (finite types, or bounded
/// integer refinements small enough to have been enumerated in full).
pub fn domain_is_complete(ty: &Ty, vals: &[Val], model: &SemanticModel) -> bool {
    match ty.base() {
        Ty::Bool | Ty::Enum(_) => true,
        Ty::Int => match explicit_int_bounds(ty) {
            Some((lo, hi)) if hi as i128 - (lo as i128) < 4_096 => {
                let mut actual = vals.iter();
                for n in lo..=hi {
                    let value = Val::Int(n);
                    match satisfies_type(&value, ty, model) {
                        Ok(false) => {}
                        Ok(true) if actual.next() == Some(&value) => {}
                        _ => return false,
                    }
                }
                actual.next().is_none()
            }
            _ => false,
        },
        _ => false,
    }
}

const LIMIT: i128 = 4096;

/// Enumerate small, explicitly bounded integer refinements before falling
/// back to partitioning. No default window can justify an exact result.
pub fn bounded_integers(ty: &Ty, ctx: &EvalCtx) -> Result<Option<Vec<Val>>, EvalError> {
    let Some((lo, hi)) =
        explicit_int_bounds(ty).filter(|(lo, hi)| *hi as i128 - (*lo as i128) < LIMIT)
    else {
        return Ok(None);
    };
    let mut values = Vec::new();
    for n in lo..=hi {
        let value = Val::Int(n);
        if satisfies_in(&value, ty, ctx)? {
            values.push(value);
        }
    }
    Ok(Some(values))
}

/// Resolve a binding in the environment of its predecessors. The flag records
/// whether every possible value was visited, including in a dependent range.
pub fn quant_domain(
    binding: &QuantBind,
    ctx: &EvalCtx,
    thresholds: &BTreeSet<i64>,
) -> Result<(Vec<Val>, bool), EvalError> {
    let mut complete = true;
    let values = match &binding.domain {
        QuantDomain::Type(te) => {
            let ty = ctx
                .model
                .resolve_type_expr_pure(te)
                .ok_or_else(|| EvalError {
                    message: "unknown quantifier domain type".into(),
                    span: te.span(),
                    related: None,
                })?;
            if let Some(values) = bounded_integers(&ty, ctx)? {
                values
            } else {
                let values = candidates_for(&ty, ctx, thresholds, 0)?;
                complete = domain_is_complete(&ty, &values, ctx.model);
                values
            }
        }
        QuantDomain::Expr(e) => match eval_expr(e, ctx)? {
            Val::List(xs) => xs,
            Val::Set(xs) => xs.into_iter().collect(),
            Val::Map(entries) => entries.into_keys().collect(),
            Val::Range { lo, hi } if hi as i128 - (lo as i128) < LIMIT => {
                (lo..=hi).map(Val::Int).collect()
            }
            Val::Range { lo, hi } => {
                complete = false;
                partition_interval(lo, hi, thresholds)
                    .into_iter()
                    .map(Val::Int)
                    .collect()
            }
            _ => {
                return Err(EvalError {
                    message: "expected a finite collection or range".into(),
                    span: e.span(),
                    related: None,
                })
            }
        },
    };
    Ok((values, complete))
}
