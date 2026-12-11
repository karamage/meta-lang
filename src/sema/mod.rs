//! Semantic analysis: type system, pure total evaluator, and bidirectional
//! type checker for `meta-lang` specifications.

pub mod check;
pub mod domain;
pub mod eval;
mod infer;
pub mod types;

pub use check::{analyze, SemanticModel};
pub use eval::{eval_expr, matches_pat, satisfies_type, EvalCtx, EvalError, Val};
pub use types::{EnumDef, FnSig, RecordDef, Ty};
