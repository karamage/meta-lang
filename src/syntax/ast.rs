//! Abstract syntax tree for `.meta` files.
//!
//! The AST is lossless enough for `meta fmt` to reprint a file: every literal
//! keeps its span so the formatter can copy the original spelling.

use crate::diag::Span;
use crate::syntax::lexer::Comment;

#[derive(Clone, Debug, PartialEq)]
pub struct Ident {
    pub name: String,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StrLit {
    pub value: String,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RegexLit {
    pub pattern: String,
    pub flags: String,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Str(StrLit),
    Regex(RegexLit),
    List(Vec<Value>, Span),
    Ref(Ident),
}

impl Value {
    pub fn span(&self) -> Span {
        match self {
            Value::Str(s) => s.span,
            Value::Regex(r) => r.span,
            Value::List(_, s) => *s,
            Value::Ref(i) => i.span,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct File {
    pub items: Vec<Item>,
    pub comments: Vec<Comment>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Let(Let),
    Spec(Spec),
}

impl Item {
    pub fn span(&self) -> Span {
        match self {
            Item::Let(l) => l.span,
            Item::Spec(s) => s.span,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Let {
    pub name: Ident,
    pub value: Value,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    pub name: String,
    pub name_span: Span,
    pub items: Vec<SpecItem>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SpecItem {
    Tier(Ident, Span),
    Base(StrLit, Span),
    Protect(Vec<Value>, Span),
    Let(Let),
    Req(Req),
    Check(Check),
}

impl SpecItem {
    pub fn span(&self) -> Span {
        match self {
            SpecItem::Tier(_, s) | SpecItem::Base(_, s) | SpecItem::Protect(_, s) => *s,
            SpecItem::Let(l) => l.span,
            SpecItem::Req(r) => r.span,
            SpecItem::Check(c) => c.span,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Req {
    pub id: Option<Ident>,
    pub title: Option<StrLit>,
    pub items: Vec<ReqItem>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ReqItem {
    Doc(StrLit, Span),
    Trace(Vec<Value>, Span),
    Check(Check),
}

impl ReqItem {
    pub fn span(&self) -> Span {
        match self {
            ReqItem::Doc(_, s) | ReqItem::Trace(_, s) => *s,
            ReqItem::Check(c) => c.span,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    pub kind: CheckKind,
    pub mods: Vec<Modifier>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Modifier {
    Hint(StrLit, Span),
    Advisory(Span),
}

impl Modifier {
    pub fn span(&self) -> Span {
        match self {
            Modifier::Hint(_, s) | Modifier::Advisory(s) => *s,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Selection {
    pub include: Vec<Value>,
    pub except: Vec<Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CheckKind {
    FileExists {
        path: Value,
    },
    FileAbsent {
        path: Value,
    },
    Files {
        sel: Selection,
        assert: FilesAssert,
    },
    AddedLines {
        sel: Selection,
        pattern: Value,
    },
    Each {
        template: StrLit,
        requires: Vec<StrLit>,
    },
    Run(RunSpec),
    Cases {
        cmd: StrLit,
        opts: Vec<RunOpt>,
        table: Table,
        expects: Vec<ExpectClause>,
    },
    Forall(Forall),
}

#[derive(Clone, Debug, PartialEq)]
pub enum FilesAssert {
    Contain(Value),
    NotContain(Value),
    MaxLines(i64, Span),
    NotImport(Vec<Value>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct RunSpec {
    pub cmd: StrLit,
    pub opts: Vec<RunOpt>,
    pub expects: Vec<ExpectClause>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RunOpt {
    Cwd(StrLit, Span),
    Timeout(u64, Span),
    Env(Ident, StrLit, Span),
    Stdin(StrLit, Span),
}

impl RunOpt {
    pub fn span(&self) -> Span {
        match self {
            RunOpt::Cwd(_, s)
            | RunOpt::Timeout(_, s)
            | RunOpt::Env(_, _, s)
            | RunOpt::Stdin(_, s) => *s,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExpectClause {
    pub items: Vec<Expect>,
    pub block: bool,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expect {
    Exit {
        code: ExitCode,
        span: Span,
    },
    Stream {
        stream: Stream,
        negate: bool,
        op: StreamOp,
        span: Span,
    },
}

impl Expect {
    pub fn span(&self) -> Span {
        match self {
            Expect::Exit { span, .. } | Expect::Stream { span, .. } => *span,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExitCode {
    Code(i64),
    Nonzero,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}

impl Stream {
    pub fn name(self) -> &'static str {
        match self {
            Stream::Stdout => "stdout",
            Stream::Stderr => "stderr",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum StreamOp {
    Contains(StrLit),
    Matches(Value),
    Equals(StrLit),
    Empty,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub header: Vec<Ident>,
    pub rows: Vec<Row>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub cells: Vec<Cell>,
    pub span: Span,
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Cell {
    Str(StrLit),
    Int(i64, Span),
    Regex(RegexLit),
    Ident(Ident),
}

impl Cell {
    pub fn span(&self) -> Span {
        match self {
            Cell::Str(s) => s.span,
            Cell::Int(_, s) => *s,
            Cell::Regex(r) => r.span,
            Cell::Ident(i) => i.span,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Forall {
    pub bindings: Vec<Binding>,
    pub runs: Option<(i64, Span)>,
    pub seed: Option<(i64, Span)>,
    pub run: Option<RunSpec>,
    pub body_span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Binding {
    pub name: Ident,
    pub generator: Generator,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Generator {
    pub name: Ident,
    pub args: Vec<GenArg>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum GenArg {
    Int(i64, Span),
    Str(StrLit),
}

impl GenArg {
    pub fn span(&self) -> Span {
        match self {
            GenArg::Int(_, s) => *s,
            GenArg::Str(s) => s.span,
        }
    }
}
