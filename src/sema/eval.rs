//! Pure, deterministic total evaluator for `meta-lang` expressions, patterns,
//! and refinement predicates.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::diag::Span;
use crate::sema::check::SemanticModel;
use crate::sema::types::Ty;
use crate::syntax::ast::*;

pub use crate::sema::domain::*;
mod domains;
pub use domains::*;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(untagged)]
pub enum Val {
    Int(i64),
    Bool(bool),
    Str(String),
    Enum {
        ty: String,
        variant: String,
    },
    Record(BTreeMap<String, Val>),
    List(Vec<Val>),
    Set(BTreeSet<Val>),
    #[serde(serialize_with = "serialize_val_map")]
    Map(BTreeMap<Val, Val>),
    Option(Option<Box<Val>>),
    Range {
        lo: i64,
        hi: i64,
    },
}

fn serialize_val_map<S>(map: &BTreeMap<Val, Val>, s: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    let str_keys = map
        .keys()
        .all(|k| matches!(k, Val::Str(_) | Val::Enum { .. }));
    if str_keys {
        use serde::ser::SerializeMap;
        let mut m = s.serialize_map(Some(map.len()))?;
        for (k, v) in map {
            let ks = match k {
                Val::Str(x) | Val::Enum { variant: x, .. } => x.as_str(),
                _ => unreachable!(),
            };
            m.serialize_entry(ks, v)?;
        }
        m.end()
    } else {
        let pairs: Vec<(&Val, &Val)> = map.iter().collect();
        pairs.serialize(s)
    }
}

impl Val {
    pub fn display(&self) -> String {
        match self {
            Val::Int(n) => n.to_string(),
            Val::Bool(b) => b.to_string(),
            Val::Str(s) => format!("{s:?}"),
            Val::Enum { variant, .. } => variant.clone(),
            Val::Record(fields) => {
                let inner = fields
                    .iter()
                    .map(|(k, v)| format!("{k}: {}", v.display()))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("{{ {inner} }}")
            }
            Val::List(xs) => {
                let inner = xs.iter().map(Val::display).collect::<Vec<_>>().join(", ");
                format!("[{inner}]")
            }
            Val::Set(xs) => {
                let inner = xs.iter().map(Val::display).collect::<Vec<_>>().join(", ");
                format!("{{{inner}}}")
            }
            Val::Map(entries) => {
                if entries.is_empty() {
                    "{=>}".into()
                } else {
                    let inner = entries
                        .iter()
                        .map(|(k, v)| format!("{} => {}", k.display(), v.display()))
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!("{{ {inner} }}")
                }
            }
            Val::Option(None) => "None".into(),
            Val::Option(Some(v)) => format!("Some({})", v.display()),
            Val::Range { lo, hi } => format!("{lo}..={hi}"),
        }
    }

