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
    pub symmetric: bool,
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
    /// `ephemeral` state field: resets to its `init` value on a node crash.
    pub ephemeral: bool,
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
    Map(Vec<(Expr, Expr)>, Span),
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
            | Expr::Map(_, s)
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

    /// Visit this expression and everything below it, parents first.
    pub fn walk<'a>(&'a self, f: &mut dyn FnMut(&'a Expr)) {
        f(self);
        match self {
            Expr::Int(..) | Expr::Bool(..) | Expr::Str(_) | Expr::Var(_) => {}
            Expr::List(xs, _) | Expr::Set(xs, _) | Expr::Call { args: xs, .. } => {
                xs.iter().for_each(|x| x.walk(f));
            }
            Expr::Map(entries, _) => entries.iter().for_each(|(k, v)| {
                k.walk(f);
                v.walk(f);
            }),
            Expr::Record { fields, .. } => fields.iter().for_each(|(_, v)| v.walk(f)),
            Expr::With { base, updates, .. } => {
                base.walk(f);
                updates.iter().for_each(|(_, v)| v.walk(f));
            }
            Expr::Field { base: x, .. } | Expr::Unary { expr: x, .. } => x.walk(f),
            Expr::Index {
                base: a, index: b, ..
            }
            | Expr::Range { lo: a, hi: b, .. }
            | Expr::Binary { lhs: a, rhs: b, .. }
            | Expr::LetIn {
                value: a, body: b, ..
            } => {
                a.walk(f);
                b.walk(f);
            }
            Expr::If {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                cond.walk(f);
                then_branch.walk(f);
                else_branch.walk(f);
            }
            Expr::Quantifier { bindings, body, .. } => {
                for b in bindings {
                    if let QuantDomain::Expr(e) = &b.domain {
                        e.walk(f);
                    }
                }
                body.walk(f);
            }
            Expr::Match {
                scrutinee, arms, ..
            } => {
                scrutinee.walk(f);
                arms.iter().for_each(|a| a.body.walk(f));
            }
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

/// One atomic `step [label] { [choose x in e ...] [await p] field = e ... }` of an action.
#[derive(Clone, Debug, PartialEq)]
pub struct StepBlock {
    pub label: Option<Ident>,
    pub choices: Vec<(Ident, Expr)>,
    pub await_: Option<Expr>,
    pub assigns: Vec<(Ident, Expr)>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ActionDecl {
    pub name: Ident,
    pub fairness: Fairness,
    pub params: Vec<Param>,
    /// Optional Markov transition weight (`weight N`, default 1).
    pub weight: Option<(u64, Span)>,
    /// Optional performance / reward counters (`cost latency = 20, retries = 1`).
    pub costs: Vec<(Ident, i64, Span)>,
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
    /// A state predicate evaluated in the current state.
    Atom(Expr),
    /// `not F`
    Not(Box<Temporal>),
    /// `F and G`
    And(Box<Temporal>, Box<Temporal>),
    /// `F or G`
    Or(Box<Temporal>, Box<Temporal>),
    /// `F implies G`
    Implies(Box<Temporal>, Box<Temporal>),
    /// `always F` (□F): F holds in every state of the run.
    Always(Box<Temporal>),
    /// `eventually F` (◇F): F holds in some state, now or later.
    Eventually(Box<Temporal>),
    /// `F until G` (strong until: G eventually holds, and F holds before it).
    Until(Box<Temporal>, Box<Temporal>),
    /// `F unless G` (weak until: F holds before G, or forever if G never holds).
    Unless(Box<Temporal>, Box<Temporal>),
    /// `F leads_to G` (□(F → ◇G)): whenever F holds, G holds then or later.
    LeadsTo(Box<Temporal>, Box<Temporal>),
    /// `possibly P` (CTL EF P): some crash-free path from the state reaches P.
    Possibly(Box<Temporal>),
}

impl Temporal {
    /// Collect every state-predicate expression in this temporal formula.
    pub fn exprs(&self) -> Vec<&Expr> {
        let mut out = Vec::new();
        self.collect_exprs(&mut out);
        out
    }

    fn collect_exprs<'a>(&'a self, out: &mut Vec<&'a Expr>) {
        match self {
            Temporal::Atom(e) => out.push(e),
            Temporal::Not(a)
            | Temporal::Always(a)
            | Temporal::Eventually(a)
            | Temporal::Possibly(a) => a.collect_exprs(out),
            Temporal::And(a, b)
            | Temporal::Or(a, b)
            | Temporal::Implies(a, b)
            | Temporal::Until(a, b)
            | Temporal::Unless(a, b)
            | Temporal::LeadsTo(a, b) => {
                a.collect_exprs(out);
                b.collect_exprs(out);
            }
        }
    }

    /// Plain `always <state predicate>`: checked as a state invariant during BFS.
    pub fn as_safety_invariant(&self) -> Option<&Expr> {
        match self {
            Temporal::Always(inner) => match inner.as_ref() {
                Temporal::Atom(e) => Some(e),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn is_liveness(&self) -> bool {
        self.as_safety_invariant().is_none()
    }

    pub fn has_temporal_op(&self) -> bool {
        match self {
            Temporal::Atom(_) => false,
            Temporal::Not(a) => a.has_temporal_op(),
            Temporal::And(a, b) | Temporal::Or(a, b) | Temporal::Implies(a, b) => {
                a.has_temporal_op() || b.has_temporal_op()
            }
            Temporal::Always(_)
            | Temporal::Eventually(_)
            | Temporal::Until(..)
            | Temporal::Unless(..)
            | Temporal::LeadsTo(..)
            | Temporal::Possibly(_) => true,
        }
    }

    pub fn has_linear_temporal_op(&self) -> bool {
        match self {
            Temporal::Atom(_) => false,
            Temporal::Not(a) | Temporal::Possibly(a) => a.has_linear_temporal_op(),
            Temporal::And(a, b) | Temporal::Or(a, b) | Temporal::Implies(a, b) => {
                a.has_linear_temporal_op() || b.has_linear_temporal_op()
            }
            Temporal::Always(_)
            | Temporal::Eventually(_)
            | Temporal::Until(..)
            | Temporal::Unless(..)
            | Temporal::LeadsTo(..) => true,
        }
    }
}

/// Per-property fairness override (`assume { fault delete, fair restore }`).
#[derive(Clone, Debug, PartialEq)]
pub struct FairnessOverride {
    pub action: Ident,
    pub fairness: Fairness,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PropertyDecl {
    pub name: Ident,
    pub title: Option<StrLit>,
    pub assumes: Vec<FairnessOverride>,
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

/// Comparison operator for quantitative Markov expectations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuantCmp {
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
}

impl QuantCmp {
    pub fn symbol(self) -> &'static str {
        match self {
            QuantCmp::Lt => "<",
            QuantCmp::Le => "<=",
            QuantCmp::Gt => ">",
            QuantCmp::Ge => ">=",
            QuantCmp::Eq => "==",
        }
    }

    pub fn holds(self, actual: f64, bound: f64) -> bool {
        const EPS: f64 = 1e-9;
        match self {
            QuantCmp::Lt => actual < bound - EPS,
            QuantCmp::Le => actual <= bound + EPS,
            QuantCmp::Gt => actual > bound + EPS,
            QuantCmp::Ge => actual >= bound - EPS,
            QuantCmp::Eq => (actual - bound).abs() <= 1e-6,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum QuantMetric {
    /// `prob(<predicate>)`: stationary or absorption probability that `<predicate>` holds.
    Prob(Expr),
    /// `cost(<counter>)` or `cost(<counter>, p50|p90|p95|p99)`: expected or percentile cost.
    Cost {
        counter: Ident,
        percentile: Option<u8>,
    },
}

/// Quantitative SLA / Markov assertion inside a `machine`:
/// `expect prob(status == Succeeded) >= 0.99` or `expect cost(latency, p95) <= 300`.
#[derive(Clone, Debug, PartialEq)]
pub struct QuantExpectDecl {
    pub metric: QuantMetric,
    pub cmp: QuantCmp,
    pub bound: f64,
    pub bound_text: String,
    pub span: Span,
}

/// A single step inside a named `scenario` regression test on a `machine`.
#[derive(Clone, Debug, PartialEq)]
pub enum ScenarioStep {
    Call {
        action: Ident,
        args: Vec<(Ident, Expr)>,
        span: Span,
    },
    Reject {
        action: Ident,
        args: Vec<(Ident, Expr)>,
        span: Span,
    },
    Expect {
        expr: Expr,
        span: Span,
    },
}

/// Named executable regression scenario declared inside a `machine`.
#[derive(Clone, Debug, PartialEq)]
pub struct ScenarioDecl {
    pub name: Ident,
    pub steps: Vec<ScenarioStep>,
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
    /// `expect prob(...) >= 0.99` / `expect cost(latency) <= 50`
    pub expects: Vec<QuantExpectDecl>,
    pub actions: Vec<ActionDecl>,
    /// Named regression scenarios (`scenario Name { call ...; reject ...; expect ... }`).
    pub scenarios: Vec<ScenarioDecl>,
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
    ProofExhaustive(Span),
    Base(StrLit, Span),
    Protect(Vec<Value>, Span),
    Let(Let),
    Type(TypeDecl),
    Fn(FnDecl),
    Law(LawDecl),
    Decision(DecisionDecl),
    Machine(MachineDecl),
    Adr(AdrDecl),
    Component(ComponentDecl),
    Waive(WaiveDecl),
    Req(Req),
    Check(Check),
}

impl SpecItem {
    pub fn span(&self) -> Span {
        match self {
            SpecItem::ProofExhaustive(s)
            | SpecItem::Tier(_, s)
            | SpecItem::Base(_, s)
            | SpecItem::Protect(_, s) => *s,
            SpecItem::Let(l) => l.span,
            SpecItem::Type(t) => t.span,
            SpecItem::Fn(f) => f.span,
            SpecItem::Law(l) => l.span,
            SpecItem::Decision(d) => d.span,
            SpecItem::Machine(m) => m.span,
            SpecItem::Adr(a) => a.span,
            SpecItem::Component(c) => c.span,
            SpecItem::Waive(w) => w.span,
            SpecItem::Req(r) => r.span,
            SpecItem::Check(c) => c.span,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AdrDecl {
    pub id: Ident,
    pub title: StrLit,
    pub statement: Option<StrLit>,
    pub rationale: Option<StrLit>,
    pub rejected: Vec<(Ident, StrLit, Span)>,
    pub governs: Vec<Ident>,
    pub status: Option<Ident>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ForbidDecl {
    pub targets: Vec<Ident>,
    pub per: Vec<Ident>,
    pub reason: Option<StrLit>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LockSymbolDecl {
    pub symbol: StrLit,
    pub file: Option<Value>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ComponentDecl {
    pub id: Ident,
    pub title: Option<StrLit>,
    pub doc: Option<StrLit>,
    pub parent: Option<Ident>,
    pub external: bool,
    pub internal: bool,
    pub owns: Vec<Value>,
    pub packages: Vec<Value>,
    pub uses: Vec<Ident>,
    pub forbids: Vec<ForbidDecl>,
    pub lock_symbols: Vec<LockSymbolDecl>,
    pub lock_labels: Vec<StrLit>,
    pub verified_by: Vec<Value>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WaiveDecl {
    pub target: StrLit,
    pub scope: Option<Value>,
    pub reason: StrLit,
    pub expires: Option<StrLit>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Req {
    pub id: Option<Ident>,
    pub title: Option<StrLit>,
    pub per: Vec<Ident>,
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
    Per(Vec<Ident>, Span),
}

impl Modifier {
    pub fn span(&self) -> Span {
        match self {
            Modifier::Hint(_, s) | Modifier::Advisory(s) | Modifier::Per(_, s) => *s,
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
pub struct JsonContract {
    pub path: Value,
    pub pointer: Option<StrLit>,
    pub each: bool,
    pub binding: Ident,
    pub ty: TypeExpr,
    pub ensures: Vec<Expr>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CheckKind {
    JsonContract(Box<JsonContract>),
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
    LockSymbol {
        symbol: StrLit,
        file: Option<Value>,
    },
    LockLabel {
        tag: StrLit,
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
    /// `must contain <pattern> at most N times`, counted over all files together.
    MaxMatches(Value, i64, Span),
    MaxLines(i64, Span),
    MaxBytes(i64, Span),
    /// `must have live links`: relative Markdown links lead somewhere.
    LiveLinks,
    NotImport(Vec<Value>),
    AcyclicImports,
    /// `must be indexed [in "meta.index"]`: every file has a fresh, valid
    /// Cognition Index entry.
    Indexed(Option<Value>),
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
