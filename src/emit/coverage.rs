//! What an exporter actually translated (`meta compile --coverage-out`).
//!
//! Every condition the target format is meant to carry is listed as
//! `emitted` or `skipped` (with the reason); conditions the format does not
//! carry by design are listed as `out_of_scope`, so nothing disappears
//! silently. A translation is complete when it has at least one required
//! condition and emitted all of them.

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Emitted,
    Skipped,
    OutOfScope,
}

#[derive(Clone, Debug, Serialize)]
pub struct Item {
    /// `machine`, `action`, `invariant`, `property`, `transition`, `reachable`,
    /// `law`, `preservation`, `function`, `decision`, `expect`, `scenario`.
    pub kind: &'static str,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    pub status: Status,
    /// What the item became: `module`, `operator`, `invariant`, `property`,
    /// `assume`, `obligation` or `definition`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artifact: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Counts towards completeness. Definitions are support: a condition that
    /// needs a missing definition is itself skipped.
    pub required: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Coverage {
    pub schema: u32,
    pub target: &'static str,
    pub spec: String,
    pub complete: bool,
    pub required: usize,
    pub emitted: usize,
    pub skipped: usize,
    pub out_of_scope: usize,
    pub items: Vec<Item>,
}

/// Collects items while an exporter runs.
#[derive(Default)]
pub(super) struct Recorder {
    items: Vec<Item>,
}

impl Recorder {
    pub fn emitted(
        &mut self,
        kind: &'static str,
        name: &str,
        machine: Option<&str>,
        artifact: &'static str,
    ) {
        self.push(kind, name, machine, Status::Emitted, Some(artifact), None);
    }

    pub fn skipped(&mut self, kind: &'static str, name: &str, machine: Option<&str>, why: &str) {
        self.push(kind, name, machine, Status::Skipped, None, Some(why));
    }

    pub fn out_of_scope(
        &mut self,
        kind: &'static str,
        name: &str,
        machine: Option<&str>,
        why: &str,
    ) {
        self.push(kind, name, machine, Status::OutOfScope, None, Some(why));
    }

    fn push(
        &mut self,
        kind: &'static str,
        name: &str,
        machine: Option<&str>,
        status: Status,
        artifact: Option<&'static str>,
        reason: Option<&str>,
    ) {
        let support = matches!(kind, "function" | "decision");
        self.items.push(Item {
            kind,
            name: name.to_string(),
            machine: machine.map(str::to_string),
            status,
            artifact,
            reason: reason.map(str::to_string),
            required: status != Status::OutOfScope && !support,
        });
    }

    pub fn finish(self, target: &'static str, spec: &str) -> Coverage {
        let count = |st: Status| self.items.iter().filter(|i| i.status == st).count();
        let required = self.items.iter().filter(|i| i.required).count();
        let missing = self
            .items
            .iter()
            .filter(|i| i.required && i.status != Status::Emitted)
            .count();
        Coverage {
            schema: 1,
            target,
            spec: spec.to_string(),
            complete: required > 0 && missing == 0,
            required,
            emitted: count(Status::Emitted),
            skipped: count(Status::Skipped),
            out_of_scope: count(Status::OutOfScope),
            items: self.items,
        }
    }
}

impl Coverage {
    /// Required conditions that were not emitted.
    pub fn missing(&self) -> impl Iterator<Item = &Item> {
        self.items
            .iter()
            .filter(|i| i.required && i.status != Status::Emitted)
    }

    /// One line for standard error.
    pub fn summary(&self) -> String {
        let req_emitted = self
            .items
            .iter()
            .filter(|i| i.required && i.status == Status::Emitted)
            .count();
        let mut s = format!(
            "{}: {req_emitted} of {} required condition{} translated",
            self.target,
            self.required,
            crate::style::plural(self.required)
        );
        let missing = self.required - req_emitted;
        if missing > 0 {
            s.push_str(&format!("; {missing} skipped"));
        }
        if self.out_of_scope > 0 {
            s.push_str(&format!(
                "; {} outside what {} expresses",
                self.out_of_scope, self.target
            ));
        }
        s
    }
}