    /// Plain string representation for CLI placeholder substitution & stdout matching.
    pub fn to_cli_string(&self) -> String {
        match self {
            Val::Int(n) => n.to_string(),
            Val::Bool(b) => b.to_string(),
            Val::Str(s) => s.clone(),
            Val::Enum { variant, .. } => variant.clone(),
            Val::Option(None) => "".into(),
            Val::Option(Some(v)) => v.to_cli_string(),
            other => serde_json::to_string(&other.to_json()).unwrap_or_else(|_| other.display()),
        }
    }

    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Val::Int(n) => serde_json::Value::Number((*n).into()),
            Val::Bool(b) => serde_json::Value::Bool(*b),
            Val::Str(s) => serde_json::Value::String(s.clone()),
            Val::Enum { variant, .. } => serde_json::Value::String(variant.clone()),
            Val::Record(fields) => {
                let mut map = serde_json::Map::new();
                for (k, v) in fields {
                    map.insert(k.clone(), v.to_json());
                }
                serde_json::Value::Object(map)
            }
            Val::List(xs) => serde_json::Value::Array(xs.iter().map(Val::to_json).collect()),
            Val::Set(xs) => serde_json::Value::Array(xs.iter().map(Val::to_json).collect()),
            Val::Map(entries) => {
                let str_keys = entries
                    .keys()
                    .all(|k| matches!(k, Val::Str(_) | Val::Enum { .. }));
                if str_keys {
                    let mut map = serde_json::Map::new();
                    for (k, v) in entries {
                        let ks = match k {
                            Val::Str(x) | Val::Enum { variant: x, .. } => x.clone(),
                            _ => unreachable!(),
                        };
                        map.insert(ks, v.to_json());
                    }
                    serde_json::Value::Object(map)
                } else {
                    serde_json::Value::Array(
                        entries
                            .iter()
                            .map(|(k, v)| serde_json::Value::Array(vec![k.to_json(), v.to_json()]))
                            .collect(),
                    )
                }
            }
            Val::Option(None) => serde_json::Value::Null,
            Val::Option(Some(v)) => v.to_json(),
            Val::Range { lo, hi } => serde_json::json!({ "lo": lo, "hi": hi }),
        }
    }

    pub fn from_json(
        json: &serde_json::Value,
        ty: &Ty,
        model: &SemanticModel,
    ) -> Result<Val, String> {
        Self::from_json_at(json, ty, model, "$")
    }

    /// Decode and validate at the boundary. Never echo the document in diagnostics.
    pub fn from_json_at(
        json: &serde_json::Value,
        ty: &Ty,
        model: &SemanticModel,
        path: &str,
    ) -> Result<Val, String> {
        let expected = || format!("{path}: expected {}", ty.display());
        match ty {
            Ty::Refined { base, .. } => {
                let value = Self::from_json_at(json, base, model, path)?;
                match satisfies_type(&value, ty, model) {
                    Ok(true) => Ok(value),
                    Ok(false) => Err(format!("{path}: violates refinement {}", ty.display())),
                    Err(e) => Err(format!(
                        "{path}: refinement evaluation failed: {}",
                        e.message
                    )),
                }
            }
            Ty::Int => json.as_i64().map(Val::Int).ok_or_else(expected),
            Ty::Bool => json.as_bool().map(Val::Bool).ok_or_else(expected),
            Ty::Str => json
                .as_str()
                .map(|s| Val::Str(s.to_owned()))
                .ok_or_else(expected),
            Ty::Enum(name) => {
                let variant = json.as_str().ok_or_else(expected)?;
                if !model
                    .enums
                    .get(name)
                    .is_some_and(|e| e.variants.iter().any(|v| v == variant))
                {
                    return Err(format!("{path}: invalid variant of {name}"));
                }
                Ok(Val::Enum {
                    ty: name.clone(),
                    variant: variant.into(),
                })
            }
            Ty::Record(_) | Ty::AnonRecord(_) => {
                let fields = match ty {
                    Ty::Record(name) => &model.records.get(name).ok_or_else(expected)?.fields,
                    Ty::AnonRecord(fields) => fields,
                    _ => unreachable!(),
                };
                let obj = json.as_object().ok_or_else(expected)?;
                let mut out = BTreeMap::new();
                for (field, fty) in fields {
                    let location = format!("{path}/{field}");
                    let fv = obj
                        .get(field)
                        .ok_or_else(|| format!("{location}: missing required field"))?;
                    out.insert(
                        field.clone(),
                        Self::from_json_at(fv, fty, model, &location)?,
                    );
                }
                Ok(Val::Record(out))
            }
            Ty::List(inner) | Ty::Set(inner) => {
                let items = json.as_array().ok_or_else(expected)?;
                let values = items.iter().enumerate().map(|(i, item)| {
                    Self::from_json_at(item, inner, model, &format!("{path}/{i}"))
                });
                if matches!(ty, Ty::Set(_)) {
                    Ok(Val::Set(values.collect::<Result<_, _>>()?))
                } else {
                    Ok(Val::List(values.collect::<Result<_, _>>()?))
                }
            }
            Ty::Map(kty, vty) => {
                let mut out = BTreeMap::new();
                let mut insert =
                    |key: &serde_json::Value, value: &serde_json::Value, location: String| {
                        let k = Self::from_json_at(key, kty, model, &location)?;
                        let v = Self::from_json_at(value, vty, model, &location)?;
                        if out.insert(k, v).is_some() {
                            return Err(format!("{location}: duplicate map key"));
                        }
                        Ok(())
                    };
                if let Some(obj) = json.as_object() {
                    for (key, v) in obj {
                        let part = key.replace('~', "~0").replace('/', "~1");
                        insert(
                            &serde_json::Value::String(key.clone()),
                            v,
                            format!("{path}/{part}"),
                        )?;
                    }
                } else {
                    for (i, entry) in json.as_array().ok_or_else(expected)?.iter().enumerate() {
                        let Some([k, v]) = entry.as_array().map(Vec::as_slice) else {
                            return Err(format!("{path}/{i}: expected [key, value] pair"));
                        };
                        insert(k, v, format!("{path}/{i}"))?;
                    }
                }
                Ok(Val::Map(out))
            }
            Ty::Option(_) if json.is_null() => Ok(Val::Option(None)),
            Ty::Option(inner) => Ok(Val::Option(Some(Box::new(Self::from_json_at(
                json, inner, model, path,
            )?)))),
            _ => Err(expected()),
        }
    }
}

#[derive(Clone, Debug)]
pub struct EvalError {
    pub message: String,
    pub span: Span,
    /// A second place the error involves: the call site of a function that
    /// broke its return type, or the definition whose parameter type a caller
    /// broke.
    pub related: Option<(Span, String)>,
}

impl EvalError {
    /// The error as a diagnostic with `code`, pointing at both places when it has two.
    pub fn to_diagnostic(&self, code: &'static str) -> crate::diag::Diagnostic {
        let d = crate::diag::Diagnostic::error(code, self.message.clone(), self.span);
        match &self.related {
            Some((span, label)) => d.secondary(*span, label.clone()),
            None => d,
        }
    }
}

pub struct EvalCtx<'a> {
    pub model: &'a SemanticModel,
    pub vars: BTreeMap<String, Val>,
    pub depth: usize,
    remaining: std::rc::Rc<std::cell::Cell<usize>>,
}

impl<'a> EvalCtx<'a> {
    pub fn new(model: &'a SemanticModel) -> Self {
        EvalCtx {
            model,
            vars: BTreeMap::new(),
            depth: 0,
            remaining: std::rc::Rc::new(std::cell::Cell::new(100_000)),
        }
    }

    pub fn with_vars(model: &'a SemanticModel, vars: BTreeMap<String, Val>) -> Self {
        EvalCtx {
            model,
            vars,
            depth: 0,
            remaining: std::rc::Rc::new(std::cell::Cell::new(100_000)),
        }
    }
}

