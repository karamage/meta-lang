//! Shared safety evaluation for `verify`, `sim`, and `trace`.
//!
//! All three engines check initial-state refinement types, invariants, plain
//! `always` properties, post-state types, `ensure` postconditions, `transition`
//! rules, and `terminal` predicates through these functions so every path
//! returns the same pass / violation / evaluation-error classification.

use std::collections::BTreeMap;

use crate::diag::Span;
use crate::sema::check::SemanticModel;
use crate::sema::eval::{eval_expr, satisfies_type, EvalCtx, Val, THREADS_KEY};
use crate::sema::types::Ty;
use crate::syntax::ast::{ActionDecl, MachineDecl};

use super::{
    eval_action_expr, fmt_state, globals_of, safety_props, step_span, EdgeKind, Mc, StateMap, Succ,
};

/// Result of checking a safety obligation (initial state, single step, or predicate).
#[derive(Clone, Debug)]
pub enum SafetyFailure {
    /// A safety obligation evaluated cleanly to `false` (or a value violated a refinement type).
    Violated {
        code: &'static str,
        message: String,
        span: Span,
        label: String,
        target: String,
        help: Option<String>,
    },
    /// Evaluating an expression or refinement predicate failed (e.g., division by zero,
    /// overflow, index out of bounds, or non-Bool where Bool was expected).
    EvalError {
        code: &'static str,
        message: String,
        span: Span,
        target: String,
    },
}

impl SafetyFailure {
    pub fn is_eval_error(&self) -> bool {
        matches!(self, SafetyFailure::EvalError { .. })
    }

    pub fn code(&self) -> &'static str {
        match self {
            SafetyFailure::Violated { code, .. } | SafetyFailure::EvalError { code, .. } => code,
        }
    }

    pub fn message(&self) -> &str {
        match self {
            SafetyFailure::Violated { message, .. } | SafetyFailure::EvalError { message, .. } => {
                message
            }
        }
    }

    pub fn span(&self) -> Span {
        match self {
            SafetyFailure::Violated { span, .. } | SafetyFailure::EvalError { span, .. } => *span,
        }
    }

    pub fn target(&self) -> &str {
        match self {
            SafetyFailure::Violated { target, .. } | SafetyFailure::EvalError { target, .. } => {
                target
            }
        }
    }
}

/// Evaluate `init` expressions and verify that every initial field value
/// satisfies its declared (possibly refined) type.
///
/// Returns `(init_state_with_threads, globals_only_init)`.
pub(super) fn eval_init_state(
    mac: &MachineDecl,
    model: &SemanticModel,
    fields: &[(String, Ty)],
) -> Result<(StateMap, StateMap), Box<SafetyFailure>> {
    let field_map: BTreeMap<&str, &Ty> = fields.iter().map(|(n, t)| (n.as_str(), t)).collect();
    let concurrent = mac.actions.iter().any(ActionDecl::is_multi_step);
    let empty_ctx = EvalCtx::new(model);
    let mut init_state = BTreeMap::new();

    for (fname, fexpr) in &mac.init {
        let v = eval_expr(fexpr, &empty_ctx).map_err(|e| {
            Box::new(SafetyFailure::EvalError {
                code: "E0530",
                message: e.message,
                span: e.span,
                target: format!("init.{}", fname.name),
            })
        })?;
        if let Some(fty) = field_map.get(fname.name.as_str()) {
            match satisfies_type(&v, fty, model) {
                Ok(true) => {}
                Ok(false) => {
                    return Err(Box::new(SafetyFailure::Violated {
                        code: "E0530",
                        message: format!(
                            "`init` value `{}` for `{}` violates refinement type `{}`",
                            v.display(),
                            fname.name,
                            fty.display()
                        ),
                        span: fexpr.span(),
                        label: format!("outside `{}`", fty.display()),
                        target: format!("init.{}", fname.name),
                        help: None,
                    }));
                }
                Err(e) => {
                    return Err(Box::new(SafetyFailure::EvalError {
                        code: "E0530",
                        message: e.message,
                        span: e.span,
                        target: format!("init.{}", fname.name),
                    }));
                }
            }
        }
        init_state.insert(fname.name.clone(), v);
    }

    let globals_init = init_state.clone();
    if concurrent {
        init_state.insert(THREADS_KEY.into(), Val::List(Vec::new()));
    }
    Ok((init_state, globals_init))
}

