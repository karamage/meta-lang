//! Abstract syntax tree for `.meta` formal specification & Quality Gate files.
//!
//! Every node carries source [`Span`]s so compiler diagnostics, model-checking
//! counterexamples, LSP hover/symbols, and `meta fmt` map accurately back to
//! the user's source text.

use crate::diag::Span;
use crate::syntax::lexer::Comment;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ident {
    pub name: String,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StrLit {
    pub value: String,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegexLit {
    pub pattern: String,
    pub flags: String,
    pub span: Span,
}

/// Static configuration value used in globs, patterns, and `let` bindings.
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
    Include(StrLit, Span),
    Let(Let),
    Type(TypeDecl),
    Fn(FnDecl),
    Law(LawDecl),
    Spec(Spec),
}

impl Item {
    pub fn span(&self) -> Span {
        match self {
            Item::Include(_, s) => *s,
            Item::Let(l) => l.span,
            Item::Type(t) => t.span,
            Item::Fn(f) => f.span,
            Item::Law(l) => l.span,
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

// ============================================================================
// Formal Type System (`type`)
// ============================================================================

#[derive(Clone, Debug, PartialEq)]
pub struct TypeDecl {
    pub name: Ident,
    pub def: TypeDef,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TypeDef {
    /// `type Status = Pending | Funded | Released`
    Enum(Vec<Ident>),
    /// `type Order { status: Status, amount: Cents }`
    Record(Vec<FieldDecl>),
    /// `type Cents = Int where self >= 0 and self <= 100000`
    Alias(TypeExpr),
}

#[derive(Clone, Debug, PartialEq)]
pub struct FieldDecl {
    pub name: Ident,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TypeExpr {
    /// `Int`, `Bool`, `Str`, or a user-defined type name.
    Named(Ident),
    /// `List<Int>`, `Set<Status>`, `Option<Cents>`, `Map<Str, Int>`.
    Generic {
        name: Ident,
        args: Vec<TypeExpr>,
        span: Span,
    },
    /// `Int where self >= 0 and self <= 100` (or `Int where x: x > 0`).
    Refined {
        base: Box<TypeExpr>,
        binder: Ident,
        pred: Box<Expr>,
        span: Span,
    },
}

impl TypeExpr {
    pub fn span(&self) -> Span {
        match self {
            TypeExpr::Named(i) => i.span,
            TypeExpr::Generic { span, .. } | TypeExpr::Refined { span, .. } => *span,
        }
    }
}

// ============================================================================
// First-Order Logic & Pure Specification Expressions
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    In,
    NotIn,
    And,
    Or,
    Implies,
    Iff,
}

impl BinOp {
    pub fn symbol(self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Rem => "%",
            BinOp::Eq => "==",
            BinOp::Ne => "!=",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
            BinOp::In => "in",
            BinOp::NotIn => "not in",
            BinOp::And => "and",
            BinOp::Or => "or",
            BinOp::Implies => "implies",
            BinOp::Iff => "iff",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuantKind {
    Forall,
    Exists,
}

#[derive(Clone, Debug, PartialEq)]
pub struct QuantBind {
    pub name: Ident,
    pub domain: QuantDomain,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum QuantDomain {
    /// `forall s in Status: ...` (a type name) or `forall x in xs: ...` (a collection/range expr).
    Expr(Expr),
    Type(TypeExpr),
}

#[derive(Clone, Debug, PartialEq)]
pub struct MatchArm {
    pub pat: DecisionPat,
    pub body: Expr,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Int(i64, Span),
    Bool(bool, Span),
    Str(StrLit),
    Var(Ident),
    List(Vec<Expr>, Span),
    Set(Vec<Expr>, Span),
    Record {
        ty: Option<Ident>,
        fields: Vec<(Ident, Expr)>,
        span: Span,
    },
    With {
        base: Box<Expr>,
        updates: Vec<(Ident, Expr)>,
        span: Span,
    },
    Field {
        base: Box<Expr>,
        field: Ident,
        span: Span,
    },
    Index {
        base: Box<Expr>,
        index: Box<Expr>,
        span: Span,
    },
    Range {
        lo: Box<Expr>,
        hi: Box<Expr>,
        inclusive: bool,
        span: Span,
    },
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
        span: Span,
    },
    Binary {
        op: BinOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
        span: Span,
    },
    If {
        cond: Box<Expr>,
        then_branch: Box<Expr>,
        else_branch: Box<Expr>,
        span: Span,
    },
    LetIn {
        name: Ident,
        value: Box<Expr>,
        body: Box<Expr>,
        span: Span,
    },
    Call {
        func: Ident,
        args: Vec<Expr>,
        span: Span,
    },
    Quantifier {
        kind: QuantKind,
        bindings: Vec<QuantBind>,
        body: Box<Expr>,
        span: Span,
    },
    Match {
        scrutinee: Box<Expr>,
        arms: Vec<MatchArm>,
        span: Span,
    },
}

impl Expr {
    pub fn span(&self) -> Span {
        match self {
            Expr::Int(_, s)
            | Expr::Bool(_, s)
            | Expr::List(_, s)
            | Expr::Set(_, s)
            | Expr::Record { span: s, .. }
            | Expr::With { span: s, .. }
            | Expr::Field { span: s, .. }
            | Expr::Index { span: s, .. }
            | Expr::Range { span: s, .. }
            | Expr::Unary { span: s, .. }
            | Expr::Binary { span: s, .. }
            | Expr::If { span: s, .. }
            | Expr::LetIn { span: s, .. }
            | Expr::Call { span: s, .. }
            | Expr::Quantifier { span: s, .. }
            | Expr::Match { span: s, .. } => *s,
            Expr::Str(s) => s.span,
            Expr::Var(i) => i.span,
        }
    }
}

// ============================================================================
// Pure Functions (`fn`), Algebraic Laws (`law`), Decisions & State Machines
// ============================================================================

#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub name: Ident,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FnDecl {
    pub name: Ident,
    pub params: Vec<Param>,
    pub ret_ty: TypeExpr,
    pub body: Expr,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LawDecl {
    pub name: Ident,
    pub title: Option<StrLit>,
    pub doc: Option<StrLit>,
    pub body: Expr,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecisionPolicy {
    /// Every input must match exactly one row (or overlapping rows must agree).
    Disjoint,
    /// Top-to-bottom priority; shadowed dead rows are still flagged.
    FirstMatch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CmpPatOp {
    Lt,
    Le,
    Gt,
    Ge,
    Ne,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DecisionPat {
    Wildcard(Span),
    Bool(bool, Span),
    Int(i64, Span),
    Str(StrLit),
    Ident(Ident),
    Some(Box<DecisionPat>, Span),
    Range {
        lo: i64,
        hi: i64,
        inclusive: bool,
        span: Span,
    },
    Compare {
        op: CmpPatOp,
        val: i64,
        span: Span,
    },
    Or(Vec<DecisionPat>, Span),
}

impl DecisionPat {
    pub fn span(&self) -> Span {
        match self {
            DecisionPat::Wildcard(s)
            | DecisionPat::Bool(_, s)
            | DecisionPat::Int(_, s)
            | DecisionPat::Some(_, s)
            | DecisionPat::Range { span: s, .. }
            | DecisionPat::Compare { span: s, .. }
            | DecisionPat::Or(_, s) => *s,
            DecisionPat::Str(s) => s.span,
            DecisionPat::Ident(i) => i.span,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DecisionRow {
    pub pats: Vec<DecisionPat>,
    pub output: Expr,
    pub span: Span,
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DecisionDecl {
    pub name: Ident,
    pub params: Vec<Param>,
    pub ret_ty: TypeExpr,
    pub doc: Option<StrLit>,
    pub policy: DecisionPolicy,
    pub policy_span: Option<Span>,
    pub header: Vec<Ident>,
    pub out_header: Option<Ident>,
    pub rows: Vec<DecisionRow>,
    pub bind: Option<BindDecl>,
    pub mods: Vec<Modifier>,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindProtocol {
    Cli,
    Json,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BindDecl {
    pub protocol: BindProtocol,
    pub cmd: StrLit,
    pub opts: Vec<RunOpt>,
    pub traces: Option<(usize, Span)>,
    pub steps: Option<(usize, Span)>,
    pub seed: Option<(u64, Span)>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InvariantDecl {
    pub name: Ident,
    pub title: Option<StrLit>,
    pub expr: Expr,
    pub span: Span,
}

/// How the scheduler must treat an action in infinite behaviours.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Fairness {
    /// May be ignored forever (a behaviour may stutter instead).
    #[default]
    None,
    /// `fair action`: weak fairness. If it stays enabled, it eventually happens.
    Weak,
    /// `strong fair action`: if it is enabled infinitely often, it eventually happens.
    Strong,
    /// `fault action`: may happen, but only finitely often (a crash, a dropped message).
    Fault,
}

impl Fairness {
    pub fn keyword(self) -> &'static str {
        match self {
            Fairness::None => "",
            Fairness::Weak => "fair ",
            Fairness::Strong => "strong fair ",
            Fairness::Fault => "fault ",
        }
    }
}

/// `var tmp: Int = 0`: a thread-local variable of a multi-step action.
#[derive(Clone, Debug, PartialEq)]
pub struct LocalDecl {
    pub name: Ident,
    pub ty: TypeExpr,
    pub init: Expr,
    pub span: Span,
}

/// One atomic `step [label] { await p  field = e ... }` of an action.
#[derive(Clone, Debug, PartialEq)]
pub struct StepBlock {
    pub label: Option<Ident>,
    pub await_: Option<Expr>,
    pub assigns: Vec<(Ident, Expr)>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ActionDecl {
    pub name: Ident,
    pub fairness: Fairness,
    pub params: Vec<Param>,
    pub locals: Vec<LocalDecl>,
    pub require: Option<Expr>,
    /// Zero steps: relational (`ensure` only). One: atomic. More: the action
    /// runs as a thread and other actions may interleave between its steps.
    pub steps: Vec<StepBlock>,
    pub ensure: Option<Expr>,
    pub span: Span,
}

impl ActionDecl {
    /// The assignments of an atomic, single-step action.
    pub fn step(&self) -> Option<&[(Ident, Expr)]> {
        match self.steps.as_slice() {
            [only] => Some(&only.assigns),
            _ => None,
        }
    }

    /// Runs as a thread: other actions can interleave between its steps.
    pub fn is_multi_step(&self) -> bool {
        self.steps.len() > 1
    }

    /// `name` or `#n` for the step at `idx`.
    pub fn step_label(&self, idx: usize) -> String {
        match self.steps.get(idx).and_then(|s| s.label.as_ref()) {
            Some(l) => l.name.clone(),
            None => format!("#{}", idx + 1),
        }
    }
}

/// A temporal formula over states, checked on infinite behaviours.
#[derive(Clone, Debug, PartialEq)]
pub enum Temporal {
    /// `always p`: p holds in every reachable state.
    Always(Expr),
    /// `eventually p`: every fair behaviour reaches a p-state.
    Eventually(Expr),
    /// `always eventually p`: p holds infinitely often.
    AlwaysEventually(Expr),
    /// `eventually always p`: from some point on, p holds forever.
    EventuallyAlways(Expr),
    /// `p leads_to q`: whenever p holds, q holds then or later.
    LeadsTo(Expr, Expr),
}

impl Temporal {
    pub fn exprs(&self) -> Vec<&Expr> {
        match self {
            Temporal::Always(e)
            | Temporal::Eventually(e)
            | Temporal::AlwaysEventually(e)
            | Temporal::EventuallyAlways(e) => vec![e],
            Temporal::LeadsTo(a, b) => vec![a, b],
        }
    }

    pub fn is_liveness(&self) -> bool {
        !matches!(self, Temporal::Always(_))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PropertyDecl {
    pub name: Ident,
    pub title: Option<StrLit>,
    pub formula: Temporal,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VerifyCfg {
    pub depth: Option<(usize, Span)>,
    pub max_states: Option<(usize, Span)>,
    pub deadlocks: Option<(bool, Span)>,
    pub reachability: Option<(bool, Span)>,
    /// Upper bound on concurrently running multi-step actions (default 2).
    pub threads: Option<(usize, Span)>,
    /// A running multi-step action may crash between any two of its steps.
    pub crashes: Option<(bool, Span)>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MachineDecl {
    pub name: Ident,
    pub doc: Option<StrLit>,
    pub state: Vec<FieldDecl>,
    pub init: Vec<(Ident, Expr)>,
    pub init_span: Span,
    pub terminal: Option<Expr>,
    pub invariants: Vec<InvariantDecl>,
    /// `property Name { <temporal formula> }`
    pub properties: Vec<PropertyDecl>,
    /// `reachable Name { p }`: some reachable state satisfies p.
    pub reachables: Vec<InvariantDecl>,
    /// `transition Name { p }`: p (with `old.f` for the pre-state) holds on every step.
    pub transitions: Vec<InvariantDecl>,
    pub actions: Vec<ActionDecl>,
    pub verify_cfg: Option<Box<VerifyCfg>>,
    pub bind: Option<BindDecl>,
    pub mods: Vec<Modifier>,
    pub span: Span,
}

// ============================================================================
// Spec, Requirements, Architecture Algebra & Codebase/Command Gates
// ============================================================================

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
    Type(TypeDecl),
    Fn(FnDecl),
    Law(LawDecl),
    Decision(DecisionDecl),
    Machine(MachineDecl),
    Req(Req),
    Check(Check),
}

impl SpecItem {
    pub fn span(&self) -> Span {
        match self {
            SpecItem::Tier(_, s) | SpecItem::Base(_, s) | SpecItem::Protect(_, s) => *s,
            SpecItem::Let(l) => l.span,
            SpecItem::Type(t) => t.span,
            SpecItem::Fn(f) => f.span,
            SpecItem::Law(l) => l.span,
            SpecItem::Decision(d) => d.span,
            SpecItem::Machine(m) => m.span,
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
    Law(LawDecl),
    Decision(DecisionDecl),
    Machine(MachineDecl),
    Check(Check),
}

impl ReqItem {
    pub fn span(&self) -> Span {
        match self {
            ReqItem::Doc(_, s) | ReqItem::Trace(_, s) => *s,
            ReqItem::Law(l) => l.span,
            ReqItem::Decision(d) => d.span,
            ReqItem::Machine(m) => m.span,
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
pub enum JsonRuleOp {
    Exists,
    Absent,
    Eq(JsonExpected),
    Ne(JsonExpected),
    Lt(i64),
    Le(i64),
    Gt(i64),
    Ge(i64),
    Contains(StrLit),
    Matches(Value),
    HasKey(StrLit),
    NotHasKey(StrLit),
}

#[derive(Clone, Debug, PartialEq)]
pub enum JsonExpected {
    Null,
    Bool(bool),
    Int(i64),
    Str(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct JsonRule {
    pub selector: StrLit,
    pub op: JsonRuleOp,
    pub span: Span,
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
    Layers {
        layers: Vec<Value>,
    },
    Json {
        path: Value,
        rules: Vec<JsonRule>,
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
    AcyclicImports,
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