pub fn eval_expr(expr: &Expr, ctx: &EvalCtx) -> Result<Val, EvalError> {
    if ctx.depth > 64 {
        return Err(EvalError {
            message: "recursion limit (64) exceeded while evaluating specification function".into(),
            span: expr.span(),
            related: None,
        });
    }

    match expr {
        Expr::Int(n, _) => Ok(Val::Int(*n)),
        Expr::Bool(b, _) => Ok(Val::Bool(*b)),
        Expr::Str(s) => Ok(Val::Str(s.value.clone())),
        Expr::Var(id) => {
            if id.name == "None" {
                return Ok(Val::Option(None));
            }
            if let Some(v) = ctx.vars.get(&id.name) {
                return Ok(v.clone());
            }
            if let Some(enum_ty) = ctx.model.variant_owner.get(&id.name) {
                return Ok(Val::Enum {
                    ty: enum_ty.clone(),
                    variant: id.name.clone(),
                });
            }
            Err(EvalError {
                message: format!("unbound variable `{}`", id.name),
                span: id.span,
                related: None,
            })
        }
        Expr::List(items, _) => {
            let mut out = Vec::with_capacity(items.len());
            for it in items {
                out.push(eval_expr(it, ctx)?);
            }
            Ok(Val::List(out))
        }
        Expr::Set(items, _) => {
            let mut out = BTreeSet::new();
            for it in items {
                out.insert(eval_expr(it, ctx)?);
            }
            Ok(Val::Set(out))
        }
        Expr::Map(entries, _) => {
            let mut out = BTreeMap::new();
            for (k, v) in entries {
                out.insert(eval_expr(k, ctx)?, eval_expr(v, ctx)?);
            }
            Ok(Val::Map(out))
        }
        Expr::Record { fields, .. } => {
            let mut map = BTreeMap::new();
            for (k, v) in fields {
                map.insert(k.name.clone(), eval_expr(v, ctx)?);
            }
            Ok(Val::Record(map))
        }
        Expr::With {
            base,
            updates,
            span,
        } => {
            let Val::Record(mut map) = eval_expr(base, ctx)? else {
                return Err(EvalError {
                    message: "`with { ... }` requires a record value".into(),
                    span: *span,
                    related: None,
                });
            };
            for (k, v) in updates {
                map.insert(k.name.clone(), eval_expr(v, ctx)?);
            }
            Ok(Val::Record(map))
        }
        Expr::Field { base, field, span } => {
            let val = eval_expr(base, ctx)?;
            match val {
                Val::Record(map) => map.get(&field.name).cloned().ok_or_else(|| EvalError {
                    message: format!("record has no field `{}`", field.name),
                    span: *span,
                    related: None,
                }),
                _ => Err(EvalError {
                    message: format!("cannot access `.{}` on non-record value", field.name),
                    span: *span,
                    related: None,
                }),
            }
        }
        Expr::Index { base, index, span } => {
            let b = eval_expr(base, ctx)?;
            let idx = eval_expr(index, ctx)?;
            match (b, idx) {
                (Val::List(xs), Val::Int(i)) => {
                    if i < 0 || (i as usize) >= xs.len() {
                        Err(EvalError {
                            message: format!("list index {i} out of bounds (length {})", xs.len()),
                            span: *span,
                            related: None,
                        })
                    } else {
                        Ok(xs[i as usize].clone())
                    }
                }
                (Val::Map(entries), key) => entries.get(&key).cloned().ok_or_else(|| EvalError {
                    message: format!("map does not contain key `{}`", key.display()),
                    span: *span,
                    related: None,
                }),
                _ => Err(EvalError {
                    message: "indexing requires a `List` (with `Int`) or a `Map`".into(),
                    span: *span,
                    related: None,
                }),
            }
        }
        Expr::Range {
            lo,
            hi,
            inclusive,
            span,
        } => {
            let (Val::Int(a), Val::Int(b)) = (eval_expr(lo, ctx)?, eval_expr(hi, ctx)?) else {
                return Err(EvalError {
                    message: "range endpoints must be integers".into(),
                    span: *span,
                    related: None,
                });
            };
            let upper = if *inclusive { b } else { b.saturating_sub(1) };
            Ok(Val::Range { lo: a, hi: upper })
        }
        Expr::Unary { op, expr, span } => {
            let v = eval_expr(expr, ctx)?;
            match (op, v) {
                (UnaryOp::Neg, Val::Int(n)) => {
                    n.checked_neg().map(Val::Int).ok_or_else(|| EvalError {
                        message: "integer overflow in negation".into(),
                        span: *span,
                        related: None,
                    })
                }
                (UnaryOp::Not, Val::Bool(b)) => Ok(Val::Bool(!b)),
                _ => Err(EvalError {
                    message: "invalid operand for unary operator".into(),
                    span: *span,
                    related: None,
                }),
            }
        }
        Expr::Binary { op, lhs, rhs, span } => eval_binary(*op, lhs, rhs, *span, ctx),
        Expr::If {
            cond,
            then_branch,
            else_branch,
            span,
        } => match eval_expr(cond, ctx)? {
            Val::Bool(true) => eval_expr(then_branch, ctx),
            Val::Bool(false) => eval_expr(else_branch, ctx),
            _ => Err(EvalError {
                message: "`if` condition must evaluate to `Bool`".into(),
                span: *span,
                related: None,
            }),
        },
        Expr::LetIn {
            name, value, body, ..
        } => {
            let v = eval_expr(value, ctx)?;
            let mut next_ctx = EvalCtx {
                model: ctx.model,
                vars: ctx.vars.clone(),
                remaining: ctx.remaining.clone(),
                depth: ctx.depth,
            };
            next_ctx.vars.insert(name.name.clone(), v);
            eval_expr(body, &next_ctx)
        }
        Expr::Call { func, args, span } => eval_call(func, args, *span, ctx),
        Expr::Quantifier {
            kind,
            bindings,
            body,
            span,
        } => eval_quantifier(*kind, bindings, body, *span, ctx),
        Expr::Match {
            scrutinee,
            arms,
            span,
        } => {
            let v = eval_expr(scrutinee, ctx)?;
            for arm in arms {
                if matches_pat(&v, &arm.pat) {
                    return eval_expr(&arm.body, ctx);
                }
            }
            Err(EvalError {
                message: format!("non-exhaustive `match` for value {}", v.display()),
                span: *span,
                related: None,
            })
        }
    }
}

