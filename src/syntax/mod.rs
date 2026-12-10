//! Lexing and parsing of `.meta` source text.

pub mod ast;
pub mod lexer;
pub mod parser;
pub mod pretty;

pub use parser::{parse, Parsed};
