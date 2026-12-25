//! Formal verification engine for `meta-lang`: proves refinement type
//! inhabitation, algebraic laws, decision table completeness/consistency, and
//! bounded state-machine properties, producing a [`ProofCertificate`].

pub mod decision;
pub mod evidence;
pub mod fingerprint;
mod graph;
pub mod law;
pub mod linear;
pub(crate) mod liveness;
pub(crate) mod ltl;
pub mod machine;
pub mod markov;
pub mod mutate;
pub(crate) mod symmetry;

use std::time::Instant;

use serde::Serialize;

use crate::diag::Diagnostic;
use crate::sema::check::SemanticModel;

pub use decision::{DecisionVector, VerifiedDecision};
pub use law::VerifiedLaw;
pub use machine::record::{
    compute_spec_digest, parse_trace_record, render_scenario_draft, replay_trace_record,
    NamedTypedVal, RecordedStep, RecordedStepKind, ReplayError, ReplayReport, TraceOptions,
    TraceOutcome, TraceRecord, TypedVal, TRACE_SCHEMA_V1,
};
pub use machine::{
    ConformanceTrace, DiagramEdge, ReachWitness, StateGraph, TraceStep, VerifiedMachine,
};
pub use markov::{CostStats, MarkovSummary};

#[derive(Clone, Debug, Default, Serialize)]
pub struct ProofCertificate {
    pub requires_exhaustive: bool,
    pub types_checked: usize,
    pub functions_checked: usize,
    pub laws: Vec<VerifiedLaw>,
    pub decisions: Vec<VerifiedDecision>,
    pub machines: Vec<VerifiedMachine>,
    pub duration_us: u64,
}

impl ProofCertificate {
    pub fn has_formal_models(&self) -> bool {
        self.types_checked > 0
            || self.functions_checked > 0
            || !self.laws.is_empty()
            || !self.decisions.is_empty()
            || !self.machines.is_empty()
    }

    pub fn summary_line(&self) -> String {
        use crate::style::plural;
        let mut parts = Vec::new();
        if self.types_checked > 0 {
            parts.push(format!(
                "{} type{}",
                self.types_checked,
                plural(self.types_checked)
            ));
        }
        if self.functions_checked > 0 {
            let n = self.functions_checked;
            parts.push(format!("{n} function{}", plural(n)));
        }
        if !self.laws.is_empty() {
            let n = self.laws.len();
            parts.push(format!("{n} law{}", plural(n)));
        }
        if !self.decisions.is_empty() {
            let n = self.decisions.len();
            let total: usize = self.decisions.iter().map(|d| d.combinations_proved).sum();
            parts.push(format!(
                "{n} decision table{} ({total} partitions)",
                plural(n)
            ));
        }
        if !self.machines.is_empty() {
            let n = self.machines.len();
            let states: usize = self.machines.iter().map(|m| m.reachable_states).sum();
            parts.push(format!("{n} machine{} ({states} states)", plural(n)));
        }
        let bounded = self.laws.iter().filter(|l| !l.exhaustive).count()
            + self.decisions.iter().filter(|d| !d.exhaustive).count()
            + self.machines.iter().filter(|m| !m.exhaustive).count();
        if bounded > 0 {
            parts.push(format!("{bounded} bounded or sampled"));
        }
        let vacuous = self.laws.iter().filter(|l| l.vacuous).count();
        if vacuous > 0 {
            parts.push(format!("{vacuous} vacuous"));
        }
        if parts.is_empty() {
            "0 formal models".into()
        } else {
            let ms = self.duration_us as f64 / 1000.0;
            format!("{} in {ms:.1}ms", parts.join(" · "))
        }
    }
}

/// CLI overrides for `verify { ... }` bounds on `meta verify`.
#[derive(Clone, Copy, Debug, Default)]
pub struct VerifyOverrides {
    pub depth: Option<usize>,
    pub max_states: Option<usize>,
    pub threads: Option<usize>,
    pub crashes: Option<bool>,
    /// Work budget for the Markov analysis (transition relaxations).
    pub markov_work: Option<u64>,
    /// Keep the explored graph whatever its size, so two runs can be compared.
    pub keep_graph: bool,
}

/// Optional request to extract a concrete typed trace during `meta verify`.
#[derive(Clone, Debug, Default)]
pub struct TraceRequest {
    pub machine: Option<String>,
    pub goal: Option<String>,
}

