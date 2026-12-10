//! Formal verification engine for `meta-lang`: proves refinement type
//! inhabitation, algebraic laws, decision table completeness/consistency, and
//! bounded state-machine properties, producing a [`ProofCertificate`].

pub mod decision;
pub mod law;
pub mod machine;

use std::time::Instant;

use serde::Serialize;

use crate::diag::Diagnostic;
use crate::sema::check::SemanticModel;

pub use decision::{DecisionVector, VerifiedDecision};
pub use law::VerifiedLaw;
pub use machine::{ConformanceTrace, DiagramEdge, TraceStep, VerifiedMachine};

#[derive(Clone, Debug, Default, Serialize)]
pub struct ProofCertificate {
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
        if parts.is_empty() {
            "0 formal models".into()
        } else {
            let ms = self.duration_us as f64 / 1000.0;
            format!("{} in {ms:.1}ms", parts.join(" · "))
        }
    }
}

pub struct Verified {
    pub proof: ProofCertificate,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn verify_model(model: &SemanticModel, strict_reachability: bool) -> Verified {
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
    for (req_id, m) in &model.machines {
        if let Some(vm) =
            machine::verify_machine(req_id.clone(), m, model, strict_reachability, &mut diags)
        {
            verified_machines.push(vm);
        }
    }

    let proof = ProofCertificate {
        types_checked: model.type_spans.len(),
        functions_checked: model.fns.len(),
        laws: verified_laws,
        decisions: verified_decisions,
        machines: verified_machines,
        duration_us: start.elapsed().as_micros() as u64,
    };

    Verified {
        proof,
        diagnostics: diags,
    }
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
}
