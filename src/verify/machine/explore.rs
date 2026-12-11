//! Breadth-first exploration: successors (atomic actions, thread steps and
//! crashes) and every safety check on every transition.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use super::*;

impl Mc<'_> {
    pub(super) fn thread_record(
        &self,
        act: usize,
        args: &ArgList,
        pc: usize,
        locals: StateMap,
    ) -> Val {
        let decl = &self.mac.actions[act];
        let mut r = BTreeMap::new();
        r.insert("action".into(), Val::Str(decl.name.name.clone()));
        r.insert("args".into(), Val::Record(args.iter().cloned().collect()));
        r.insert("at".into(), Val::Str(decl.step_label(pc)));
        r.insert("locals".into(), Val::Record(locals));
        r.insert("pc".into(), Val::Int(pc as i64));
        Val::Record(r)
    }

    /// Decode a thread record into (action index, args, pc, locals).
    pub(super) fn decode_thread(&self, t: &Val) -> Option<(usize, ArgList, usize, StateMap)> {
        let Val::Record(r) = t else { return None };
        let Some(Val::Str(name)) = r.get("action") else {
            return None;
        };
        let act = *self.act_index.get(name)?;
        let args = match r.get("args") {
            Some(Val::Record(a)) => {
                // Keep the declared parameter order.
                self.mac.actions[act]
                    .params
                    .iter()
                    .filter_map(|p| {
                        a.get(&p.name.name)
                            .map(|v| (p.name.name.clone(), v.clone()))
                    })
                    .collect()
            }
            _ => Vec::new(),
        };
        let pc = match r.get("pc") {
            Some(Val::Int(n)) => *n as usize,
            _ => return None,
        };
        let locals = match r.get("locals") {
            Some(Val::Record(l)) => l.clone(),
            _ => BTreeMap::new(),
        };
        Some((act, args, pc, locals))
    }

    /// Run step `idx` of `act`. `Ok(None)` when its `await` is false.
    pub(super) fn run_step(
        &self,
        act: usize,
        idx: usize,
        state: &StateMap,
        args: &ArgList,
        locals: &mut StateMap,
    ) -> Result<Option<StateMap>, StepErr> {
        let decl = &self.mac.actions[act];
        let st = &decl.steps[idx];
        let mut vars = state.clone();
        vars.extend(args.iter().cloned());
        vars.extend(locals.clone());
        let ctx = EvalCtx::with_vars(self.model, vars);
        if let Some(aw) = &st.await_ {
            match eval_expr(aw, &ctx) {
                Ok(Val::Bool(true)) => {}
                Ok(_) => return Ok(None),
                Err(e) => {
                    return Err(StepErr {
                        code: "E0530",
                        msg: e.message,
                        span: aw.span(),
                    })
                }
            }
        }
        let mut writes = Vec::with_capacity(st.assigns.len());
        for (f, e) in &st.assigns {
            let v = eval_expr(e, &ctx).map_err(|err| StepErr {
                code: "E0532",
                msg: err.message,
                span: e.span(),
            })?;
            writes.push((f.name.clone(), v));
        }
        let mut next = state.clone();
        for (f, v) in writes {
            match locals.get_mut(&f) {
                Some(slot) => *slot = v,
                None => {
                    next.insert(f, v);
                }
            }
        }
        Ok(Some(next))
    }

    pub(super) fn init_locals(
        &self,
        act: usize,
        state: &StateMap,
        args: &ArgList,
    ) -> Result<StateMap, StepErr> {
        let mut locals = BTreeMap::new();
        for l in &self.mac.actions[act].locals {
            let v =
                eval_action_expr(&l.init, state, args, None, self.model).map_err(|m| StepErr {
                    code: "E0532",
                    msg: m,
                    span: l.init.span(),
                })?;
            locals.insert(l.name.name.clone(), v);
        }
        Ok(locals)
    }

    /// All transitions out of `state`, plus action calls whose `require` is false.
    pub(super) fn successors(&self, state: &StateMap, mode: Mode) -> SuccResult {
        let mut out = Vec::new();
        let mut disabled = Vec::new();
        let threads = threads_of(state);
        // Guards are evaluated in one context per state; arguments come and go.
        let mut guard_ctx = EvalCtx::with_vars(self.model, state.clone());

        for (ai, act) in self.mac.actions.iter().enumerate() {
            for args in &self.arg_tuples[ai] {
                let kind = if act.is_multi_step() && mode == Mode::Interleaved {
                    EdgeKind::Start
                } else {
                    EdgeKind::Atomic
                };
                let fail = |e: StepErr| (e, ai, args.clone(), kind);
                if let Some(req) = &act.require {
                    for (k, v) in args {
                        guard_ctx.vars.insert(k.clone(), v.clone());
                    }
                    let verdict = eval_expr(req, &guard_ctx).map_err(|e| e.message);
                    for (k, _) in args {
                        guard_ctx.vars.remove(k);
                    }
                    match verdict {
                        Ok(Val::Bool(true)) => {}
                        Ok(_) => {
                            disabled.push((ai, args.clone()));
                            continue;
                        }
                        Err(m) => {
                            return Err(fail(StepErr {
                                code: "E0530",
                                msg: m,
                                span: req.span(),
                            }))
                        }
                    }
                }
                if act.steps.is_empty() {
                    for next in self.relational_successors(act, state, args).map_err(fail)? {
                        out.push(Succ {
                            act: ai,
                            args: args.clone(),
                            kind,
                            next,
                        });
                    }
                    continue;
                }
                let mut locals = self.init_locals(ai, state, args).map_err(fail)?;
                if kind == EdgeKind::Start {
                    if threads.len() >= self.max_threads {
                        continue;
                    }
                    let Some(mut next) = self
                        .run_step(ai, 0, state, args, &mut locals)
                        .map_err(fail)?
                    else {
                        continue;
                    };
                    let mut ts = threads.clone();
                    ts.push(self.thread_record(ai, args, 1, locals));
                    ts.sort();
                    next.insert(THREADS_KEY.into(), Val::List(ts));
                    out.push(Succ {
                        act: ai,
                        args: args.clone(),
                        kind,
                        next,
                    });
                    continue;
                }
                // Atomic: run every step back to back.
                let mut cur = state.clone();
                let mut blocked = false;
                for idx in 0..act.steps.len() {
                    match self
                        .run_step(ai, idx, &cur, args, &mut locals)
                        .map_err(fail)?
                    {
                        Some(n) => cur = n,
                        None => {
                            blocked = true;
                            break;
                        }
                    }
                }
                if !blocked {
                    out.push(Succ {
                        act: ai,
                        args: args.clone(),
                        kind,
                        next: cur,
                    });
                }
            }
        }

        // Running threads take their next step, or crash before it.
        let mut seen = BTreeSet::new();
        for t in &threads {
            if !seen.insert(t.clone()) {
                continue;
            }
            let Some((ai, args, pc, mut locals)) = self.decode_thread(t) else {
                continue;
            };
            let mut rest = threads.clone();
            if let Some(pos) = rest.iter().position(|x| x == t) {
                rest.remove(pos);
            }
            if self.crashes {
                let mut next = state.clone();
                next.insert(THREADS_KEY.into(), Val::List(rest.clone()));
                out.push(Succ {
                    act: ai,
                    args: args.clone(),
                    kind: EdgeKind::Crash(pc),
                    next,
                });
            }
            let kind = EdgeKind::Step(pc);
            let stepped = self
                .run_step(ai, pc, state, &args, &mut locals)
                .map_err(|e| (e, ai, args.clone(), kind))?;
            if let Some(mut next) = stepped {
                if pc + 1 < self.mac.actions[ai].steps.len() {
                    rest.push(self.thread_record(ai, &args, pc + 1, locals));
                    rest.sort();
                }
                next.insert(THREADS_KEY.into(), Val::List(rest));
                out.push(Succ {
                    act: ai,
                    args,
                    kind,
                    next,
                });
            }
        }
        Ok((out, disabled))
    }

    /// Successors of a relational action (`ensure` without `step`): every
    /// state of the (small) field domain that satisfies the postcondition.
    pub(super) fn relational_successors(
        &self,
        act: &ActionDecl,
        cur: &StateMap,
        args: &ArgList,
    ) -> Result<Vec<StateMap>, StepErr> {
        let Some(ens) = &act.ensure else {
            return Ok(vec![cur.clone()]);
        };
        let mut field_domains = Vec::new();
        let mut product_est = 1usize;
        for (fname, fty) in &self.fields {
            let vals = sample_type_domain(fty, self.model, &self.thresholds);
            product_est = product_est.saturating_mul(vals.len().max(1));
            if product_est > 1_024 {
                return Err(StepErr {
                    code: "E0537",
                    msg: format!(
                        "relational action `{}` without `step {{ ... }}` has state domain > 1024 ({product_est}); add a `step {{ ... }}` block",
                        act.name.name
                    ),
                    span: act.span,
                });
            }
            field_domains.push((fname.clone(), vals));
        }
        let mut valid = Vec::new();
        for cand in cartesian_args(&field_domains, 1_024) {
            let mut map: StateMap = cand.into_iter().collect();
            if let Some(ts) = cur.get(THREADS_KEY) {
                map.insert(THREADS_KEY.into(), ts.clone());
            }
            if matches!(
                eval_action_expr(ens, cur, args, Some(&map), self.model),
                Ok(Val::Bool(true))
            ) {
                valid.push(map);
            }
        }
        if valid.is_empty() {
            return Err(StepErr {
                code: "E0533",
                msg: format!(
                    "relational action `{}` has an unsatisfiable `ensure` postcondition from reachable state {}",
                    act.name.name,
                    fmt_state(cur)
                ),
                span: ens.span(),
            });
        }
        Ok(valid)
    }

    pub(super) fn explore(
        &self,
        init: &StateMap,
        mode: Mode,
        limits: Limits,
        diags: &mut Vec<Diagnostic>,
    ) -> Option<Explored> {
        let Limits {
            max_depth,
            max_states,
            deadlocks: check_deadlocks,
            blocked: check_blocked,
        } = limits;
        let mac = self.mac;
        let n_acts = mac.actions.len();
        let mut ex = Explored {
            states: vec![init.clone()],
            depths: vec![0],
            parents: vec![None],
            adj: vec![Vec::new()],
            complete: vec![true],
            disabled: vec![Vec::new()],
            first_fire: vec![None; n_acts],
            action_hits: vec![0; n_acts],
            transitions: 0,
            truncated: false,
            max_depth_reached: 0,
            terminal: BTreeSet::new(),
        };
        let mut visited: HashMap<StateMap, usize> = HashMap::new();
        visited.insert(init.clone(), 0);
        let mut queue = VecDeque::from([0usize]);
        let safety = safety_props(mac);

        while let Some(sid) = queue.pop_front() {
            let cur = ex.states[sid].clone();
            let depth = ex.depths[sid];
            ex.max_depth_reached = ex.max_depth_reached.max(depth);
            let is_terminal = match &mac.terminal {
                Some(t) => eval_pred(t, &cur, self.model).unwrap_or(false),
                None => false,
            };
            if is_terminal {
                ex.terminal.insert(sid);
            }

            let (succs, disabled) = match self.successors(&cur, mode) {
                Ok(r) => r,
                Err((e, act, args, kind)) => {
                    let label = self.edge_label(act, &args, kind);
                    diags.push(
                        Diagnostic::error(e.code, e.msg, e.span).note(self.trace_note(
                            &ex,
                            sid,
                            Some((&label, None)),
                        )),
                    );
                    return None;
                }
            };
            for (ai, args) in disabled {
                if ex.disabled[sid].len() < 6 {
                    ex.disabled[sid].push((ai, args));
                }
            }

            let mut progress = false;
            for Succ {
                act,
                args,
                kind,
                next,
            } in succs
            {
                let decl = &mac.actions[act];
                if !matches!(kind, EdgeKind::Crash(_)) {
                    progress = true;
                }
                if matches!(kind, EdgeKind::Atomic | EdgeKind::Start) {
                    ex.action_hits[act] += 1;
                }
                ex.transitions += 1;
                let label = || self.edge_label(act, &args, kind);

                // Field types.
                for (fname, fty) in &self.fields {
                    let Some(fv) = next.get(fname) else { continue };
                    if !satisfies_type(fv, fty, self.model).unwrap_or(false) {
                        diags.push(
                            Diagnostic::error(
                                "E0532",
                                format!(
                                    "action `{}` produced `{fname} = {}`, violating refinement type `{}`",
                                    decl.name.name,
                                    fv.display(),
                                    fty.display()
                                ),
                                step_span(decl, kind, fname),
                            )
                            .label(format!("can leave `{fname}` outside `{}`", fty.display()))
                            .note(self.trace_note(&ex, sid, Some((&label(), Some(&next))))),
                        );
                        return None;
                    }
                }

                // `ensure`, for atomic actions.
                if kind == EdgeKind::Atomic && !decl.is_multi_step() {
                    if let Some(ens) = &decl.ensure {
                        match eval_action_expr(ens, &cur, &args, Some(&next), self.model) {
                            Ok(Val::Bool(false)) => {
                                diags.push(
                                    Diagnostic::error(
                                        "E0533",
                                        format!(
                                            "action `{}` violated its `ensure` postcondition",
                                            decl.name.name
                                        ),
                                        ens.span(),
                                    )
                                    .label("postcondition falsified")
                                    .note(self.trace_note(
                                        &ex,
                                        sid,
                                        Some((&label(), Some(&next))),
                                    )),
                                );
                                return None;
                            }
                            Ok(_) => {}
                            Err(msg) => {
                                diags.push(Diagnostic::error("E0533", msg, ens.span()));
                                return None;
                            }
                        }
                    }
                }

                // Invariants and `always` properties, all evaluated in one context.
                let next_ctx = EvalCtx::with_vars(self.model, next.clone());
                for (name, expr, what) in &safety {
                    let verdict = match eval_expr(expr, &next_ctx) {
                        Ok(Val::Bool(b)) => Ok(b),
                        Ok(other) => Err(format!("expected `Bool`, got `{}`", other.display())),
                        Err(e) => Err(e.message),
                    };
                    match verdict {
                        Ok(true) => {}
                        Ok(false) => {
                            let steps_taken = depth + 1;
                            diags.push(
                                Diagnostic::error(
                                    "E0534",
                                    format!(
                                        "{what} `{name}` violated in machine `{}` after {steps_taken} step(s)",
                                        mac.name.name
                                    ),
                                    expr.span(),
                                )
                                .label("false in the last state below")
                                .note(self.trace_note(&ex, sid, Some((&label(), Some(&next)))))
                                .help(match kind {
                                    EdgeKind::Atomic => format!(
                                        "strengthen `{}`'s `require` guard or fix its `step` transition",
                                        decl.name.name
                                    ),
                                    EdgeKind::Crash(_) => format!(
                                        "`{}` crashed part-way; make the steps before the crash leave a consistent state, or merge them into one step",
                                        decl.name.name
                                    ),
                                    _ => format!(
                                        "other actions interleave between the steps of `{}`; guard the critical steps with `await`, or merge them into one atomic step",
                                        decl.name.name
                                    ),
                                }),
                            );
                            return None;
                        }
                        Err(msg) => {
                            diags.push(Diagnostic::error("E0534", msg, expr.span()));
                            return None;
                        }
                    }
                }

                // `transition` rules: skipped when no state field changed (stuttering).
                let pre = if mac.transitions.is_empty() {
                    StateMap::new()
                } else {
                    globals_of(&cur)
                };
                if !mac.transitions.is_empty() && pre != globals_of(&next) {
                    for rule in &mac.transitions {
                        let mut vars = next.clone();
                        vars.insert("old".into(), Val::Record(pre.clone()));
                        let ctx = EvalCtx::with_vars(self.model, vars);
                        match eval_expr(&rule.expr, &ctx) {
                            Ok(Val::Bool(true)) => {}
                            Ok(_) => {
                                diags.push(
                                    Diagnostic::error(
                                        "E0538",
                                        format!(
                                            "transition rule `{}` broken by `{}` in machine `{}`",
                                            rule.name.name, decl.name.name, mac.name.name
                                        ),
                                        rule.expr.span(),
                                    )
                                    .label("false for the last step below")
                                    .note(self.trace_note(
                                        &ex,
                                        sid,
                                        Some((&label(), Some(&next))),
                                    )),
                                );
                                return None;
                            }
                            Err(e) => {
                                diags.push(Diagnostic::error("E0538", e.message, rule.expr.span()));
                                return None;
                            }
                        }
                    }
                }

                // Record the edge (and the state, when it is new and within bounds).
                let next_sid = if let Some(&existing) = visited.get(&next) {
                    existing
                } else if depth < max_depth && ex.states.len() < max_states {
                    let id = ex.states.len();
                    ex.states.push(next.clone());
                    ex.depths.push(depth + 1);
                    ex.parents.push(Some((sid, ex.adj[sid].len())));
                    ex.adj.push(Vec::new());
                    ex.complete.push(true);
                    ex.disabled.push(Vec::new());
                    visited.insert(next, id);
                    queue.push_back(id);
                    id
                } else {
                    ex.truncated = true;
                    ex.complete[sid] = false;
                    continue;
                };
                if matches!(kind, EdgeKind::Atomic | EdgeKind::Start)
                    && ex.first_fire[act].is_none()
                {
                    ex.first_fire[act] = Some((sid, ex.adj[sid].len()));
                }
                ex.adj[sid].push(Edge {
                    act,
                    args,
                    kind,
                    to: next_sid,
                });
            }

            if progress {
                continue;
            }
            let threads = threads_of(&cur);
            if !threads.is_empty() && check_blocked {
                let blocked: Vec<String> = threads
                    .iter()
                    .filter_map(|t| self.decode_thread(t))
                    .map(|(ai, args, pc, _)| {
                        let decl = &mac.actions[ai];
                        let cond = decl.steps[pc]
                            .await_
                            .as_ref()
                            .map(crate::syntax::pretty::expr_top)
                            .unwrap_or_default();
                        format!(
                            "{} is blocked at `{}` on `await {cond}`",
                            fmt_call(&decl.name.name, &args),
                            decl.step_label(pc)
                        )
                    })
                    .collect();
                let mut d = Diagnostic::error(
                    "E0535",
                    format!(
                        "deadlock in machine `{}` after {depth} step(s): {} running thread{} can never continue",
                        mac.name.name,
                        threads.len(),
                        if threads.len() == 1 { "" } else { "s" }
                    ),
                    mac.name.span,
                )
                .label("every running thread waits on an `await` that can never become true")
                .note(self.trace_note(&ex, sid, None));
                for b in blocked {
                    d = d.note(b);
                }
                diags.push(d.help(
                    "threads that wait for each other deadlock; acquire shared resources in one global order, or release before waiting",
                ));
                return None;
            }
            if check_deadlocks && !is_terminal {
                diags.push(
                    Diagnostic::error(
                        "E0535",
                        format!(
                            "deadlock in non-terminal state of machine `{}` after {depth} step(s)",
                            mac.name.name
                        ),
                        mac.name.span,
                    )
                    .label("no action enabled in reachable non-terminal state")
                    .note(self.trace_note(&ex, sid, None))
                    .help("mark legitimate end states with `terminal { ... }` or relax an action's `require` guard"),
                );
                return None;
            }
        }
        Some(ex)
    }

    pub(super) fn edge_label(&self, act: usize, args: &[(String, Val)], kind: EdgeKind) -> String {
        let decl = &self.mac.actions[act];
        let call = fmt_call(&decl.name.name, args);
        match kind {
            EdgeKind::Atomic => call,
            EdgeKind::Start => format!("{call}.{}", decl.step_label(0)),
            EdgeKind::Step(i) => format!("{call}.{}", decl.step_label(i)),
            EdgeKind::Crash(i) => format!("{call} crashes before `{}`", decl.step_label(i)),
        }
    }

    /// The shortest trace to `sid`, optionally followed by one more step and
    /// the state it produced.
    pub(super) fn trace_note(
        &self,
        ex: &Explored,
        sid: usize,
        extra: Option<(&str, Option<&StateMap>)>,
    ) -> String {
        let chain = path_to(sid, &ex.parents);
        let total = chain.len() + usize::from(extra.is_some_and(|(_, s)| s.is_some()));
        let mut out = format!(
            "counterexample trace (shortest path, {} transition(s)):\n",
            chain.len() + usize::from(extra.is_some())
        );
        out.push_str(&format!(
            "  state 0 (init):   {}\n",
            fmt_state(&ex.states[0])
        ));
        for (i, (from, ei)) in chain.iter().enumerate() {
            let e = &ex.adj[*from][*ei];
            let n = i + 1;
            out.push_str(&format!(
                "  step  {n}:          {}\n  state {n}:          {}\n",
                self.edge_label(e.act, &e.args, e.kind),
                fmt_state(&ex.states[e.to])
            ));
        }
        match extra {
            Some((label, Some(broken))) => out.push_str(&format!(
                "  step  {total}:          {label}\n  state {total} (broken): {}",
                fmt_state(broken)
            )),
            Some((label, None)) => out.push_str(&format!("  failing step:     {label}")),
            None => {}
        }
        out.trim_end().to_string()
    }
}
