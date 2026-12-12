//! # meta-lang
//!
//! A formal specification language whose models are verified at compile time
//! (refinement types, algebraic laws, exhaustive/conflict-free decision tables,
//! bounded model-checked state machines) and compiled directly into
//! deterministic Quality Gates.

pub mod compile;
pub mod diag;
pub mod doc;
pub mod driver;
pub mod emit;
pub mod engine;
pub mod fmt;
pub mod hook;
pub mod index_ops;
pub mod init;
pub mod intel;
pub mod ir;
pub mod lock;
pub mod lsp;
pub mod mcp;
pub mod ops;
pub mod report;
pub mod sema;
pub mod serve;
pub mod skills;
pub mod style;
pub mod syntax;
pub mod verify;
