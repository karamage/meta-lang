//! Semantic type representation for `meta-lang` formal specifications.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::diag::Span;
use crate::syntax::ast::Expr;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum Ty {
    Int,
    Bool,
    Str,
    Enum(String),
    Record(String),
    AnonRecord(BTreeMap<String, Ty>),
    List(Box<Ty>),
    Set(Box<Ty>),
    Map(Box<Ty>, Box<Ty>),
    Option(Box<Ty>),
    Range,
    Refined {
        alias: Option<String>,
        base: Box<Ty>,
        binder: String,
        #[serde(skip)]
        pred: Box<Expr>,
    },
    /// Error-recovery poison type; compatible with everything to avoid cascading diagnostics.
    Unknown,
}

impl Ty {
    /// Strip outer `Refined` wrappers to obtain the structural carrier type.
    pub fn base(&self) -> &Ty {
        match self {
            Ty::Refined { base, .. } => base.base(),
            other => other,
        }
    }

    pub fn display(&self) -> String {
        match self {
            Ty::Int => "Int".into(),
            Ty::Bool => "Bool".into(),
            Ty::Str => "Str".into(),
            Ty::Enum(n) | Ty::Record(n) => n.clone(),
            Ty::AnonRecord(fields) => {
                let inner = fields
                    .iter()
                    .map(|(k, v)| format!("{k}: {}", v.display()))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("{{ {inner} }}")
            }
            Ty::List(t) => format!("List<{}>", t.display()),
            Ty::Set(t) => format!("Set<{}>", t.display()),
            Ty::Map(k, v) => format!("Map<{}, {}>", k.display(), v.display()),
            Ty::Option(t) => format!("Option<{}>", t.display()),
            Ty::Range => "Range".into(),
            Ty::Refined {
                alias: Some(name), ..
            } => name.clone(),
            Ty::Refined { base, .. } => format!("{} (refined)", base.display()),
            Ty::Unknown => "<error>".into(),
        }
    }

    /// Structural compatibility (ignoring refinement predicates, which are checked by the solver/evaluator).
    pub fn compatible(&self, other: &Ty) -> bool {
        let a = self.base();
        let b = other.base();
        if matches!(a, Ty::Unknown) || matches!(b, Ty::Unknown) {
            return true;
        }
        match (a, b) {
            (Ty::Int, Ty::Int)
            | (Ty::Bool, Ty::Bool)
            | (Ty::Str, Ty::Str)
            | (Ty::Range, Ty::Range) => true,
            (Ty::Enum(x), Ty::Enum(y)) => x == y,
            (Ty::Record(x), Ty::Record(y)) => x == y,
            (Ty::AnonRecord(fa), Ty::AnonRecord(fb)) => {
                fa.len() == fb.len()
                    && fa
                        .iter()
                        .all(|(k, va)| fb.get(k).is_some_and(|vb| va.compatible(vb)))
            }
            (Ty::List(x), Ty::List(y))
            | (Ty::Set(x), Ty::Set(y))
            | (Ty::Option(x), Ty::Option(y)) => x.compatible(y),
            (Ty::Map(kx, vx), Ty::Map(ky, vy)) => kx.compatible(ky) && vx.compatible(vy),
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct EnumDef {
    pub name: String,
    pub variants: Vec<String>,
    pub symmetric: bool,
    #[serde(skip)]
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RecordDef {
    pub name: String,
    pub fields: BTreeMap<String, Ty>,
    pub field_order: Vec<String>,
    #[serde(skip)]
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FnSig {
    pub name: String,
    pub params: Vec<(String, Ty)>,
    pub ret_ty: Ty,
    pub body: Expr,
    pub span: Span,
}