fn eval_binary(
    op: BinOp,
    lhs: &Expr,
    rhs: &Expr,
    span: Span,
    ctx: &EvalCtx,
) -> Result<Val, EvalError> {
    // Short-circuit boolean connectives first!
    match op {
        BinOp::And => {
            let Val::Bool(a) = eval_expr(lhs, ctx)? else {
                return Err(EvalError {
                    message: "`and` expects `Bool`".into(),
                    span,
                    related: None,
                });
            };
            if !a {
                return Ok(Val::Bool(false));
            }
            let Val::Bool(b) = eval_expr(rhs, ctx)? else {
                return Err(EvalError {
                    message: "`and` expects `Bool`".into(),
                    span,
                    related: None,
                });
            };
            return Ok(Val::Bool(b));
        }
        BinOp::Or => {
            let Val::Bool(a) = eval_expr(lhs, ctx)? else {
                return Err(EvalError {
                    message: "`or` expects `Bool`".into(),
                    span,
                    related: None,
                });
            };
            if a {
                return Ok(Val::Bool(true));
            }
            let Val::Bool(b) = eval_expr(rhs, ctx)? else {
                return Err(EvalError {
                    message: "`or` expects `Bool`".into(),
                    span,
                    related: None,
                });
            };
            return Ok(Val::Bool(b));
        }
        BinOp::Implies => {
            let Val::Bool(a) = eval_expr(lhs, ctx)? else {
                return Err(EvalError {
                    message: "`implies` expects `Bool`".into(),
                    span,
                    related: None,
                });
            };
            if !a {
                return Ok(Val::Bool(true));
            }
            let Val::Bool(b) = eval_expr(rhs, ctx)? else {
                return Err(EvalError {
                    message: "`implies` expects `Bool`".into(),
                    span,
                    related: None,
                });
            };
            return Ok(Val::Bool(b));
        }
        BinOp::Iff => {
            let (Val::Bool(a), Val::Bool(b)) = (eval_expr(lhs, ctx)?, eval_expr(rhs, ctx)?) else {
                return Err(EvalError {
                    message: "`iff` expects `Bool`".into(),
                    span,
                    related: None,
                });
            };
            return Ok(Val::Bool(a == b));
        }
        _ => {}
    }

    let l = eval_expr(lhs, ctx)?;
    let r = eval_expr(rhs, ctx)?;

    match op {
        BinOp::Eq => Ok(Val::Bool(vals_eq(&l, &r))),
        BinOp::Ne => Ok(Val::Bool(!vals_eq(&l, &r))),
        BinOp::In | BinOp::NotIn => {
            let inside = match (&l, &r) {
                (Val::Int(x), Val::Range { lo, hi }) => x >= lo && x <= hi,
                (x, Val::List(xs)) => xs.iter().any(|item| vals_eq(x, item)),
                (x, Val::Set(xs)) => xs.iter().any(|item| vals_eq(x, item)),
                (x, Val::Map(entries)) => entries.contains_key(x),
                (Val::Str(sub), Val::Str(hay)) => hay.contains(sub.as_str()),
                _ => {
                    return Err(EvalError {
                        message: "`in` requires a `Range`, `List`, `Set` or `Str` on the right"
                            .into(),
                        span,
                        related: None,
                    });
                }
            };
            Ok(Val::Bool(if op == BinOp::In { inside } else { !inside }))
        }
        BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => match (l, r) {
            (Val::Int(a), Val::Int(b)) => {
                let res = match op {
                    BinOp::Lt => a < b,
                    BinOp::Le => a <= b,
                    BinOp::Gt => a > b,
                    BinOp::Ge => a >= b,
                    _ => unreachable!(),
                };
                Ok(Val::Bool(res))
            }
            _ => Err(EvalError {
                message: "ordering comparison expects `Int` operands".into(),
                span,
                related: None,
            }),
        },
        BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => match (l, r) {
            (Val::Str(a), Val::Str(b)) if op == BinOp::Add => Ok(Val::Str(format!("{a}{b}"))),
            (Val::Int(a), Val::Int(b)) => {
                let res = match op {
                    BinOp::Add => a.checked_add(b),
                    BinOp::Sub => a.checked_sub(b),
                    BinOp::Mul => a.checked_mul(b),
                    BinOp::Div => {
                        if b == 0 {
                            return Err(EvalError {
                                message: "division by zero in specification expression".into(),
                                span,
                                related: None,
                            });
                        }
                        a.checked_div_euclid(b)
                    }
                    BinOp::Rem => {
                        if b == 0 {
                            return Err(EvalError {
                                message: "remainder by zero in specification expression".into(),
                                span,
                                related: None,
                            });
                        }
                        a.checked_rem_euclid(b)
                    }
                    _ => unreachable!(),
                };
                res.map(Val::Int).ok_or_else(|| EvalError {
                    message: "integer arithmetic overflow in specification expression".into(),
                    span,
                    related: None,
                })
            }
            _ => Err(EvalError {
                message: format!("invalid operands for `{}`", op.symbol()),
                span,
                related: None,
            }),
        },
        _ => unreachable!(),
    }
}

fn vals_eq(a: &Val, b: &Val) -> bool {
    match (a, b) {
        (Val::Enum { variant: va, .. }, Val::Enum { variant: vb, .. }) => va == vb,
        _ => a == b,
    }
}

/// The state key under which a machine's running threads are stored.
pub const THREADS_KEY: &str = "__threads";

/// Context-only key holding the set of action names enabled in the current state
/// (populated lazily when a machine uses `enabled(action)`).
pub const ENABLED_KEY: &str = "__enabled";