/// Check every `invariant` and plain `always` property in the initial state (step 0).
pub(super) fn check_init_safety(
    mc: &Mc<'_>,
    init_state: &StateMap,
) -> Result<(), Box<SafetyFailure>> {
    let ctx = mc.pred_ctx_checked(init_state).map_err(|e| {
        Box::new(SafetyFailure::EvalError {
            code: "E0531",
            message: e.msg,
            span: e.span,
            target: "enabled".into(),
        })
    })?;
    for (name, expr, kind) in safety_props(mc.mac) {
        match eval_expr(expr, &ctx) {
            Ok(Val::Bool(true)) => {}
            Ok(Val::Bool(false)) => {
                return Err(Box::new(SafetyFailure::Violated {
                    code: "E0531",
                    message: format!(
                        "{kind} `{name}` is violated in `init` state of machine `{}`",
                        mc.mac.name.name
                    ),
                    span: expr.span(),
                    label: "false in the initial state".into(),
                    target: name.to_string(),
                    help: Some(format!("state 0 (init): {}", fmt_state(init_state))),
                }));
            }
            Ok(other) => {
                return Err(Box::new(SafetyFailure::EvalError {
                    code: "E0531",
                    message: format!("expected `Bool`, got `{}`", other.display()),
                    span: expr.span(),
                    target: name.to_string(),
                }));
            }
            Err(e) => {
                return Err(Box::new(SafetyFailure::EvalError {
                    code: "E0531",
                    message: e.message,
                    span: expr.span(),
                    target: name.to_string(),
                }));
            }
        }
    }
    Ok(())
}

/// Evaluate `terminal { ... }` on `state`, propagating any evaluation error
/// instead of silently treating it as `false`.
pub(super) fn eval_terminal(mc: &Mc<'_>, state: &StateMap) -> Result<bool, Box<SafetyFailure>> {
    let Some(t) = &mc.mac.terminal else {
        return Ok(false);
    };
    let ctx = mc.pred_ctx_checked(state).map_err(|e| {
        Box::new(SafetyFailure::EvalError {
            code: "E0530",
            message: e.msg,
            span: e.span,
            target: "terminal".into(),
        })
    })?;
    match eval_expr(t, &ctx) {
        Ok(Val::Bool(b)) => Ok(b),
        Ok(other) => Err(Box::new(SafetyFailure::EvalError {
            code: "E0530",
            message: format!("`terminal` expected `Bool`, got `{}`", other.display()),
            span: t.span(),
            target: "terminal".into(),
        })),
        Err(e) => Err(Box::new(SafetyFailure::EvalError {
            code: "E0530",
            message: e.message,
            span: t.span(),
            target: "terminal".into(),
        })),
    }
}