/// Result of attempting to extract a trace during verification.
#[derive(Clone, Debug)]
pub enum TraceCapture {
    Captured(Box<TraceRecord>),
    Unavailable(String),
}

pub struct Verified {
    pub proof: ProofCertificate,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn verify_model(model: &SemanticModel, strict_reachability: bool) -> Verified {
    verify_model_with_overrides(model, strict_reachability, &VerifyOverrides::default())
}

pub fn verify_model_with_overrides(
    model: &SemanticModel,
    strict_reachability: bool,
    overrides: &VerifyOverrides,
) -> Verified {
    verify_model_with_trace(model, strict_reachability, overrides, None).0
}

pub fn verify_model_with_trace(
    model: &SemanticModel,
    strict_reachability: bool,
    overrides: &VerifyOverrides,
    trace_req: Option<&TraceRequest>,
) -> (Verified, Option<TraceCapture>) {
    let start = Instant::now();
    let mut diags = Vec::new();

    law::check_type_inhabitation(model, &mut diags);

    let mut verified_laws = Vec::new();
    for (req_id, l) in &model.laws {
        if let Some(vl) = law::verify_law(req_id.clone(), l, model, &mut diags) {
            verified_laws.push(vl);
        }
    }

    let mut verified_decisions = Vec::new();
    for (req_id, d) in &model.decisions {
        if let Some(vd) = decision::verify_decision(req_id.clone(), d, model, &mut diags) {
            verified_decisions.push(vd);
        }
    }

    let mut verified_machines = Vec::new();
    let mut captured: Option<TraceCapture> = None;
    let mut matched_target_machine = false;

    for (req_id, m) in &model.machines {
        let want_this = trace_req.is_some_and(|req| {
            req.machine
                .as_deref()
                .is_none_or(|target| target == m.name.name)
        });
        if want_this {
            matched_target_machine = true;
        }
        let goal_arg = if want_this && !matches!(captured, Some(TraceCapture::Captured(_))) {
            Some(trace_req.and_then(|r| r.goal.as_deref()))
        } else {
            None
        };
        let (vm_opt, cap_opt) = machine::verify_machine_with_trace(
            req_id.clone(),
            m,
            model,
            strict_reachability,
            overrides,
            goal_arg,
            &mut diags,
        );
        if let Some(vm) = vm_opt {
            verified_machines.push(vm);
        }
        if let Some(cap) = cap_opt {
            match (&captured, &cap) {
                (Some(TraceCapture::Captured(_)), _) => {}
                (_, TraceCapture::Captured(_)) => captured = Some(cap),
                (None, TraceCapture::Unavailable(_)) => captured = Some(cap),
                _ => {}
            }
        }
    }

    if let Some(req) = trace_req {
        if !matched_target_machine {
            captured = Some(TraceCapture::Unavailable(match &req.machine {
                Some(name) => format!("no `machine` named `{name}` found in spec"),
                None => "no `machine` found in spec".to_string(),
            }));
        }
    }

    // Every declaration must produce exactly one certificate or a blocking
    // diagnostic. In particular, a failed lookup must never erase a gate.
    if !diags.iter().any(Diagnostic::is_error) {
        if verified_laws.len() != model.laws.len()
            || verified_decisions.len() != model.decisions.len()
            || verified_machines.len() != model.machines.len()
        {
            diags.push(Diagnostic::error(
                "E0509",
                "incomplete verification certificate",
                crate::diag::Span::default(),
            ));
        } else if model.proof_exhaustive {
            let mut reject =
                |kind: &str, id: &crate::syntax::ast::Ident, reason: String, help: &str| {
                    diags.push(
                        Diagnostic::error(
                            "E0509",
                            format!(
                                "proof exhaustive: {kind} '{}' lacks a complete proof",
                                id.name
                            ),
                            id.span,
                        )
                        .note(reason)
                        .help(help),
                    );
                };
            for (law, (_, decl)) in verified_laws.iter().zip(&model.laws) {
                if !law.exhaustive || law.vacuous {
                    reject(
                        "law",
                        &decl.name,
                        law.verdict(),
                        "use finite domains and ensure the antecedent can hold",
                    );
                }
            }
            for d in &verified_decisions {
                if !d.exhaustive {
                    reject(
                        "decision",
                        &d.decl.name,
                        d.verdict(),
                        "use finite inputs or literal outputs over simple interval patterns",
                    );
                }
            }
            for m in &verified_machines {
                if !m.exhaustive {
                    reject(
                        "machine",
                        &m.decl.name,
                        m.verdict(),
                        "narrow action domains or raise the exploration bounds",
                    );
                }
            }
        }
    }
    let proof = ProofCertificate {
        requires_exhaustive: model.proof_exhaustive,
        types_checked: model.type_spans.len(),
        functions_checked: model.fns.len(),
        laws: verified_laws,
        decisions: verified_decisions,
        machines: verified_machines,
        duration_us: start.elapsed().as_micros() as u64,
    };

    (
        Verified {
            proof,
            diagnostics: diags,
        },
        captured,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sema::analyze;
    use crate::syntax::parse;

    fn run_verify(src: &str) -> (ProofCertificate, Vec<Diagnostic>) {
        let parsed = parse(src);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let analyzed = analyze(&parsed.file, None);
        if !analyzed.diagnostics.is_empty() {
            return (ProofCertificate::default(), analyzed.diagnostics);
        }
        let v = verify_model(&analyzed.model, true);
        (v.proof, v.diagnostics)
    }

    #[test]
    fn proves_escrow_state_machine_and_catches_invariant_bug() {
        let good = r#"
type Status = Pending | Funded | Released | Refunded
type Cents = Int where self >= 0 and self <= 1000

spec escrow {
  machine Escrow {
    state {
      status: Status,
      balance: Cents,
      deposited: Cents,
      disputed: Bool,
    }
    init {
      status: Pending,
      balance: 0,
      deposited: 0,
      disputed: false,
    }
    terminal {
      status in [Released, Refunded]
    }
    invariant Conservation {
      (status == Pending implies balance == 0 and deposited == 0) and
      (status == Funded implies balance == deposited and deposited > 0) and
      (status in [Released, Refunded] implies balance == 0)
    }
    invariant DisputeLock {
      not (disputed and status == Released)
    }
    action deposit(amount: Int where self in [100, 500]) {
      require status == Pending and amount > 0
      step {
        status = Funded
        balance = amount
        deposited = amount
      }
    }
    action dispute() {
      require status == Funded and not disputed
      step { disputed = true }
    }
    action resolve_refund() {
      require status == Funded and disputed
      step {
        status = Refunded
        balance = 0
        disputed = false
      }
    }
    action release() {
      require status == Funded and not disputed
      step {
        status = Released
        balance = 0
      }
    }
  }
}
"#;
        let (proof, diags) = run_verify(good);
        assert!(diags.is_empty(), "expected clean proof, got: {diags:?}");
        assert_eq!(proof.machines.len(), 1);
        assert!(proof.machines[0].reachable_states >= 7);
        assert_eq!(proof.machines[0].actions_reachable.len(), 4);

        // Now break `release()` so it ignores `not disputed`!
        let broken = good.replace(
            "require status == Funded and not disputed\n      step {\n        status = Released",
            "require status == Funded\n      step {\n        status = Released",
        );
        let (_, bad_diags) = run_verify(&broken);
        assert!(
            bad_diags
                .iter()
                .any(|d| d.code == "E0534" && d.message.contains("DisputeLock")),
            "expected E0534 DisputeLock violation, got: {bad_diags:?}"
        );
    }

    #[test]
    fn proves_decision_tables_and_catches_gaps_and_conflicts() {
        let non_exhaustive = r#"
type Role = Guest | Member | Admin
spec rbac {
  decision allow(r: Role, mfa: Bool) -> Bool {
    | r      | mfa   | -> | Bool  |
    | Guest  | _     | -> | false |
    | Member | _     | -> | true  |
    | Admin  | true  | -> | true  |
  }
}
"#;
        let (_, diags) = run_verify(non_exhaustive);
        assert!(
            diags
                .iter()
                .any(|d| d.code == "E0510"
                    && d.notes.iter().any(|n| n.contains("r: Admin, mfa: false"))),
            "expected E0510 missing (Admin, false), got: {diags:?}"
        );

        let conflicting = r#"
type Role = Guest | Admin
spec rbac {
  decision allow(r: Role, suspended: Bool) -> Bool {
    | r     | suspended | -> | Bool  |
    | _     | true      | -> | false |
    | Guest | false     | -> | false |
    | Admin | _         | -> | true  |
  }
}
"#;
        let (_, diags) = run_verify(conflicting);
        assert!(
            diags.iter().any(|d| d.code == "E0511"
                && d.notes
                    .iter()
                    .any(|n| n.contains("r: Admin, suspended: true"))),
            "expected E0511 conflict on (Admin, true), got: {diags:?}"
        );
    }

    #[test]
    fn catches_uninhabited_refinement_and_falsified_law() {
        let src = r#"
type Bad = Int where self > 100 and self < 50
fn double(x: Int) -> Int = x * 2
law AlwaysPositive {
  forall x in -5..=5: double(x) >= 0
}
spec t {
  file "README.md" exists
}
"#;
        let (_, diags) = run_verify(src);
        assert!(diags.iter().any(|d| d.code == "E0505"), "{diags:?}");
        assert!(diags.iter().any(|d| d.code == "E0506"), "{diags:?}");
    }

    fn codes(diags: &[Diagnostic]) -> Vec<&str> {
        diags.iter().map(|d| d.code).collect()
    }

    fn all_text(diags: &[Diagnostic]) -> String {
        diags
            .iter()
            .map(|d| format!("{} {}\n{}", d.code, d.message, d.notes.join("\n")))
            .collect::<Vec<_>>()
            .join("\n")
    }

    const COUNTER: &str = r#"
spec c {
  machine Counter {
    state { count: Int where self in 0..=3, done: Int where self in 0..=3 }
    init { count: 0, done: 0 }
    invariant NoLostUpdate { running(increment) == 0 implies count == done }
    action increment() {
      var tmp: Int = 0
      require done < 2
      step read { tmp = count }
      step write {
        count = tmp + 1
        done = done + 1
      }
    }
    verify { threads 2 }
  }
}
"#;

    #[test]
    fn interleaved_steps_expose_a_lost_update() {
        let (_, diags) = run_verify(COUNTER);
        let text = all_text(&diags);
        assert!(codes(&diags).contains(&"E0534"), "{text}");
        assert!(text.contains("NoLostUpdate"), "{text}");
        assert!(text.contains("2× increment() at write [tmp: 0]"), "{text}");
        assert!(text.contains("4 transition(s)"), "{text}");
    }

    #[test]
    fn one_thread_or_one_step_removes_the_race() {
        let (proof, diags) = run_verify(&COUNTER.replace("threads 2", "threads 1"));
        assert!(diags.is_empty(), "{}", all_text(&diags));
        let m = &proof.machines[0];
        assert_eq!(m.threads, Some(1));
        assert!(m.exhaustive);
        assert!(m.verdict().contains("(1 thread)"), "{}", m.verdict());

        let atomic = COUNTER
            .replace(
                "running(increment) == 0 implies count == done",
                "count == done",
            )
            .replace("      var tmp: Int = 0\n", "")
            .replace(
                "      step read { tmp = count }\n      step write {\n        count = tmp + 1",
                "      step {\n        count = count + 1",
            );
        let (proof, diags) = run_verify(&atomic);
        assert!(diags.is_empty(), "{}", all_text(&diags));
        assert_eq!(proof.machines[0].threads, None);
    }

    #[test]
    fn await_makes_the_section_critical() {
        let guarded = COUNTER.replace(
            "step read { tmp = count }",
            "step read {\n        await at(increment.write) == 0\n        tmp = count\n      }",
        );
        let (proof, diags) = run_verify(&guarded);
        assert!(diags.is_empty(), "{}", all_text(&diags));
        assert!(proof.machines[0].exhaustive);
    }

    #[test]
    fn crashes_between_steps_break_conservation() {
        let src = r#"
spec bank {
  machine Transfer {
    state { alice: Int where self in 0..=100, bob: Int where self in 0..=100 }
    init { alice: 100, bob: 0 }
    invariant Conservation { running(transfer) == 0 implies alice + bob == 100 }
    action transfer(amount: Int where self in [30, 50]) {
      require alice >= amount
      step debit { alice = alice - amount }
      step credit { bob = bob + amount }
    }
    verify { threads 1  crashes false }
  }
}
"#;
        let (_, diags) = run_verify(src);
        assert!(diags.is_empty(), "{}", all_text(&diags));
        let (_, diags) = run_verify(&src.replace("crashes false", "crashes true"));
        let text = all_text(&diags);
        assert!(codes(&diags).contains(&"E0534"), "{text}");
        assert!(
            text.contains("transfer(amount: 30) crashes before `credit`"),
            "{text}"
        );
    }

    #[test]
    fn threads_waiting_on_each_other_deadlock() {
        let src = r#"
type Owner = Nobody | P1 | P2
spec locks {
  machine Locks {
    state { a: Owner, b: Owner }
    init { a: Nobody, b: Nobody }
    action p1() {
      step take_a { await a == Nobody  a = P1 }
      step take_b { await b == Nobody  b = P1 }
      step done { a = Nobody  b = Nobody }
    }
    action p2() {
      step take_b { await b == Nobody  b = P2 }
      step take_a { await a == Nobody  a = P2 }
      step done { a = Nobody  b = Nobody }
    }
  }
}
"#;
        let (_, diags) = run_verify(src);
        let text = all_text(&diags);
        assert!(codes(&diags).contains(&"E0535"), "{text}");
        assert!(
            text.contains("p1() is blocked at `take_b` on `await b == Nobody`"),
            "{text}"
        );
        assert!(
            text.contains("p2() is blocked at `take_a` on `await a == Nobody`"),
            "{text}"
        );

        // One global lock order fixes it.
        let ordered = src.replace(
            "      step take_b { await b == Nobody  b = P2 }\n      step take_a { await a == Nobody  a = P2 }",
            "      step take_a { await a == Nobody  a = P2 }\n      step take_b { await b == Nobody  b = P2 }",
        );
        let (_, diags) = run_verify(&ordered);
        assert!(diags.is_empty(), "{}", all_text(&diags));
    }

    const QUEUE: &str = r#"
type Phase = Idle | Waiting | Served
spec q {
  machine Queue {
    state { phase: Phase }
    init { phase: Idle }
    property Answered { phase == Waiting leads_to phase == Served }
    fair action submit() {
      require phase == Idle
      step { phase = Waiting }
    }
    SERVE action serve() {
      require phase == Waiting
      step { phase = Served }
    }
    FAIL action fail() {
      require phase == Waiting
      step { phase = Idle }
    }
  }
}
"#;

    fn queue(serve: &str, fail: &str) -> String {
        QUEUE
            .replace("SERVE action", &format!("{serve} action"))
            .replace("FAIL action", &format!("{fail} action"))
            .replace("     action", "    action")
    }

    #[test]
    fn liveness_needs_fairness() {
        let (_, diags) = run_verify(&queue("", "fault"));
        let text = all_text(&diags);
        assert!(codes(&diags).contains(&"E0540"), "{text}");
        assert!(text.contains("then nothing happens forever"), "{text}");
        assert!(text.contains("(trigger)"), "{text}");
        assert!(
            diags[0]
                .help
                .iter()
                .any(|h| h.contains("`serve` could leave the loop but is not `fair`")),
            "{diags:?}"
        );
    }

    #[test]
    fn weak_fairness_is_defeated_by_an_intermittent_guard() {
        let (_, diags) = run_verify(&queue("fair", ""));
        let text = all_text(&diags);
        assert!(codes(&diags).contains(&"E0540"), "{text}");
        assert!(text.contains("2-step loop forever"), "{text}");
        assert!(
            diags[0].help.iter().any(|h| h.contains("only weakly fair")),
            "{diags:?}"
        );
    }

    #[test]
    fn strong_fairness_or_finite_faults_restore_liveness() {
        for (serve, fail) in [
            ("strong fair", ""),
            ("fair", "fault"),
            ("strong fair", "fault"),
        ] {
            let (proof, diags) = run_verify(&queue(serve, fail));
            assert!(diags.is_empty(), "{serve}/{fail}: {}", all_text(&diags));
            assert_eq!(
                proof.machines[0].liveness_proved,
                vec!["Answered".to_string()]
            );
            assert!(proof.machines[0].verdict().contains("1 liveness property"));
        }
    }

    #[test]
    fn eventually_always_and_always_eventually() {
        let src = queue("fair", "fault").replace(
            "property Answered { phase == Waiting leads_to phase == Served }",
            "property Settles { eventually always phase == Served }\n    property Progress { always eventually phase != Waiting }\n    property Starts { eventually phase == Waiting }",
        );
        let (proof, diags) = run_verify(&src);
        assert!(diags.is_empty(), "{}", all_text(&diags));
        assert_eq!(proof.machines[0].liveness_proved.len(), 3);

        // A loop that keeps leaving `Served` violates `eventually always`.
        let flapping = src.replace(
            "fault action fail() {\n      require phase == Waiting",
            "fair action fail() {\n      require phase == Served",
        );
        let (_, diags) = run_verify(&flapping);
        let text = all_text(&diags);
        assert!(text.contains("liveness property `Settles`"), "{text}");
    }

    #[test]
    fn reachability_goals_and_transition_rules() {
        let src = r#"
spec r {
  machine M {
    state { n: Int where self in 0..=3 }
    init { n: 0 }
    reachable Three { n == 3 }
    transition Grows { n > old.n }
    action inc() {
      require n < 3
      step { n = n + 1 }
    }
  }
}
"#;
        let (proof, diags) = run_verify(src);
        assert!(diags.is_empty(), "{}", all_text(&diags));
        let m = &proof.machines[0];
        assert_eq!(m.reachable_witnesses[0].steps, 3);
        assert_eq!(m.transitions_proved, vec!["Grows".to_string()]);

        let (_, diags) = run_verify(&src.replace("n == 3", "n == 4"));
        assert!(codes(&diags).contains(&"E0541"), "{}", all_text(&diags));

        let (_, diags) = run_verify(
            &src.replace("action inc() {", "action reset() {\n      require n == 3\n      step { n = 0 }\n    }\n    action inc() {"),
        );
        let text = all_text(&diags);
        assert!(codes(&diags).contains(&"E0538"), "{text}");
        assert!(text.contains("`Grows` broken by `reset`"), "{text}");
    }

    #[test]
    fn rejects_malformed_concurrency() {
        let bad_ensure = COUNTER.replace(
            "      step write {",
            "      ensure count >= 0\n      step write {",
        );
        let (_, diags) = run_verify(&bad_ensure);
        assert!(codes(&diags).contains(&"E0524"), "{}", all_text(&diags));

        let bad_label = COUNTER.replace("running(increment) == 0", "at(increment.wrte) == 0");
        let (_, diags) = run_verify(&bad_label);
        let text = all_text(&diags);
        assert!(codes(&diags).contains(&"E0526"), "{text}");
        assert!(
            diags
                .iter()
                .any(|d| d.help.iter().any(|h| h.contains("`write`"))),
            "{diags:?}"
        );

        let dup = COUNTER.replace(
            "invariant NoLostUpdate",
            "property NoLostUpdate { always count >= 0 }\n    invariant NoLostUpdate",
        );
        let (_, diags) = run_verify(&dup);
        assert!(codes(&diags).contains(&"E0525"), "{}", all_text(&diags));

        let one_step_local = r#"
spec x {
  machine M {
    state { n: Int where self in 0..=1 }
    init { n: 0 }
    action a() {
      var t: Int = 0
      step { n = 1 }
    }
  }
}
"#;
        let (_, diags) = run_verify(one_step_local);
        assert!(codes(&diags).contains(&"E0524"), "{}", all_text(&diags));
    }

    #[test]
    fn collection_builtins_model_sets_and_lists() {
        let src = r#"
type Node = N1 | N2
spec s {
  machine Members {
    state { members: Set<Node>, log: List<Node> }
    init { members: {}, log: [] }
    invariant Bounded { len(members) <= 2 and len(log) >= 0 }
    action join(n: Node) {
      require not contains(members, n)
      step {
        members = insert(members, n)
        log = append(log, n)
      }
    }
    action leave(n: Node) {
      require contains(members, n)
      step {
        members = remove(members, n)
        log = remove(log, n)
      }
    }
    action rename() {
      require len(log) == 2
      step { log = set_at(log, 0, N2) }
    }
  }
}
"#;
        let (proof, diags) = run_verify(src);
        assert!(diags.is_empty(), "{}", all_text(&diags));
        assert!(proof.machines[0].reachable_states > 4);
    }
}