/// `enabled(action)`: true when `action` is enabled in the current state.
fn eval_enabled_query(args: &[Expr], ctx: &EvalCtx) -> Option<Val> {
    let [Expr::Var(act)] = args else {
        return None;
    };
    let ok = match ctx.vars.get(ENABLED_KEY) {
        Some(Val::Set(set)) => set.contains(&Val::Str(act.name.clone())),
        _ => false,
    };
    Some(Val::Bool(ok))
}

/// `running(action)` / `at(action.step)`: count running threads of an action,
/// optionally only those about to execute the given step.
fn eval_thread_query(func: &Ident, args: &[Expr], ctx: &EvalCtx) -> Option<Val> {
    let (action, label) = match (func.name.as_str(), args) {
        ("running", [Expr::Var(a)]) => (a.name.as_str(), None),
        ("at", [Expr::Field { base, field, .. }]) => match base.as_ref() {
            Expr::Var(a) => (a.name.as_str(), Some(field.name.as_str())),
            _ => return None,
        },
        _ => return None,
    };
    let count = match ctx.vars.get(THREADS_KEY) {
        Some(Val::List(threads)) => threads
            .iter()
            .filter(|t| {
                let Val::Record(r) = t else { return false };
                matches!(r.get("action"), Some(Val::Str(a)) if a == action)
                    && label.is_none_or(|l| matches!(r.get("at"), Some(Val::Str(s)) if s == l))
            })
            .count(),
        _ => 0,
    };
    Some(Val::Int(count as i64))
}

