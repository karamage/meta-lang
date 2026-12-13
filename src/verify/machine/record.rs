//! Typed trace recording (`meta-trace/v1`) and strict deterministic replay.
//!
//! Unlike `Val::to_json` (which projects values into ergonomic SUT JSON),
//! [`TypedVal`] preserves every `meta-lang` runtime type losslessly—including
//! 64-bit integer extremes, enum type names, `Option`, `Set`, and non-string
//! `Map` keys—so saved traces round-trip exactly and can be strictly replayed
//! in CI without trusting stored states.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt;

use serde::de::{self, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::sema::check::SemanticModel;
use crate::sema::eval::{satisfies_type, Val, THREADS_KEY};
use crate::syntax::ast::MachineDecl;

use super::sim::{setup_mc, state_diff, SetupError, SimStep};
use super::{fmt_state, inputs, safety, ArgList, EdgeKind, Explored, Mc, Mode, StateMap, Succ};

/// Schema identifier for saved `meta-lang` trace files.
pub const TRACE_SCHEMA_V1: &str = "meta-trace/v1";

/// Version of the exploration/simulation candidate generator recorded in traces.
pub const GENERATOR_VERSION: &str = "1";

/// Hard upper bound on serialized trace size accepted for replay (16 MiB).
pub const MAX_TRACE_BYTES: usize = 16 * 1024 * 1024;

/// Hard upper bound on step count accepted for replay.
pub const MAX_TRACE_STEPS: usize = 10_000;

/// Compute a deterministic SHA-256 digest of the main spec text and every
/// recursively included file actually loaded by `sema`, length-prefixed and
/// sorted by normalized relative path.
pub fn compute_spec_digest(
    spec_name: &str,
    spec_text: &str,
    included_files: &BTreeMap<String, String>,
) -> String {
    let mut hasher = Sha256::new();
    let feed = |h: &mut Sha256, path: &str, content: &str| {
        h.update((path.len() as u64).to_be_bytes());
        h.update(path.as_bytes());
        h.update((content.len() as u64).to_be_bytes());
        h.update(content.as_bytes());
    };
    feed(&mut hasher, spec_name, spec_text);
    for (path, content) in included_files {
        feed(&mut hasher, path, content);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(7 + digest.len() * 2);
    hex.push_str("sha256:");
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

/// Lossless, type-tagged JSON encoding of a `meta-lang` [`Val`].
///
/// 64-bit integers are stored as decimal strings to avoid precision loss in
/// JSON consumers; sets and maps are emitted in canonical sorted order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TypedVal {
    Int { value: String },
    Bool { value: bool },
    Str { value: String },
    Enum { ty: String, variant: String },
    Option { value: Option<Box<TypedVal>> },
    List { items: Vec<TypedVal> },
    Set { items: Vec<TypedVal> },
    Map { entries: Vec<(TypedVal, TypedVal)> },
    Record { fields: BTreeMap<String, TypedVal> },
    Range { lo: String, hi: String },
}

impl TypedVal {
    pub fn from_val(v: &Val) -> Self {
        match v {
            Val::Int(n) => TypedVal::Int {
                value: n.to_string(),
            },
            Val::Bool(b) => TypedVal::Bool { value: *b },
            Val::Str(s) => TypedVal::Str { value: s.clone() },
            Val::Enum { ty, variant } => TypedVal::Enum {
                ty: ty.clone(),
                variant: variant.clone(),
            },
            Val::Option(inner) => TypedVal::Option {
                value: inner.as_deref().map(|x| Box::new(Self::from_val(x))),
            },
            Val::List(xs) => TypedVal::List {
                items: xs.iter().map(Self::from_val).collect(),
            },
            Val::Set(xs) => TypedVal::Set {
                items: xs.iter().map(Self::from_val).collect(),
            },
            Val::Map(entries) => TypedVal::Map {
                entries: entries
                    .iter()
                    .map(|(k, v)| (Self::from_val(k), Self::from_val(v)))
                    .collect(),
            },
            Val::Record(fields) => TypedVal::Record {
                fields: fields
                    .iter()
                    .map(|(k, v)| (k.clone(), Self::from_val(v)))
                    .collect(),
            },
            Val::Range { lo, hi } => TypedVal::Range {
                lo: lo.to_string(),
                hi: hi.to_string(),
            },
        }
    }

    pub fn to_val(&self) -> Result<Val, String> {
        match self {
            TypedVal::Int { value } => value
                .parse::<i64>()
                .map(Val::Int)
                .map_err(|_| format!("invalid 64-bit integer `{value}`")),
            TypedVal::Bool { value } => Ok(Val::Bool(*value)),
            TypedVal::Str { value } => Ok(Val::Str(value.clone())),
            TypedVal::Enum { ty, variant } => Ok(Val::Enum {
                ty: ty.clone(),
                variant: variant.clone(),
            }),
            TypedVal::Option { value } => match value {
                None => Ok(Val::Option(None)),
                Some(inner) => Ok(Val::Option(Some(Box::new(inner.to_val()?)))),
            },
            TypedVal::List { items } => {
                Ok(Val::List(items.iter().map(Self::to_val).collect::<Result<
                    Vec<_>,
                    _,
                >>(
                )?))
            }
            TypedVal::Set { items } => {
                let mut set = BTreeSet::new();
                for item in items {
                    let v = item.to_val()?;
                    if !set.insert(v) {
                        return Err("duplicate element in typed Set".into());
                    }
                }
                Ok(Val::Set(set))
            }
            TypedVal::Map { entries } => {
                let mut map = BTreeMap::new();
                for (k, v) in entries {
                    let kv = k.to_val()?;
                    let vv = v.to_val()?;
                    if map.insert(kv, vv).is_some() {
                        return Err("duplicate key in typed Map".into());
                    }
                }
                Ok(Val::Map(map))
            }
            TypedVal::Record { fields } => {
                let mut map = BTreeMap::new();
                for (k, v) in fields {
                    map.insert(k.clone(), v.to_val()?);
                }
                Ok(Val::Record(map))
            }
            TypedVal::Range { lo, hi } => {
                let lo_n = lo
                    .parse::<i64>()
                    .map_err(|_| format!("invalid range lower bound `{lo}`"))?;
                let hi_n = hi
                    .parse::<i64>()
                    .map_err(|_| format!("invalid range upper bound `{hi}`"))?;
                Ok(Val::Range { lo: lo_n, hi: hi_n })
            }
        }
    }
}

pub fn state_to_typed(state: &StateMap) -> BTreeMap<String, TypedVal> {
    state
        .iter()
        .filter(|(k, _)| k.as_str() != THREADS_KEY)
        .map(|(k, v)| (k.clone(), TypedVal::from_val(v)))
        .collect()
}

pub fn typed_to_state(map: &BTreeMap<String, TypedVal>) -> Result<StateMap, String> {
    let mut out = BTreeMap::new();
    for (k, v) in map {
        out.insert(k.clone(), v.to_val()?);
    }
    Ok(out)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NamedTypedVal {
    pub name: String,
    pub value: TypedVal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RecordedStepKind {
    Atomic,
    Start,
    Step { pc: usize },
    Crash { pc: usize },
    NodeCrash,
}

impl From<EdgeKind> for RecordedStepKind {
    fn from(k: EdgeKind) -> Self {
        match k {
            EdgeKind::Atomic => RecordedStepKind::Atomic,
            EdgeKind::Start => RecordedStepKind::Start,
            EdgeKind::Step(pc) => RecordedStepKind::Step { pc },
            EdgeKind::Crash(pc) => RecordedStepKind::Crash { pc },
            EdgeKind::NodeCrash => RecordedStepKind::NodeCrash,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedStep {
    #[serde(flatten)]
    pub kind: RecordedStepKind,
    pub action: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<NamedTypedVal>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<NamedTypedVal>,
    /// Post-state after this step. Omitted if the transition failed before
    /// producing a successor state (e.g. evaluation error in `require` or `step`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<BTreeMap<String, TypedVal>>,
    /// Human-readable label (informational only; replay never matches on this).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_states: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threads: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crashes: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortest: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bounds: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum TraceOutcome {
    Completed,
    GoalReached {
        goal: String,
    },
    Violation {
        code: String,
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        span: Option<(usize, usize)>,
    },
    EvalError {
        code: String,
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        span: Option<(usize, usize)>,
    },
}

impl TraceOutcome {
    pub fn is_violation(&self) -> bool {
        matches!(self, TraceOutcome::Violation { .. })
    }

    pub fn is_eval_error(&self) -> bool {
        matches!(self, TraceOutcome::EvalError { .. })
    }

    pub fn matches_expected(&self, expected: &TraceOutcome) -> bool {
        match (self, expected) {
            (TraceOutcome::Completed, TraceOutcome::Completed) => true,
            (TraceOutcome::GoalReached { goal: a }, TraceOutcome::GoalReached { goal: b }) => {
                a == b
            }
            (
                TraceOutcome::Violation {
                    code: c1,
                    target: t1,
                    ..
                },
                TraceOutcome::Violation {
                    code: c2,
                    target: t2,
                    ..
                },
            ) => c1 == c2 && (t1.is_none() || t2.is_none() || t1 == t2),
            (
                TraceOutcome::EvalError {
                    code: c1,
                    target: t1,
                    ..
                },
                TraceOutcome::EvalError {
                    code: c2,
                    target: t2,
                    ..
                },
            ) => c1 == c2 && (t1.is_none() || t2.is_none() || t1 == t2),
            _ => false,
        }
    }
}

/// Complete, self-describing typed trace artifact (`meta-trace/v1`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceRecord {
    pub schema: String,
    pub source: String,
    pub machine: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub req_id: Option<String>,
    pub spec_digest: String,
    pub tool_version: String,
    pub generator_version: String,
    #[serde(default)]
    pub options: TraceOptions,
    pub initial: BTreeMap<String, TypedVal>,
    pub steps: Vec<RecordedStep>,
    pub outcome: TraceOutcome,
}

impl TraceRecord {
    pub fn with_spec_digest(mut self, digest: String) -> Self {
        self.spec_digest = digest;
        self
    }

    pub fn to_json_pretty(&self) -> String {
        serde_json::to_string_pretty(self).expect("TraceRecord serializes") + "\n"
    }
}

/// Parse a `meta-trace/v1` JSON document while rejecting oversized inputs,
/// duplicate JSON object keys, unknown schema versions, and malformed fields.
pub fn parse_trace_record(raw: &str) -> Result<TraceRecord, String> {
    if raw.len() > MAX_TRACE_BYTES {
        return Err(format!(
            "trace file exceeds maximum allowed size ({} > {} bytes)",
            raw.len(),
            MAX_TRACE_BYTES
        ));
    }
    check_no_duplicate_json_keys(raw)?;
    let rec: TraceRecord =
        serde_json::from_str(raw).map_err(|e| format!("invalid trace JSON: {e}"))?;
    if rec.schema != TRACE_SCHEMA_V1 {
        return Err(format!(
            "unsupported trace schema `{}` (expected `{TRACE_SCHEMA_V1}`)",
            rec.schema
        ));
    }
    if rec.steps.len() > MAX_TRACE_STEPS {
        return Err(format!(
            "trace has {} steps, exceeding maximum allowed ({MAX_TRACE_STEPS})",
            rec.steps.len()
        ));
    }
    Ok(rec)
}

/// Pure recursive serde visitor that rejects duplicate keys anywhere in a JSON document.
fn check_no_duplicate_json_keys(raw: &str) -> Result<(), String> {
    struct NoDup;
    impl<'de> Deserialize<'de> for NoDup {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct V;
            impl<'de> Visitor<'de> for V {
                type Value = NoDup;
                fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    f.write_str("any valid JSON value without duplicate object keys")
                }
                fn visit_bool<E>(self, _: bool) -> Result<NoDup, E> {
                    Ok(NoDup)
                }
                fn visit_i64<E>(self, _: i64) -> Result<NoDup, E> {
                    Ok(NoDup)
                }
                fn visit_u64<E>(self, _: u64) -> Result<NoDup, E> {
                    Ok(NoDup)
                }
                fn visit_f64<E>(self, _: f64) -> Result<NoDup, E> {
                    Ok(NoDup)
                }
                fn visit_str<E>(self, _: &str) -> Result<NoDup, E> {
                    Ok(NoDup)
                }
                fn visit_unit<E>(self) -> Result<NoDup, E> {
                    Ok(NoDup)
                }
                fn visit_none<E>(self) -> Result<NoDup, E> {
                    Ok(NoDup)
                }
                fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<NoDup, A::Error> {
                    while seq.next_element::<NoDup>()?.is_some() {}
                    Ok(NoDup)
                }
                fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<NoDup, A::Error> {
                    let mut seen = HashSet::new();
                    while let Some(k) = map.next_key::<String>()? {
                        if !seen.insert(k.clone()) {
                            return Err(de::Error::custom(format!("duplicate JSON key `{k}`")));
                        }
                        let _: NoDup = map.next_value()?;
                    }
                    Ok(NoDup)
                }
            }
            d.deserialize_any(V)
        }
    }
    serde_json::from_str::<NoDup>(raw)
        .map(|_| ())
        .map_err(|e| format!("invalid trace JSON: {e}"))
}

/// Build a [`TraceRecord`] from a BFS exploration path `0 -> ... -> sid`,
/// optionally followed by one failing/final step that was not inserted into the graph.
pub(super) fn build_bfs_trace_record(
    mc: &Mc<'_>,
    ex: &Explored,
    sid: usize,
    extra: Option<(usize, &ArgList, &ArgList, EdgeKind, Option<&StateMap>)>,
    req_id: Option<String>,
    options: TraceOptions,
    outcome: TraceOutcome,
) -> Result<TraceRecord, String> {
    if mc.symmetry.is_active() {
        return Err(format!(
            "machine `{}` uses symmetry reduction; concrete trace extraction is not supported yet for symmetry-reduced graphs",
            mc.mac.name.name
        ));
    }
    let chain = super::path_to(sid, &ex.parents);
    let mut steps = Vec::with_capacity(chain.len() + usize::from(extra.is_some()));
    for (from, ei) in chain {
        let e = &ex.adj[from][ei];
        let act_name = if e.kind == EdgeKind::NodeCrash {
            "node_crash".to_string()
        } else {
            mc.mac.actions[e.act].name.name.clone()
        };
        steps.push(RecordedStep {
            kind: e.kind.into(),
            action: act_name,
            args: e
                .args
                .iter()
                .map(|(k, v)| NamedTypedVal {
                    name: k.clone(),
                    value: TypedVal::from_val(v),
                })
                .collect(),
            choices: e
                .choices
                .iter()
                .map(|(k, v)| NamedTypedVal {
                    name: k.clone(),
                    value: TypedVal::from_val(v),
                })
                .collect(),
            state: Some(state_to_typed(&ex.states[e.to])),
            label: Some(mc.edge_label(e.act, &e.args, &e.choices, e.kind)),
        });
    }
    if let Some((act, args, choices, kind, next)) = extra {
        let act_name = if kind == EdgeKind::NodeCrash {
            "node_crash".to_string()
        } else {
            mc.mac.actions[act].name.name.clone()
        };
        steps.push(RecordedStep {
            kind: kind.into(),
            action: act_name,
            args: args
                .iter()
                .map(|(k, v)| NamedTypedVal {
                    name: k.clone(),
                    value: TypedVal::from_val(v),
                })
                .collect(),
            choices: choices
                .iter()
                .map(|(k, v)| NamedTypedVal {
                    name: k.clone(),
                    value: TypedVal::from_val(v),
                })
                .collect(),
            state: next.map(state_to_typed),
            label: Some(mc.edge_label(act, args, choices, kind)),
        });
    }
    Ok(TraceRecord {
        schema: TRACE_SCHEMA_V1.to_string(),
        source: "verify".to_string(),
        machine: mc.mac.name.name.clone(),
        req_id,
        spec_digest: String::new(),
        tool_version: env!("CARGO_PKG_VERSION").to_string(),
        generator_version: GENERATOR_VERSION.to_string(),
        options,
        initial: state_to_typed(&ex.states[0]),
        steps,
        outcome,
    })
}

/// Build a step-0 [`TraceRecord`] for an initial-state violation or evaluation error.
pub(super) fn build_init_failure_record(
    mac: &MachineDecl,
    init_state: &StateMap,
    req_id: Option<String>,
    source: &str,
    options: TraceOptions,
    outcome: TraceOutcome,
) -> TraceRecord {
    TraceRecord {
        schema: TRACE_SCHEMA_V1.to_string(),
        source: source.to_string(),
        machine: mac.name.name.clone(),
        req_id,
        spec_digest: String::new(),
        tool_version: env!("CARGO_PKG_VERSION").to_string(),
        generator_version: GENERATOR_VERSION.to_string(),
        options,
        initial: state_to_typed(init_state),
        steps: Vec::new(),
        outcome,
    }
}

/// Result of strictly replaying a [`TraceRecord`] against a specification.
#[derive(Clone, Debug, Serialize)]
pub struct ReplayReport {
    pub machine: String,
    pub matched: bool,
    pub outcome: TraceOutcome,
    pub expected_outcome: TraceOutcome,
    pub steps_replayed: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mismatch: Option<String>,
    pub init: String,
    pub steps: Vec<SimStep>,
}

impl ReplayReport {
    /// Exit code contract:
    /// - 0: replay matched AND outcome is `Completed` or `GoalReached`
    /// - 1: replay did not match, OR replay faithfully reproduced a `Violation`
    /// - 2: evaluation error occurred during replay
    pub fn exit_code(&self) -> u8 {
        if self.outcome.is_eval_error() {
            2
        } else if self.matched && !self.outcome.is_violation() {
            0
        } else {
            1
        }
    }
}

/// Strict error before replay execution can proceed (exit code 2).
#[derive(Clone, Debug)]
pub struct ReplayError(pub String);

impl fmt::Display for ReplayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Strictly replay `record` against `mac` and `model`.
///
/// Re-evaluates from `init` without trusting recorded states: checks spec digest,
/// machine identity, step kind/arguments/choices, unique successor determination,
/// state equality at every step, safety obligations, and final outcome parity.
pub fn replay_trace_record(
    record: &TraceRecord,
    mac: &MachineDecl,
    req_id: Option<&str>,
    model: &SemanticModel,
    expected_spec_digest: &str,
) -> Result<ReplayReport, ReplayError> {
    if record.schema != TRACE_SCHEMA_V1 {
        return Err(ReplayError(format!(
            "unsupported trace schema `{}` (expected `{TRACE_SCHEMA_V1}`)",
            record.schema
        )));
    }
    if !record.spec_digest.is_empty() && record.spec_digest != expected_spec_digest {
        return Err(ReplayError(format!(
            "spec digest mismatch: trace was recorded for `{}`, current spec is `{expected_spec_digest}`",
            record.spec_digest
        )));
    }
    if record.machine != mac.name.name {
        return Err(ReplayError(format!(
            "trace targets machine `{}`, but replaying against `{}`",
            record.machine, mac.name.name
        )));
    }
    if let (Some(rec_req), Some(cur_req)) = (record.req_id.as_deref(), req_id) {
        if rec_req != cur_req {
            return Err(ReplayError(format!(
                "trace belongs to requirement `{rec_req}`, but current machine belongs to `{cur_req}`"
            )));
        }
    }

    let expected_init = typed_to_state(&record.initial)
        .map_err(|e| ReplayError(format!("invalid `initial` state in trace: {e}")))?;

    let (mc, init_state) = match setup_mc(mac, model) {
        Ok(pair) => pair,
        Err(SetupError::InitFailure(sf)) => {
            let actual = safety_failure_to_outcome(&sf);
            let matched = record.steps.is_empty() && actual.matches_expected(&record.outcome);
            let mismatch = (!matched).then(|| {
                format!(
                    "init failed with {:?}, expected {:?}",
                    actual, record.outcome
                )
            });
            return Ok(ReplayReport {
                machine: mac.name.name.clone(),
                matched,
                outcome: actual,
                expected_outcome: record.outcome.clone(),
                steps_replayed: 0,
                mismatch,
                init: "{ <init failed> }".into(),
                steps: Vec::new(),
            });
        }
        Err(SetupError::Error(msg)) => return Err(ReplayError(msg)),
    };

    // Validate recorded initial field types and exact state equality.
    for (fname, fty) in &mc.fields {
        let Some(fv) = expected_init.get(fname) else {
            return Err(ReplayError(format!(
                "recorded `initial` state is missing field `{fname}`"
            )));
        };
        match satisfies_type(fv, fty, model) {
            Ok(true) => {}
            Ok(false) => {
                return Err(ReplayError(format!(
                    "recorded `initial` field `{fname} = {}` violates type `{}`",
                    fv.display(),
                    fty.display()
                )));
            }
            Err(e) => return Err(ReplayError(e.message)),
        }
    }
    if expected_init.len() != mc.fields.len() {
        return Err(ReplayError(format!(
            "recorded `initial` state has {} field(s), expected {}",
            expected_init.len(),
            mc.fields.len()
        )));
    }

    let init_globals = super::globals_of(&init_state);
    let init_str = fmt_state(&init_state);
    if init_globals != expected_init {
        return Ok(ReplayReport {
            machine: mac.name.name.clone(),
            matched: false,
            outcome: TraceOutcome::Completed,
            expected_outcome: record.outcome.clone(),
            steps_replayed: 0,
            mismatch: Some(format!(
                "initial state mismatch: model produced {}, trace recorded {}",
                fmt_state(&init_globals),
                fmt_state(&expected_init)
            )),
            init: init_str,
            steps: Vec::new(),
        });
    }

    // Check step-0 safety obligations.
    if let Err(sf) = safety::check_init_safety(&mc, &init_state) {
        let actual = safety_failure_to_outcome(&sf);
        let matched = record.steps.is_empty() && actual.matches_expected(&record.outcome);
        let mismatch = (!matched).then(|| {
            format!(
                "initial safety check produced {:?}, expected {:?}",
                actual, record.outcome
            )
        });
        return Ok(ReplayReport {
            machine: mac.name.name.clone(),
            matched,
            outcome: actual,
            expected_outcome: record.outcome.clone(),
            steps_replayed: 0,
            mismatch,
            init: init_str,
            steps: Vec::new(),
        });
    }

    let mut cur = init_state;
    let mut rendered_steps = Vec::with_capacity(record.steps.len());

    for (idx, step) in record.steps.iter().enumerate() {
        let step_no = idx + 1;
        let args = decode_named_vals(&step.args, &format!("step {step_no} args"))?;
        let choices = decode_named_vals(&step.choices, &format!("step {step_no} choices"))?;
        let expected_post = step
            .state
            .as_ref()
            .map(typed_to_state)
            .transpose()
            .map_err(|e| ReplayError(format!("invalid state in step {step_no}: {e}")))?;

        let chosen_res = replay_single_step(
            &mc,
            &cur,
            &StepReplayInput {
                kind: step.kind,
                action: &step.action,
                args: &args,
                choices: &choices,
                expected_post: expected_post.as_ref(),
                step_no,
            },
        );

        let chosen = match chosen_res {
            Ok(succ) => succ,
            Err(StepReplayFail::EvalError(code, msg, target, span)) => {
                let actual = TraceOutcome::EvalError {
                    code,
                    message: msg,
                    target,
                    span,
                };
                let is_last = step_no == record.steps.len();
                let matched =
                    is_last && step.state.is_none() && actual.matches_expected(&record.outcome);
                let mismatch = (!matched).then(|| {
                    format!(
                        "step {step_no} failed evaluation with {:?}, expected {:?}",
                        actual, record.outcome
                    )
                });
                return Ok(ReplayReport {
                    machine: mac.name.name.clone(),
                    matched,
                    outcome: actual,
                    expected_outcome: record.outcome.clone(),
                    steps_replayed: rendered_steps.len(),
                    mismatch,
                    init: init_str,
                    steps: rendered_steps,
                });
            }
            Err(StepReplayFail::FormatError(msg)) => return Err(ReplayError(msg)),
            Err(StepReplayFail::Mismatch(msg)) => {
                return Ok(ReplayReport {
                    machine: mac.name.name.clone(),
                    matched: false,
                    outcome: TraceOutcome::Completed,
                    expected_outcome: record.outcome.clone(),
                    steps_replayed: rendered_steps.len(),
                    mismatch: Some(msg),
                    init: init_str,
                    steps: rendered_steps,
                });
            }
        };

        let label = mc.edge_label(chosen.act, &chosen.args, &chosen.choices, chosen.kind);
        let diff = state_diff(&cur, &chosen.next);
        rendered_steps.push(SimStep {
            action: label,
            state: fmt_state(&chosen.next),
            diff,
        });

        let actual_globals = super::globals_of(&chosen.next);
        if let Some(exp) = &expected_post {
            if &actual_globals != exp {
                return Ok(ReplayReport {
                    machine: mac.name.name.clone(),
                    matched: false,
                    outcome: TraceOutcome::Completed,
                    expected_outcome: record.outcome.clone(),
                    steps_replayed: rendered_steps.len(),
                    mismatch: Some(format!(
                        "state mismatch at step {step_no}: model produced {}, trace recorded {}",
                        fmt_state(&actual_globals),
                        fmt_state(exp)
                    )),
                    init: init_str,
                    steps: rendered_steps,
                });
            }
        } else {
            return Ok(ReplayReport {
                machine: mac.name.name.clone(),
                matched: false,
                outcome: TraceOutcome::Completed,
                expected_outcome: record.outcome.clone(),
                steps_replayed: rendered_steps.len(),
                mismatch: Some(format!(
                    "step {step_no} omitted recorded post-state, but transition succeeded"
                )),
                init: init_str,
                steps: rendered_steps,
            });
        }

        if let Err(sf) = safety::check_step_safety(&mc, &cur, &chosen, step_no) {
            let actual = safety_failure_to_outcome(&sf);
            let is_last = step_no == record.steps.len();
            let matched = is_last && actual.matches_expected(&record.outcome);
            let mismatch = (!matched).then(|| {
                format!(
                    "step {step_no} produced {:?}, expected {:?} at step {}",
                    actual,
                    record.outcome,
                    record.steps.len()
                )
            });
            return Ok(ReplayReport {
                machine: mac.name.name.clone(),
                matched,
                outcome: actual,
                expected_outcome: record.outcome.clone(),
                steps_replayed: rendered_steps.len(),
                mismatch,
                init: init_str,
                steps: rendered_steps,
            });
        }

        cur = chosen.next;
    }

    // All steps succeeded without safety violations. Check final outcome!
    let (actual_outcome, mismatch) = match &record.outcome {
        TraceOutcome::GoalReached { goal } => {
            let Some(gdecl) = mac.reachables.iter().find(|g| g.name.name == *goal) else {
                return Err(ReplayError(format!(
                    "trace expects reachable goal `{goal}`, which is not declared on machine `{}`",
                    mac.name.name
                )));
            };
            match mc.eval_pred_in(&gdecl.expr, &cur) {
                Ok(true) => (TraceOutcome::GoalReached { goal: goal.clone() }, None),
                Ok(false) => (
                    TraceOutcome::Completed,
                    Some(format!(
                        "reachable goal `{goal}` does not hold in final state {}",
                        fmt_state(&cur)
                    )),
                ),
                Err(e) => (
                    TraceOutcome::EvalError {
                        code: "E0541".into(),
                        message: e,
                        target: Some(goal.clone()),
                        span: Some((gdecl.expr.span().start, gdecl.expr.span().end)),
                    },
                    Some(format!("evaluating goal `{goal}` failed")),
                ),
            }
        }
        TraceOutcome::Completed => (TraceOutcome::Completed, None),
        TraceOutcome::Violation { code, .. } if code == "E0535" => {
            // Re-verify deadlock at the final state!
            let is_term = safety::eval_terminal(&mc, &cur)
                .map_err(|sf| ReplayError(sf.message().to_string()))?;
            let (succs, _) = mc
                .successors(&cur, Mode::Interleaved)
                .map_err(|(e, _, _, _)| ReplayError(e.msg))?;
            let has_progress = succs.iter().any(|s| !s.kind.is_crash());
            if !has_progress && !is_term {
                (record.outcome.clone(), None)
            } else {
                (
                    TraceOutcome::Completed,
                    Some(format!(
                        "expected deadlock E0535 in final state {}, but state is not deadlocked",
                        fmt_state(&cur)
                    )),
                )
            }
        }
        expected => (
            TraceOutcome::Completed,
            Some(format!(
                "replay completed cleanly after {} step(s), but trace recorded {:?}",
                rendered_steps.len(),
                expected
            )),
        ),
    };

    let matched = mismatch.is_none() && actual_outcome.matches_expected(&record.outcome);
    Ok(ReplayReport {
        machine: mac.name.name.clone(),
        matched,
        outcome: actual_outcome,
        expected_outcome: record.outcome.clone(),
        steps_replayed: rendered_steps.len(),
        mismatch,
        init: init_str,
        steps: rendered_steps,
    })
}

enum StepReplayFail {
    FormatError(String),
    Mismatch(String),
    EvalError(String, String, Option<String>, Option<(usize, usize)>),
}

struct StepReplayInput<'a> {
    kind: RecordedStepKind,
    action: &'a str,
    args: &'a ArgList,
    choices: &'a ArgList,
    expected_post: Option<&'a StateMap>,
    step_no: usize,
}

fn replay_single_step(
    mc: &Mc<'_>,
    cur: &StateMap,
    input: &StepReplayInput<'_>,
) -> Result<Succ, StepReplayFail> {
    let StepReplayInput {
        kind,
        action,
        args,
        choices,
        expected_post,
        step_no,
    } = *input;
    match kind {
        RecordedStepKind::Atomic => {
            let Some(&act_idx) = mc.act_index.get(action) else {
                return Err(StepReplayFail::FormatError(format!(
                    "step {step_no}: unknown action `{action}` in machine `{}`",
                    mc.mac.name.name
                )));
            };
            let decl = &mc.mac.actions[act_idx];
            if decl.is_multi_step() {
                return Err(StepReplayFail::FormatError(format!(
                    "step {step_no}: `{action}` is multi-step, cannot replay as `atomic`"
                )));
            }
            match inputs::execute_explicit_call_vals(
                mc,
                cur,
                act_idx,
                args,
                choices,
                Mode::Interleaved,
            ) {
                Ok(inputs::ExplicitCallResult::Enabled(mut succs)) => {
                    if decl.steps.is_empty() && succs.len() > 1 {
                        // Relational `ensure`-only action: disambiguate using recorded post-state.
                        if let Some(exp) = expected_post {
                            succs.retain(|s| &super::globals_of(&s.next) == exp);
                        }
                    }
                    if succs.len() == 1 {
                        Ok(succs.remove(0))
                    } else if succs.is_empty() {
                        Err(StepReplayFail::Mismatch(format!(
                            "step {step_no} (`{action}`): no matching branch for recorded choices/state"
                        )))
                    } else {
                        Err(StepReplayFail::Mismatch(format!(
                            "step {step_no} (`{action}`): ambiguous transition ({} matching branches)",
                            succs.len()
                        )))
                    }
                }
                Ok(inputs::ExplicitCallResult::Blocked(why)) => {
                    Err(StepReplayFail::Mismatch(format!("step {step_no}: {why}")))
                }
                Ok(inputs::ExplicitCallResult::InvalidCall(msg)) => Err(
                    StepReplayFail::FormatError(format!("step {step_no}: {msg}")),
                ),
                Err(e) => Err(StepReplayFail::EvalError(
                    e.code.into(),
                    e.msg,
                    Some(action.to_string()),
                    (e.span.start != 0 || e.span.end != 0).then_some((e.span.start, e.span.end)),
                )),
            }
        }
        RecordedStepKind::Start => {
            let Some(&act_idx) = mc.act_index.get(action) else {
                return Err(StepReplayFail::FormatError(format!(
                    "step {step_no}: unknown action `{action}`"
                )));
            };
            match inputs::execute_explicit_call_vals(
                mc,
                cur,
                act_idx,
                args,
                choices,
                Mode::Interleaved,
            ) {
                Ok(inputs::ExplicitCallResult::Enabled(mut succs)) => {
                    succs.retain(|s| s.kind == EdgeKind::Start);
                    if succs.len() == 1 {
                        Ok(succs.remove(0))
                    } else {
                        Err(StepReplayFail::Mismatch(format!(
                            "step {step_no} (`{action}` start): expected unique branch, got {}",
                            succs.len()
                        )))
                    }
                }
                Ok(inputs::ExplicitCallResult::Blocked(why)) => {
                    Err(StepReplayFail::Mismatch(format!("step {step_no}: {why}")))
                }
                Ok(inputs::ExplicitCallResult::InvalidCall(msg)) => Err(
                    StepReplayFail::FormatError(format!("step {step_no}: {msg}")),
                ),
                Err(e) => Err(StepReplayFail::EvalError(
                    e.code.into(),
                    e.msg,
                    Some(action.to_string()),
                    (e.span.start != 0 || e.span.end != 0).then_some((e.span.start, e.span.end)),
                )),
            }
        }
        RecordedStepKind::Step { .. }
        | RecordedStepKind::Crash { .. }
        | RecordedStepKind::NodeCrash => {
            // Concurrent thread step/crash or node crash: match exact (kind, action, args, choices)
            // from the model's enabled transitions in `cur`, requiring uniqueness.
            let target_kind = match kind {
                RecordedStepKind::Step { pc } => EdgeKind::Step(pc),
                RecordedStepKind::Crash { pc } => EdgeKind::Crash(pc),
                RecordedStepKind::NodeCrash => EdgeKind::NodeCrash,
                _ => unreachable!(),
            };
            let (succs, _) = mc
                .successors(cur, Mode::Interleaved)
                .map_err(|(e, _, _, _)| {
                    StepReplayFail::EvalError(
                        e.code.into(),
                        e.msg,
                        Some(action.to_string()),
                        (e.span.start != 0 || e.span.end != 0)
                            .then_some((e.span.start, e.span.end)),
                    )
                })?;
            let mut matching: Vec<Succ> = succs
                .into_iter()
                .filter(|s| {
                    if s.kind != target_kind {
                        return false;
                    }
                    if target_kind == EdgeKind::NodeCrash {
                        return true;
                    }
                    mc.mac.actions[s.act].name.name == action
                        && s.args == *args
                        && s.choices == *choices
                })
                .collect();
            if matching.len() > 1 {
                if let Some(exp) = expected_post {
                    matching.retain(|s| &super::globals_of(&s.next) == exp);
                }
            }
            if matching.len() == 1 {
                Ok(matching.remove(0))
            } else if matching.is_empty() {
                Err(StepReplayFail::Mismatch(format!(
                    "step {step_no} (`{action}` {:?}): no enabled transition matches recorded step",
                    kind
                )))
            } else {
                Err(StepReplayFail::Mismatch(format!(
                    "step {step_no} (`{action}` {:?}): ambiguous transition ({} matching threads/branches)",
                    kind,
                    matching.len()
                )))
            }
        }
    }
}

fn decode_named_vals(items: &[NamedTypedVal], ctx: &str) -> Result<ArgList, ReplayError> {
    let mut out = Vec::with_capacity(items.len());
    let mut seen = HashSet::new();
    for item in items {
        if !seen.insert(item.name.as_str()) {
            return Err(ReplayError(format!(
                "duplicate name `{}` in {ctx}",
                item.name
            )));
        }
        let v = item
            .value
            .to_val()
            .map_err(|e| ReplayError(format!("invalid value for `{}` in {ctx}: {e}", item.name)))?;
        out.push((item.name.clone(), v));
    }
    Ok(out)
}

pub(super) fn safety_failure_to_outcome(sf: &safety::SafetyFailure) -> TraceOutcome {
    let sp = sf.span();
    let span = (sp.start != 0 || sp.end != 0).then_some((sp.start, sp.end));
    match sf {
        safety::SafetyFailure::Violated {
            code,
            message,
            target,
            ..
        } => TraceOutcome::Violation {
            code: (*code).to_string(),
            message: message.clone(),
            target: Some(target.clone()),
            span,
        },
        safety::SafetyFailure::EvalError {
            code,
            message,
            target,
            ..
        } => TraceOutcome::EvalError {
            code: (*code).to_string(),
            message: message.clone(),
            target: Some(target.clone()),
            span,
        },
    }
}

/// Render a `scenario` block draft from a [`TraceRecord`] for pasting into a
/// `.meta` machine specification.
///
/// Refuses to bake a violated state as a passing `expect` assertion: for
/// violation traces, it emits the action sequence with a comment explaining
/// where the violation occurred so the author can turn it into a proper post-fix test.
pub fn render_scenario_draft(record: &TraceRecord, scenario_name: &str) -> Result<String, String> {
    let mut out = String::new();
    out.push_str(&format!("scenario {scenario_name} {{\n"));
    let is_violation = record.outcome.is_violation() || record.outcome.is_eval_error();
    for (idx, step) in record.steps.iter().enumerate() {
        if step.kind != RecordedStepKind::Atomic {
            return Err(format!(
                "cannot emit `scenario` draft for non-atomic step {} (`{}` {:?})",
                idx + 1,
                step.action,
                step.kind
            ));
        }
        if !step.choices.is_empty() {
            return Err(format!(
                "cannot emit `scenario` draft for step {} (`{}`): `choose` branches are not supported in `scenario`",
                idx + 1,
                step.action
            ));
        }
        let args_str = step
            .args
            .iter()
            .map(|a| {
                let v = a.value.to_val()?;
                Ok(format!("{}: {}", a.name, v.display()))
            })
            .collect::<Result<Vec<_>, String>>()?
            .join(", ");
        out.push_str(&format!("  call {}({args_str})\n", step.action));
        let is_last = idx + 1 == record.steps.len();
        if is_last && is_violation {
            match &record.outcome {
                TraceOutcome::Violation { code, message, .. } => {
                    out.push_str(&format!(
                        "  // NOTE: original trace violated [{code}]: {message}\n"
                    ));
                    out.push_str("  // Replace this comment with the expected post-fix `expect ...` or `reject ...`.\n");
                }
                TraceOutcome::EvalError { code, message, .. } => {
                    out.push_str(&format!(
                        "  // NOTE: original trace hit evaluation error [{code}]: {message}\n"
                    ));
                }
                _ => {}
            }
        } else if is_last {
            if let Some(st) = &step.state {
                let mut conds = Vec::new();
                for (k, tv) in st {
                    let v = tv.to_val()?;
                    conds.push(format!("{k} == {}", v.display()));
                }
                if !conds.is_empty() {
                    out.push_str(&format!("  expect {}\n", conds.join(" and ")));
                }
            }
        }
    }
    out.push_str("}\n");
    Ok(out)
}