/// Check every safety obligation on a single transition `cur -> succ.next`:
/// 1. Post-state field refinement types (`E0532`)
/// 2. Action `ensure` postcondition for atomic non-multi-step actions (`E0533`)
/// 3. Invariants and plain `always` properties (`E0534`)
/// 4. `transition` rules whenever global state changed (`E0538`)
pub(super) fn check_step_safety(
    mc: &Mc<'_>,
    cur: &StateMap,
    succ: &Succ,
    steps_taken: usize,
) -> Result<(), Box<SafetyFailure>> {
    let decl = &mc.mac.actions[succ.act];

    // 1. Field refinement types.
    for (fname, fty) in &mc.fields {
        let Some(fv) = succ.next.get(fname) else {
            continue;
        };
        match satisfies_type(fv, fty, mc.model) {
            Ok(true) => {}
            Ok(false) => {
                return Err(Box::new(SafetyFailure::Violated {
                    code: "E0532",
                    message: format!(
                        "action `{}` produced `{fname} = {}`, violating refinement type `{}`",
                        decl.name.name,
                        fv.display(),
                        fty.display()
                    ),
                    span: step_span(decl, succ.kind, fname),
                    label: format!("can leave `{fname}` outside `{}`", fty.display()),
                    target: fname.clone(),
                    help: None,
                }));
            }
            Err(e) => {
                return Err(Box::new(SafetyFailure::EvalError {
                    code: "E0532",
                    message: e.message,
                    span: step_span(decl, succ.kind, fname),
                    target: fname.clone(),
                }));
            }
        }
    }

    // 2. `ensure`, for atomic non-multi-step actions.
    if succ.kind == EdgeKind::Atomic && !decl.is_multi_step() {
        if let Some(ens) = &decl.ensure {
            match eval_action_expr(ens, cur, &succ.args, Some(&succ.next), mc.model) {
                Ok(Val::Bool(true)) => {}
                Ok(Val::Bool(false)) => {
                    return Err(Box::new(SafetyFailure::Violated {
                        code: "E0533",
                        message: format!(
                            "action `{}` violated its `ensure` postcondition",
                            decl.name.name
                        ),
                        span: ens.span(),
                        label: "postcondition falsified".into(),
                        target: format!("{}.ensure", decl.name.name),
                        help: None,
                    }));
                }
                Ok(other) => {
                    return Err(Box::new(SafetyFailure::EvalError {
                        code: "E0533",
                        message: format!("`ensure` expected `Bool`, got `{}`", other.display()),
                        span: ens.span(),
                        target: format!("{}.ensure", decl.name.name),
                    }));
                }
                Err(msg) => {
                    return Err(Box::new(SafetyFailure::EvalError {
                        code: "E0533",
                        message: msg,
                        span: ens.span(),
                        target: format!("{}.ensure", decl.name.name),
                    }));
                }
            }
        }
    }

    // 3. Invariants and plain `always` properties.
    let next_ctx = mc.pred_ctx_checked(&succ.next).map_err(|e| {
        Box::new(SafetyFailure::EvalError {
            code: "E0534",
            message: e.msg,
            span: e.span,
            target: "enabled".into(),
        })
    })?;
    for (name, expr, what) in safety_props(mc.mac) {
        match eval_expr(expr, &next_ctx) {
            Ok(Val::Bool(true)) => {}
            Ok(Val::Bool(false)) => {
                let help = match succ.kind {
                    EdgeKind::Atomic => format!(
                        "strengthen `{}`'s `require` guard or fix its `step` transition",
                        decl.name.name
                    ),
                    EdgeKind::Crash(_) | EdgeKind::NodeCrash => format!(
                        "`{}` crashed part-way; make the steps before the crash leave a consistent state (or persist ephemeral state), or merge them into one step",
                        decl.name.name
                    ),
                    _ => format!(
                        "other actions interleave between the steps of `{}`; guard the critical steps with `await`, or merge them into one atomic step",
                        decl.name.name
                    ),
                };
                return Err(Box::new(SafetyFailure::Violated {
                    code: "E0534",
                    message: format!(
                        "{what} `{name}` violated in machine `{}` after {steps_taken} step(s)",
                        mc.mac.name.name
                    ),
                    span: expr.span(),
                    label: "false in the last state below".into(),
                    target: name.to_string(),
                    help: Some(help),
                }));
            }
            Ok(other) => {
                return Err(Box::new(SafetyFailure::EvalError {
                    code: "E0534",
                    message: format!("expected `Bool`, got `{}`", other.display()),
                    span: expr.span(),
                    target: name.to_string(),
                }));
            }
            Err(e) => {
                return Err(Box::new(SafetyFailure::EvalError {
                    code: "E0534",
                    message: e.message,
                    span: expr.span(),
                    target: name.to_string(),
                }));
            }
        }
    }

    // 4. `transition` rules (skipped when global state is unchanged).
    if !mc.mac.transitions.is_empty() {
        let pre = globals_of(cur);
        if pre != globals_of(&succ.next) {
            for rule in &mc.mac.transitions {
                let mut vars = succ.next.clone();
                vars.insert("old".into(), Val::Record(pre.clone()));
                let ctx = EvalCtx::with_vars(mc.model, vars);
                match eval_expr(&rule.expr, &ctx) {
                    Ok(Val::Bool(true)) => {}
                    Ok(Val::Bool(false)) => {
                        return Err(Box::new(SafetyFailure::Violated {
                            code: "E0538",
                            message: format!(
                                "transition rule `{}` broken by `{}` in machine `{}`",
                                rule.name.name, decl.name.name, mc.mac.name.name
                            ),
                            span: rule.expr.span(),
                            label: "false for the last step below".into(),
                            target: rule.name.name.clone(),
                            help: None,
                        }));
                    }
                    Ok(other) => {
                        return Err(Box::new(SafetyFailure::EvalError {
                            code: "E0538",
                            message: format!(
                                "transition rule `{}` expected `Bool`, got `{}`",
                                rule.name.name,
                                other.display()
                            ),
                            span: rule.expr.span(),
                            target: rule.name.name.clone(),
                        }));
                    }
                    Err(e) => {
                        return Err(Box::new(SafetyFailure::EvalError {
                            code: "E0538",
                            message: e.message,
                            span: rule.expr.span(),
                            target: rule.name.name.clone(),
                        }));
                    }
                }
            }
        }
    }

    Ok(())
}