fn eval_call(func: &Ident, args: &[Expr], span: Span, ctx: &EvalCtx) -> Result<Val, EvalError> {
    if func.name == "enabled" && !ctx.model.fns.contains_key(&func.name) {
        if let Some(v) = eval_enabled_query(args, ctx) {
            return Ok(v);
        }
    }
    if matches!(func.name.as_str(), "running" | "at") && !ctx.model.fns.contains_key(&func.name) {
        if let Some(v) = eval_thread_query(func, args, ctx) {
            return Ok(v);
        }
    }
    let mut vals = Vec::with_capacity(args.len());
    for a in args {
        vals.push(eval_expr(a, ctx)?);
    }

    match func.name.as_str() {
        "Some" if vals.len() == 1 => Ok(Val::Option(Some(Box::new(vals.remove(0))))),
        "abs" if vals.len() == 1 => match vals[0] {
            Val::Int(n) => n.checked_abs().map(Val::Int).ok_or_else(|| EvalError {
                message: "integer overflow in abs".into(),
                span,
                related: None,
            }),
            _ => Err(EvalError {
                message: "`abs` expects `Int`".into(),
                span,
                related: None,
            }),
        },
        "min" if vals.len() == 2 => match (&vals[0], &vals[1]) {
            (Val::Int(a), Val::Int(b)) => Ok(Val::Int((*a).min(*b))),
            _ => Err(EvalError {
                message: "`min` expects `(Int, Int)`".into(),
                span,
                related: None,
            }),
        },
        "max" if vals.len() == 2 => match (&vals[0], &vals[1]) {
            (Val::Int(a), Val::Int(b)) => Ok(Val::Int((*a).max(*b))),
            _ => Err(EvalError {
                message: "`max` expects `(Int, Int)`".into(),
                span,
                related: None,
            }),
        },
        "clamp" if vals.len() == 3 => match (&vals[0], &vals[1], &vals[2]) {
            (Val::Int(x), Val::Int(lo), Val::Int(hi)) => Ok(Val::Int((*x).max(*lo).min(*hi))),
            _ => Err(EvalError {
                message: "`clamp` expects `(Int, Int, Int)`".into(),
                span,
                related: None,
            }),
        },
        "len" if vals.len() == 1 => match &vals[0] {
            Val::List(xs) => Ok(Val::Int(xs.len() as i64)),
            Val::Set(xs) => Ok(Val::Int(xs.len() as i64)),
            Val::Map(entries) => Ok(Val::Int(entries.len() as i64)),
            Val::Str(s) => Ok(Val::Int(s.chars().count() as i64)),
            _ => Err(EvalError {
                message: "`len` expects `List`, `Set`, `Map` or `Str`".into(),
                span,
                related: None,
            }),
        },
        "is_empty" if vals.len() == 1 => match &vals[0] {
            Val::List(xs) => Ok(Val::Bool(xs.is_empty())),
            Val::Set(xs) => Ok(Val::Bool(xs.is_empty())),
            Val::Map(entries) => Ok(Val::Bool(entries.is_empty())),
            Val::Str(s) => Ok(Val::Bool(s.is_empty())),
            _ => Err(EvalError {
                message: "`is_empty` expects `List`, `Set`, `Map` or `Str`".into(),
                span,
                related: None,
            }),
        },
        "sum" if vals.len() == 1 => match &vals[0] {
            Val::List(xs) => {
                let mut total = 0i64;
                for x in xs {
                    let Val::Int(n) = x else {
                        return Err(EvalError {
                            message: "`sum` expects integer elements".into(),
                            span,
                            related: None,
                        });
                    };
                    total = total.checked_add(*n).ok_or_else(|| EvalError {
                        message: "integer overflow in sum".into(),
                        span,
                        related: None,
                    })?;
                }
                Ok(Val::Int(total))
            }
            Val::Set(xs) => {
                let mut total = 0i64;
                for x in xs {
                    let Val::Int(n) = x else {
                        return Err(EvalError {
                            message: "`sum` expects integer elements".into(),
                            span,
                            related: None,
                        });
                    };
                    total = total.checked_add(*n).ok_or_else(|| EvalError {
                        message: "integer overflow in sum".into(),
                        span,
                        related: None,
                    })?;
                }
                Ok(Val::Int(total))
            }
            _ => Err(EvalError {
                message: "`sum` expects `List<Int>` or `Set<Int>`".into(),
                span,
                related: None,
            }),
        },
        "contains" if vals.len() == 2 => match (&vals[0], &vals[1]) {
            (Val::Str(hay), Val::Str(sub)) => Ok(Val::Bool(hay.contains(sub.as_str()))),
            (Val::List(xs), item) => Ok(Val::Bool(xs.iter().any(|x| vals_eq(x, item)))),
            (Val::Set(xs), item) => Ok(Val::Bool(xs.iter().any(|x| vals_eq(x, item)))),
            (Val::Map(entries), key) => Ok(Val::Bool(entries.contains_key(key))),
            _ => Err(EvalError {
                message: "`contains` expects `(Str, Str)` or `(List|Set, T)`".into(),
                span,
                related: None,
            }),
        },
        "insert" if vals.len() == 2 => match vals.remove(0) {
            Val::Set(mut xs) => {
                xs.insert(vals.remove(0));
                Ok(Val::Set(xs))
            }
            _ => Err(EvalError {
                message: "`insert` expects `(Set<T>, T)`".into(),
                span,
                related: None,
            }),
        },
        "remove" if vals.len() == 2 => match vals.remove(0) {
            Val::Set(mut xs) => {
                xs.remove(&vals[0]);
                Ok(Val::Set(xs))
            }
            Val::List(mut xs) => {
                if let Some(i) = xs.iter().position(|x| vals_eq(x, &vals[0])) {
                    xs.remove(i);
                }
                Ok(Val::List(xs))
            }
            Val::Map(mut entries) => {
                entries.remove(&vals[0]);
                Ok(Val::Map(entries))
            }
            _ => Err(EvalError {
                message: "`remove` expects `(Set<T>, T)`, `(List<T>, T)` or `(Map<K, V>, K)`"
                    .into(),
                span,
                related: None,
            }),
        },
        "append" if vals.len() == 2 => match vals.remove(0) {
            Val::List(mut xs) => {
                xs.push(vals.remove(0));
                Ok(Val::List(xs))
            }
            _ => Err(EvalError {
                message: "`append` expects `(List<T>, T)`".into(),
                span,
                related: None,
            }),
        },
        "set_at" if vals.len() == 3 => match (vals.remove(0), vals.remove(0)) {
            (Val::List(mut xs), Val::Int(i)) => {
                if i < 0 || (i as usize) >= xs.len() {
                    return Err(EvalError {
                        message: format!("`set_at` index {i} out of bounds (length {})", xs.len()),
                        span,
                        related: None,
                    });
                }
                xs[i as usize] = vals.remove(0);
                Ok(Val::List(xs))
            }
            _ => Err(EvalError {
                message: "`set_at` expects `(List<T>, Int, T)`".into(),
                span,
                related: None,
            }),
        },
        "map" if vals.is_empty() => Ok(Val::Map(BTreeMap::new())),
        "put" if vals.len() == 3 => match vals.remove(0) {
            Val::Map(mut entries) => {
                let k = vals.remove(0);
                let v = vals.remove(0);
                entries.insert(k, v);
                Ok(Val::Map(entries))
            }
            _ => Err(EvalError {
                message: "`put` expects `(Map<K, V>, K, V)`".into(),
                span,
                related: None,
            }),
        },
        "get" if vals.len() == 2 => match &vals[0] {
            Val::Map(entries) => Ok(Val::Option(entries.get(&vals[1]).cloned().map(Box::new))),
            _ => Err(EvalError {
                message: "`get` expects `(Map<K, V>, K)`".into(),
                span,
                related: None,
            }),
        },
        "get_or" if vals.len() == 3 => match &vals[0] {
            Val::Map(entries) => Ok(entries
                .get(&vals[1])
                .cloned()
                .unwrap_or_else(|| vals[2].clone())),
            _ => Err(EvalError {
                message: "`get_or` expects `(Map<K, V>, K, V)`".into(),
                span,
                related: None,
            }),
        },
        "keys" if vals.len() == 1 => match &vals[0] {
            Val::Map(entries) => Ok(Val::Set(entries.keys().cloned().collect())),
            _ => Err(EvalError {
                message: "`keys` expects `Map<K, V>`".into(),
                span,
                related: None,
            }),
        },
        "values" if vals.len() == 1 => match &vals[0] {
            Val::Map(entries) => Ok(Val::List(entries.values().cloned().collect())),
            _ => Err(EvalError {
                message: "`values` expects `Map<K, V>`".into(),
                span,
                related: None,
            }),
        },
        "starts_with" if vals.len() == 2 => match (&vals[0], &vals[1]) {
            (Val::Str(s), Val::Str(p)) => Ok(Val::Bool(s.starts_with(p.as_str()))),
            _ => Err(EvalError {
                message: "`starts_with` expects `(Str, Str)`".into(),
                span,
                related: None,
            }),
        },
        "ends_with" if vals.len() == 2 => match (&vals[0], &vals[1]) {
            (Val::Str(s), Val::Str(p)) => Ok(Val::Bool(s.ends_with(p.as_str()))),
            _ => Err(EvalError {
                message: "`ends_with` expects `(Str, Str)`".into(),
                span,
                related: None,
            }),
        },
        "is_some" if vals.len() == 1 => match &vals[0] {
            Val::Option(o) => Ok(Val::Bool(o.is_some())),
            _ => Err(EvalError {
                message: "`is_some` expects `Option<T>`".into(),
                span,
                related: None,
            }),
        },
        "is_none" if vals.len() == 1 => match &vals[0] {
            Val::Option(o) => Ok(Val::Bool(o.is_none())),
            _ => Err(EvalError {
                message: "`is_none` expects `Option<T>`".into(),
                span,
                related: None,
            }),
        },
        "unwrap_or" if vals.len() == 2 => match vals.remove(0) {
            Val::Option(Some(v)) => Ok(*v),
            Val::Option(None) => Ok(vals.remove(0)),
            _ => Err(EvalError {
                message: "`unwrap_or` expects `(Option<T>, T)`".into(),
                span,
                related: None,
            }),
        },
        name => {
            let Some(sig) = ctx.model.fns.get(name) else {
                if let Some((_, dec)) = ctx
                    .model
                    .decisions
                    .iter()
                    .find(|(_, d)| d.name.name == *name)
                {
                    return eval_decision_call(dec, vals, span, ctx);
                }
                return Err(EvalError {
                    message: format!("unknown function `{name}`"),
                    span: func.span,
                    related: None,
                });
            };
            if vals.len() != sig.params.len() {
                return Err(EvalError {
                    message: format!(
                        "`{name}` expects {} argument(s), got {}",
                        sig.params.len(),
                        vals.len()
                    ),
                    span,
                    related: None,
                });
            }
            // A span of an included function indexes another file.
            let def = (!ctx.model.included_fns.contains(name)).then_some(sig.span);
            let mut fn_vars = BTreeMap::new();
            for ((pname, ty), val) in sig.params.iter().zip(vals) {
                require_arg(&val, ty, ctx, (name, pname), span, def)?;
                fn_vars.insert(pname.clone(), val);
            }
            let fn_ctx = EvalCtx {
                model: ctx.model,
                vars: fn_vars,
                remaining: ctx.remaining.clone(),
                depth: ctx.depth + 1,
            };
            let value = eval_expr(&sig.body, &fn_ctx)?;
            require_ret(&value, &sig.ret_ty, ctx, name, span, def)?;
            Ok(value)
        }
    }
}

