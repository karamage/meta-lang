//! # meta-lang
//!
//! A specification language whose programs compile into deterministic Quality
//! Gates. See the repository README for the language tour.

pub mod compile;
pub mod diag;
pub mod driver;
pub mod emit;
pub mod engine;
pub mod fmt;
pub mod hook;
pub mod init;
pub mod ir;
pub mod lock;
pub mod report;
pub mod style;
pub mod syntax;