/// A caller passed an argument outside the parameter's type: the caller is
/// at fault, so the error points at the call and names the declaration.
fn require_arg(
    value: &Val,
    ty: &Ty,
    ctx: &EvalCtx,
    (func, param): (&str, &str),
    call: Span,
    def: Option<Span>,
) -> Result<(), EvalError> {
    if satisfies_in(value, ty, ctx)? {
        return Ok(());
    }
    Err(EvalError {
        message: format!(
            "argument `{param}` of `{func}` is {}, which violates {}",
            value.display(),
            ty.display()
        ),
        span: call,
        related: def.map(|d| (d, format!("`{func}` requires `{param}: {}`", ty.display()))),
    })
}

/// A function returned a value outside its return type: the function is at
/// fault, so the error points at its definition and names the call.
fn require_ret(
    value: &Val,
    ty: &Ty,
    ctx: &EvalCtx,
    func: &str,
    call: Span,
    def: Option<Span>,
) -> Result<(), EvalError> {
    if satisfies_in(value, ty, ctx)? {
        return Ok(());
    }
    let message = format!(
        "`{func}` returned {}, which violates its return type {}",
        value.display(),
        ty.display()
    );
    Err(match def {
        Some(d) => EvalError {
            message,
            span: d,
            related: Some((call, "called here".into())),
        },
        None => EvalError {
            message: format!("{message} (`{func}` is defined in an included file)"),
            span: call,
            related: None,
        },
    })
}

/// Apply the first matching row and enforce its signature on concrete inputs.
fn eval_decision_call(
    dec: &crate::syntax::ast::DecisionDecl,
    vals: Vec<Val>,
    span: Span,
    ctx: &EvalCtx,
) -> Result<Val, EvalError> {
    let name = &dec.name.name;
    if vals.len() != dec.params.len() {
        return Err(EvalError {
            message: format!(
                "`{name}` expects {} argument(s), got {}",
                dec.params.len(),
                vals.len()
            ),
            span,
            related: None,
        });
    }
    let Some(row) = dec
        .rows
        .iter()
        .find(|r| r.pats.iter().zip(&vals).all(|(p, v)| matches_pat(v, p)))
    else {
        let shown = vals.iter().map(Val::display).collect::<Vec<_>>().join(", ");
        return Err(EvalError {
            message: format!("decision `{name}` has no row for ({shown})"),
            span,
            related: None,
        });
    };
    let mut vars = BTreeMap::new();
    for (p, v) in dec.params.iter().zip(vals) {
        let ty = ctx
            .model
            .resolve_type_expr_pure(&p.ty)
            .ok_or_else(|| EvalError {
                message: "unknown parameter type".into(),
                span,
                related: None,
            })?;
        require_arg(
            &v,
            &ty,
            ctx,
            (name, &p.name.name),
            span,
            Some(dec.name.span),
        )?;
        vars.insert(p.name.name.clone(), v);
    }
    let row_ctx = EvalCtx {
        model: ctx.model,
        vars,
        remaining: ctx.remaining.clone(),
        depth: ctx.depth + 1,
    };
    let value = eval_expr(&row.output, &row_ctx)?;
    let ty = ctx
        .model
        .resolve_type_expr_pure(&dec.ret_ty)
        .ok_or_else(|| EvalError {
            message: "unknown return type".into(),
            span,
            related: None,
        })?;
    require_ret(&value, &ty, ctx, name, span, Some(row.span))?;
    Ok(value)
}

fn eval_quantifier(
    kind: QuantKind,
    bindings: &[QuantBind],
    body: &Expr,
    span: Span,
    ctx: &EvalCtx,
) -> Result<Val, EvalError> {
    if bindings.is_empty() {
        return eval_expr(body, ctx);
    }
    let first = &bindings[0];
    let (domain_vals, complete) = quant_domain(first, ctx, &BTreeSet::new())?;
    // A partial search cannot safely supply a Boolean inside another expression.
    if !complete {
        return Err(EvalError {
            message: format!("cannot fully enumerate the domain of '{}'. Use a finite collection or a smaller range",first.name.name),
            span:first.span, related: None });
    }
    let mut next_ctx = EvalCtx {
        model: ctx.model,
        vars: ctx.vars.clone(),
        remaining: ctx.remaining.clone(),
        depth: ctx.depth,
    };
    for v in domain_vals {
        if ctx.remaining.get() == 0 {
            return Err(EvalError {
                message: "quantifier evaluation limit exceeded (100000 bindings)".into(),
                span,
                related: None,
            });
        }
        ctx.remaining.set(ctx.remaining.get() - 1);
        next_ctx.vars.insert(first.name.name.clone(), v);
        let Val::Bool(res) = eval_quantifier(kind, &bindings[1..], body, span, &next_ctx)? else {
            return Err(EvalError {
                message: "quantifier body must evaluate to `Bool`".into(),
                span: body.span(),
                related: None,
            });
        };
        match (kind, res) {
            (QuantKind::Forall, false) => return Ok(Val::Bool(false)),
            (QuantKind::Exists, true) => return Ok(Val::Bool(true)),
            _ => {}
        }
    }
    Ok(Val::Bool(match kind {
        QuantKind::Forall => true,
        QuantKind::Exists => false,
    }))
}

pub fn matches_pat(val: &Val, pat: &DecisionPat) -> bool {
    match pat {
        DecisionPat::Wildcard(_) => true,
        DecisionPat::Bool(b, _) => matches!(val, Val::Bool(v) if v == b),
        DecisionPat::Int(n, _) => matches!(val, Val::Int(v) if v == n),
        DecisionPat::Str(s) => matches!(val, Val::Str(v) if v == &s.value),
        DecisionPat::Ident(id) => match val {
            Val::Option(None) => id.name == "None",
            Val::Enum { variant, .. } => variant == &id.name,
            _ => false,
        },
        DecisionPat::Some(inner, _) => match val {
            Val::Option(Some(v)) => matches_pat(v, inner),
            _ => false,
        },
        DecisionPat::Range {
            lo, hi, inclusive, ..
        } => match val {
            Val::Int(n) => {
                let upper = if *inclusive {
                    *hi
                } else {
                    hi.saturating_sub(1)
                };
                *n >= *lo && *n <= upper
            }
            _ => false,
        },
        DecisionPat::Compare { op, val: bound, .. } => match val {
            Val::Int(n) => match op {
                CmpPatOp::Lt => *n < *bound,
                CmpPatOp::Le => *n <= *bound,
                CmpPatOp::Gt => *n > *bound,
                CmpPatOp::Ge => *n >= *bound,
                CmpPatOp::Ne => *n != *bound,
            },
            _ => false,
        },
        DecisionPat::Or(alts, _) => alts.iter().any(|a| matches_pat(val, a)),
    }
}

/// Checks whether `val` satisfies `ty`, including any nested `where` refinement predicates.
pub fn satisfies_type(val: &Val, ty: &Ty, model: &SemanticModel) -> Result<bool, EvalError> {
    satisfies_in(val, ty, &EvalCtx::new(model))
}

fn satisfies_in(val: &Val, ty: &Ty, ctx: &EvalCtx) -> Result<bool, EvalError> {
    let model = ctx.model;
    match ty {
        Ty::Unknown => Ok(true),
        Ty::Int => Ok(matches!(val, Val::Int(_))),
        Ty::Bool => Ok(matches!(val, Val::Bool(_))),
        Ty::Str => Ok(matches!(val, Val::Str(_))),
        Ty::Range => Ok(matches!(val, Val::Range { .. })),
        Ty::Enum(ename) => match val {
            Val::Enum { variant, .. } => Ok(model
                .enums
                .get(ename)
                .is_some_and(|e| e.variants.contains(variant))),
            _ => Ok(false),
        },
        Ty::Record(rname) => {
            let Val::Record(fields) = val else {
                return Ok(false);
            };
            let Some(rdef) = model.records.get(rname) else {
                return Ok(false);
            };
            for (fname, fty) in &rdef.fields {
                let Some(fv) = fields.get(fname) else {
                    return Ok(false);
                };
                if !satisfies_in(fv, fty, ctx)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        Ty::AnonRecord(rfields) => {
            let Val::Record(fields) = val else {
                return Ok(false);
            };
            for (fname, fty) in rfields {
                let Some(fv) = fields.get(fname) else {
                    return Ok(false);
                };
                if !satisfies_in(fv, fty, ctx)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        Ty::List(inner) => match val {
            Val::List(xs) => {
                for x in xs {
                    if !satisfies_in(x, inner, ctx)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            _ => Ok(false),
        },
        Ty::Set(inner) => match val {
            Val::Set(xs) => {
                for x in xs {
                    if !satisfies_in(x, inner, ctx)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            _ => Ok(false),
        },
        Ty::Map(kty, vty) => match val {
            Val::Map(entries) => {
                for (k, v) in entries {
                    if !satisfies_in(k, kty, ctx)? || !satisfies_in(v, vty, ctx)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            _ => Ok(false),
        },
        Ty::Option(inner) => match val {
            Val::Option(None) => Ok(true),
            Val::Option(Some(v)) => satisfies_in(v, inner, ctx),
            _ => Ok(false),
        },
        Ty::Refined {
            base, binder, pred, ..
        } => {
            if !satisfies_in(val, base, ctx)? {
                return Ok(false);
            }
            let mut vars = BTreeMap::new();
            vars.insert(binder.clone(), val.clone());
            if binder != "self" {
                vars.insert("self".into(), val.clone());
            }
            let ctx = EvalCtx {
                model,
                vars,
                depth: ctx.depth + 1,
                remaining: ctx.remaining.clone(),
            };
            match eval_expr(pred, &ctx)? {
                Val::Bool(b) => Ok(b),
                _ => Ok(false),
            }
        }
    }
}
