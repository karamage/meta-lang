//! The compiled gate plan: what `meta check` and `meta verify` produce and execute.
//!
//! Every formal model in [`Gate::proof`] has already passed static typechecking
//! and compile-time formal verification, and every regex, glob, JSON selector,
//! and command template has been validated.

use globset::GlobSet;
use regex::Regex;
use serde::{Serialize, Serializer};

use crate::sema::SemanticModel;
use crate::syntax::ast::BindProtocol;
use crate::verify::{DecisionVector, ProofCertificate, VerifiedDecision, VerifiedMachine};

/// Default location of the Cognition Index, relative to the gate root.
pub const DEFAULT_INDEX: &str = "meta.index";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    Prototype,
    Standard,
    Critical,
}

impl Tier {
    pub const NAMES: [&'static str; 3] = ["prototype", "standard", "critical"];

    pub fn parse(s: &str) -> Option<Tier> {
        match s {
            "prototype" => Some(Tier::Prototype),
            "standard" => Some(Tier::Standard),
            "critical" => Some(Tier::Critical),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Tier::Prototype => "prototype",
            Tier::Standard => "standard",
            Tier::Critical => "critical",
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Gate {
    pub name: String,
    pub tier: Tier,
    /// Git ref that changes are measured against. `None` means `HEAD`.
    pub base: Option<String>,
    pub protect: FileSet,
    pub proof: ProofCertificate,
    #[serde(skip)]
    pub model: SemanticModel,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub adrs: Vec<Adr>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub components: Vec<Component>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waivers: Vec<Waiver>,
    pub requirements: Vec<Requirement>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Adr {
    pub id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub statement: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rationale: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rejected: Vec<RejectedAlternative>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub governs: Vec<String>,
    pub status: String,
    pub line: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct RejectedAlternative {
    pub slug: String,
    pub reason: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct ComponentForbidSpec {
    pub target: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub per: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub line: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct LockSymbolSpec {
    pub symbol: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    pub line: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct Component {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    pub external: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub internal: bool,
    pub owns: FileSet,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub packages: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uses: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forbids: Vec<ComponentForbidSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lock_symbols: Vec<LockSymbolSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lock_labels: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub verified_by: Vec<String>,
    pub line: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct Waiver {
    pub target: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<FileSet>,
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires: Option<String>,
    pub line: usize,
}

impl Gate {
    /// One result per verified condition, as `meta verify --format json` reports them.
    pub fn condition_results(&self) -> Vec<crate::verify::evidence::ConditionResult> {
        crate::verify::evidence::condition_results(&self.proof)
    }

    /// Canonical text of every claim and assumption, for semantic diffs.
    pub fn fingerprints(
        &self,
    ) -> std::collections::BTreeMap<String, crate::verify::fingerprint::Fingerprint> {
        crate::verify::fingerprint::fingerprints(&self.proof, &self.model)
    }

    pub fn check_count(&self) -> usize {
        self.requirements.iter().map(|r| r.checks.len()).sum()
    }

    pub fn adr(&self, id: &str) -> Option<&Adr> {
        self.adrs.iter().find(|a| a.id == id)
    }

    pub fn component(&self, id: &str) -> Option<&Component> {
        self.components.iter().find(|c| c.id == id)
    }

    /// Return all governing ADRs for a list of explicit ADR IDs plus any ADR
    /// whose `governs` includes `entity_id`.
    pub fn governing_adrs(&self, explicit: &[String], entity_id: Option<&str>) -> Vec<&Adr> {
        let mut out: Vec<&Adr> = Vec::new();
        for id in explicit {
            if let Some(a) = self.adr(id) {
                if !out.iter().any(|x| x.id == a.id) {
                    out.push(a);
                }
            }
        }
        if let Some(eid) = entity_id {
            for a in &self.adrs {
                if a.governs.iter().any(|g| g == eid) && !out.iter().any(|x| x.id == a.id) {
                    out.push(a);
                }
            }
        }
        out
    }
}

#[derive(Debug, Serialize)]
pub struct Requirement {
    pub id: Option<String>,
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
    /// One-based line in the spec.
    pub line: usize,
    /// True for the synthesized integrity requirement and the bucket that
    /// collects checks written directly in the spec body.
    pub synthetic: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub adrs: Vec<String>,
    pub checks: Vec<Check>,
}

impl Requirement {
    pub fn display_name(&self) -> String {
        match (&self.id, &self.title) {
            (Some(id), Some(t)) => format!("{id} {t}"),
            (Some(id), None) => id.clone(),
            (None, Some(t)) => t.clone(),
            (None, None) => format!("requirement at line {}", self.line),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Check {
    /// Human-readable rendering of the check, e.g. `file "README.md" exists`.
    pub label: String,
    pub kind: CheckKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    pub advisory: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub adrs: Vec<String>,
    pub line: usize,
}

impl Check {
    pub fn is_exec(&self) -> bool {
        matches!(
            self.kind,
            CheckKind::Run(_)
                | CheckKind::Cases(_)
                | CheckKind::Forall(_)
                | CheckKind::DecisionConform(_)
                | CheckKind::MachineConform(_)
        )
    }

    /// The number in an `at most N` rule: raising it weakens the rule.
    pub fn limit(&self) -> Option<usize> {
        match self.kind {
            CheckKind::MaxMatches { max, .. }
            | CheckKind::MaxLines { max, .. }
            | CheckKind::MaxBytes { max, .. } => Some(max),
            _ => None,
        }
    }

    pub fn is_ruler(&self) -> bool {
        matches!(self.kind, CheckKind::RulerDiff | CheckKind::RulerLock)
    }

    /// The user's hint, or a sensible default that tells an agent what to do.
    pub fn effective_hint(&self) -> String {
        if let Some(h) = &self.hint {
            return h.clone();
        }
        match &self.kind {
            CheckKind::FileExists(p) => format!("Create `{p}`."),
            CheckKind::FileAbsent(p) => {
                format!("Delete `{p}`; it must not be part of the change.")
            }
            CheckKind::Contains { pattern, .. } => {
                format!("Every selected file must contain {}.", pattern.source)
            }
            CheckKind::NotContains { .. } => {
                "Remove or rewrite the offending code. Do not suppress the check or weaken the pattern.".into()
            }
            CheckKind::MaxMatches { pattern, max, .. } => format!(
                "Do not add another use of {}; remove one instead. The limit of {max} only ever goes down.",
                pattern.source
            ),
            CheckKind::MaxLines { max, .. } => {
                format!("Split the file into smaller modules (limit: {max} lines).")
            }
            CheckKind::MaxBytes { max, .. } => format!(
                "Cut what the reader does not need, or move details into a linked file (limit: {max} bytes)."
            ),
            CheckKind::LiveLinks { .. } => {
                "Point each link at the file or heading that exists now, or delete the sentence if its target is gone.".into()
            }
            CheckKind::NoImport { .. }
            | CheckKind::Layers { .. }
            | CheckKind::ComponentForbid { .. }
            | CheckKind::ComponentVisibility { .. } => {
                "Remove this import. Depend on an interface defined on the allowed side of the boundary instead.".into()
            }
            CheckKind::LockSymbol { symbol, .. } => format!(
                "Restore the locked signature of `{symbol}`, or if the contract intentionally changed, ask a human to review and run `meta lock`."
            ),
            CheckKind::LockVerifier { path, .. } => format!(
                "Restore the bound verifier `{path}` without weakening it, or if the test intentionally changed, ask a human to review and run `meta lock`."
            ),
            CheckKind::LockLabel { tag } => format!(
                "Restore the code inside `@meta-label {tag}`, or if the change is intentional, ask a human to review and run `meta lock`."
            ),
            CheckKind::AcyclicImports { .. } => {
                "Break the dependency cycle by extracting shared types or inverting one edge.".into()
            }
            CheckKind::Indexed { index, .. } => format!(
                "Re-read each listed file and rewrite its entry in `{index}`: `meta index plan` prints the evidence (hash, symbols, imports, dependents) and `meta index set <file> --tags .. --f ..` (or the MCP tool `meta_index_update`) writes it. Describe the code as it is now; never re-stamp an entry you have not re-read."
            ),
            CheckKind::JsonContract(plan) => format!("Check the data at {}#{} against the declared type and conditions.",plan.path,plan.pointer),
            CheckKind::Json { path, .. } => {
                format!("Update `{path}` so every structured JSON contract rule holds.")
            }
            CheckKind::AddedLines { .. } => {
                "Take these lines out of your change and fix the underlying problem instead.".into()
            }
            CheckKind::Each { .. } => "Create the missing counterpart file(s).".into(),
            CheckKind::Trace { id, .. } => format!(
                "Add a test that covers this requirement and mentions `{id}` (in its name or a comment)."
            ),
            CheckKind::FormalProof { .. } => {
                "Fix the formal specification so all invariants, laws, and completeness obligations hold.".into()
            }
            CheckKind::DecisionConform(p) => format!(
                "Make the implementation of `{}` return what the decision table says for these inputs.",
                p.decision_name
            ),
            CheckKind::MachineConform(p) => format!(
                "Make the implementation follow `{}`: accept an action exactly when its `require` holds, end in the state `step` predicts, and leave the state unchanged when it rejects.",
                p.machine.name
            ),
            CheckKind::Run(_) | CheckKind::Cases(_) | CheckKind::Forall(_) => {
                "Fix the implementation until the command meets its expectations. Read the output above.".into()
            }
            CheckKind::RulerDiff | CheckKind::RulerLock => {
                "Revert every change to protected files. The gate and its acceptance tests may only be changed by a human.".into()
            }
        }
    }
}

/// A compiled regex that remembers how it was written.
#[derive(Clone, Debug)]
pub struct Pattern {
    pub source: String,
    pub regex: Regex,
}

impl Serialize for Pattern {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.source)
    }
}

/// A set of include/exclude globs, relative to the gate root.
#[derive(Clone, Debug, Serialize)]
pub struct FileSet {
    pub include: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<String>,
    #[serde(skip)]
    pub include_set: GlobSet,
    #[serde(skip)]
    pub exclude_set: GlobSet,
}

impl FileSet {
    pub fn matches(&self, path: &str) -> bool {
        self.include_set.is_match(path) && !self.exclude_set.is_match(path)
    }

    pub fn is_empty(&self) -> bool {
        self.include.is_empty()
    }

    pub fn display(&self) -> String {
        let q = |v: &[String]| {
            v.iter()
                .map(|g| format!("{g:?}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        if self.exclude.is_empty() {
            q(&self.include)
        } else {
            format!("{} except {}", q(&self.include), q(&self.exclude))
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct LayerSpec {
    pub index: usize,
    pub label: String,
    pub files: FileSet,
    pub targets: Vec<ImportTarget>,
}

#[derive(Clone, Debug, Serialize)]
pub enum CompiledJsonOp {
    Exists,
    Absent,
    Eq(serde_json::Value),
    Ne(serde_json::Value),
    Lt(i64),
    Le(i64),
    Gt(i64),
    Ge(i64),
    Contains(String),
    Matches(Pattern),
    HasKey(String),
    NotHasKey(String),
}

#[derive(Clone, Debug, Serialize)]
pub struct JsonAssertion {
    pub line: usize,
    pub source: String,
    #[serde(skip)]
    pub expr: crate::syntax::ast::Expr,
}

#[derive(Debug, Serialize)]
pub struct JsonContractPlan {
    pub path: String,
    pub pointer: String,
    pub each: bool,
    pub binding: String,
    pub ty: crate::sema::Ty,
    pub ensures: Vec<JsonAssertion>,
}

#[derive(Clone, Debug, Serialize)]
pub struct CompiledJsonRule {
    pub selector: String,
    pub op: CompiledJsonOp,
    pub line: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    Cli,
    Json,
}

impl From<BindProtocol> for Protocol {
    fn from(p: BindProtocol) -> Self {
        match p {
            BindProtocol::Cli => Protocol::Cli,
            BindProtocol::Json => Protocol::Json,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct DecisionConformPlan {
    pub decision_name: String,
    pub protocol: Protocol,
    pub run: RunPlan,
    pub vectors: Vec<DecisionVector>,
    #[serde(skip)]
    pub verified: VerifiedDecision,
}

#[derive(Clone, Debug, Serialize)]
pub struct MachineConformPlan {
    pub protocol: Protocol,
    pub run: RunPlan,
    pub machine: VerifiedMachine,
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CheckKind {
    FileExists(String),
    FileAbsent(String),
    Contains {
        files: FileSet,
        pattern: Pattern,
    },
    NotContains {
        files: FileSet,
        pattern: Pattern,
    },
    /// At most `max` matches over all selected files together.
    MaxMatches {
        files: FileSet,
        pattern: Pattern,
        max: usize,
    },
    MaxLines {
        files: FileSet,
        max: usize,
    },
    MaxBytes {
        files: FileSet,
        max: usize,
    },
    /// Relative links in Markdown files lead to a file, heading or line.
    LiveLinks {
        files: FileSet,
    },
    NoImport {
        files: FileSet,
        targets: Vec<ImportTarget>,
    },
    AcyclicImports {
        files: FileSet,
    },
    /// Every selected file has a fresh, valid entry in the Cognition Index.
    Indexed {
        files: FileSet,
        index: String,
    },
    Layers {
        layers: Vec<LayerSpec>,
    },
    ComponentForbid {
        component: String,
        files: FileSet,
        target: String,
        target_files: FileSet,
        target_packages: Vec<String>,
        reason: Option<String>,
    },
    ComponentVisibility {
        component: String,
        parent: String,
        allowed_files: FileSet,
        target_files: FileSet,
    },
    LockSymbol {
        symbol: String,
        file: Option<String>,
    },
    LockLabel {
        tag: String,
    },
    LockVerifier {
        component: String,
        path: String,
    },
    JsonContract(JsonContractPlan),
    Json {
        path: String,
        rules: Vec<CompiledJsonRule>,
    },
    AddedLines {
        files: FileSet,
        pattern: Pattern,
    },
    Each {
        template: Template,
        requires: Vec<Template>,
    },
    Trace {
        id: String,
        files: FileSet,
    },
    FormalProof {
        kind: &'static str,
        name: String,
        summary: String,
    },
    DecisionConform(DecisionConformPlan),
    MachineConform(Box<MachineConformPlan>),
    Run(RunPlan),
    Cases(CasesPlan),
    Forall(ForallPlan),
    /// Protected files must not differ from the diff base.
    RulerDiff,
    /// Protected files must match the hashes pinned in `meta.lock`.
    RulerLock,
}

impl CheckKind {
    /// Stable machine name of the check kind, used in JSON and SARIF output.
    pub fn name(&self) -> &'static str {
        match self {
            CheckKind::FileExists(_) => "file_exists",
            CheckKind::FileAbsent(_) => "file_absent",
            CheckKind::Contains { .. } => "contains",
            CheckKind::NotContains { .. } => "not_contains",
            CheckKind::MaxMatches { .. } => "max_matches",
            CheckKind::MaxLines { .. } => "max_lines",
            CheckKind::MaxBytes { .. } => "max_bytes",
            CheckKind::LiveLinks { .. } => "live_links",
            CheckKind::NoImport { .. } => "no_import",
            CheckKind::AcyclicImports { .. } => "acyclic_imports",
            CheckKind::Indexed { .. } => "indexed",
            CheckKind::Layers { .. } => "layers",
            CheckKind::ComponentForbid { .. } => "component_forbid",
            CheckKind::ComponentVisibility { .. } => "component_visibility",
            CheckKind::LockSymbol { .. } => "lock_symbol",
            CheckKind::LockLabel { .. } => "lock_label",
            CheckKind::LockVerifier { .. } => "lock_verifier",
            CheckKind::JsonContract(_) => "json_contract",
            CheckKind::Json { .. } => "json",
            CheckKind::AddedLines { .. } => "added_lines",
            CheckKind::Each { .. } => "each",
            CheckKind::Trace { .. } => "trace",
            CheckKind::FormalProof { .. } => "formal_proof",
            CheckKind::DecisionConform(_) => "decision_conform",
            CheckKind::MachineConform(_) => "machine_conform",
            CheckKind::Run(_) => "run",
            CheckKind::Cases(_) => "cases",
            CheckKind::Forall(_) => "forall",
            CheckKind::RulerDiff => "ruler_diff",
            CheckKind::RulerLock => "ruler_lock",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct ImportTarget {
    pub pattern: String,
    #[serde(skip)]
    pub set: GlobSet,
}

/// A path template such as `migrations/{name}.up.sql`.
#[derive(Clone, Debug, Serialize)]
pub struct Template {
    pub source: String,
    #[serde(skip)]
    pub segments: Vec<TemplateSeg>,
    #[serde(skip)]
    pub regex: Regex,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TemplateSeg {
    Lit(String),
    Capture(String),
}

impl Template {
    /// Substitute captured values. Unknown captures are left verbatim.
    pub fn expand(&self, caps: &[(String, String)]) -> String {
        let mut out = String::new();
        for seg in &self.segments {
            match seg {
                TemplateSeg::Lit(s) => out.push_str(s),
                TemplateSeg::Capture(name) => match caps.iter().find(|(n, _)| n == name) {
                    Some((_, v)) => out.push_str(v),
                    None => {
                        out.push('{');
                        out.push_str(name);
                        out.push('}');
                    }
                },
            }
        }
        out
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct RunPlan {
    pub cmd: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    pub timeout_ms: u64,
    pub explicit_timeout: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub env: Vec<(String, String)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stdin: Option<String>,
    pub expects: Vec<Expectation>,
}

pub const DEFAULT_TIMEOUT_MS: u64 = 10 * 60 * 1000;

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Expectation {
    Exit {
        code: ExitCode,
    },
    Stream {
        stream: StreamName,
        negate: bool,
        matcher: StreamMatch,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitCode {
    Code(i64),
    Nonzero,
    /// `_` in a cases table: the exit status is not checked.
    Any,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StreamName {
    Stdout,
    Stderr,
}

impl StreamName {
    pub fn name(self) -> &'static str {
        match self {
            StreamName::Stdout => "stdout",
            StreamName::Stderr => "stderr",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamMatch {
    Contains(String),
    Matches(Pattern),
    Equals(String),
    Empty,
}

#[derive(Clone, Debug, Serialize)]
pub struct CasesPlan {
    pub run: RunPlan,
    pub rows: Vec<CaseRow>,
}

#[derive(Clone, Debug, Serialize)]
pub struct CaseRow {
    pub line: usize,
    pub vars: Vec<(String, String)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stdin: Option<String>,
    pub expects: Vec<Expectation>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ForallPlan {
    pub run: RunPlan,
    pub bindings: Vec<(String, Generator)>,
    pub runs: u32,
    pub seed: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Generator {
    Int {
        lo: i64,
        hi: i64,
    },
    Str {
        min: usize,
        max: usize,
        charset: Charset,
    },
    OneOf {
        values: Vec<String>,
    },
    Bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Charset {
    Alpha,
    Alnum,
    Digit,
    Hex,
    Ascii,
    Unicode,
}

impl Charset {
    pub const NAMES: [&'static str; 6] = ["alpha", "alnum", "digit", "hex", "ascii", "unicode"];

    pub fn parse(s: &str) -> Option<Charset> {
        Some(match s {
            "alpha" => Charset::Alpha,
            "alnum" => Charset::Alnum,
            "digit" => Charset::Digit,
            "hex" => Charset::Hex,
            "ascii" => Charset::Ascii,
            "unicode" => Charset::Unicode,
            _ => return None,
        })
    }
}

/// Find `{name}` placeholders in a command template. Braces preceded by `$`
/// (shell parameter expansion such as `${HOME}`) are not placeholders.
pub fn scan_placeholders(s: &str) -> Vec<(usize, usize, String)> {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'{' && (i == 0 || bytes[i - 1] != b'$') {
            let rest = &s[i + 1..];
            let name_len = rest
                .char_indices()
                .take_while(|(j, c)| {
                    c.is_ascii_alphanumeric() || *c == '_' || (*j > 0 && *c == '-')
                })
                .map(|(j, c)| j + c.len_utf8())
                .last()
                .unwrap_or(0);
            let starts_ok = rest
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
            if starts_ok && rest[name_len..].starts_with('}') {
                let name = rest[..name_len].to_string();
                let end = i + 1 + name_len + 1;
                out.push((i, end, name));
                i = end;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// Replace known placeholders with their values, single-quoting them for the
/// shell when `quote` is set. Unknown placeholders are left untouched.
pub fn fill_placeholders(s: &str, vars: &[(String, String)], quote: bool) -> String {
    let mut out = String::new();
    let mut last = 0;
    for (start, end, name) in scan_placeholders(s) {
        if let Some((_, value)) = vars.iter().find(|(n, _)| *n == name) {
            out.push_str(&s[last..start]);
            if quote {
                out.push_str(&shell_quote(value));
            } else {
                out.push_str(value);
            }
            last = end;
        }
    }
    out.push_str(&s[last..]);
    out
}

/// POSIX single-quote escaping.
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_skip_shell_expansions() {
        let p = scan_placeholders("echo {input} ${HOME} awk '{print $1}' {a-b}");
        let names: Vec<_> = p.iter().map(|x| x.2.as_str()).collect();
        assert_eq!(names, vec!["input", "a-b"]);
    }

    #[test]
    fn fill_quotes_values() {
        let vars = vec![("x".to_string(), "it's".to_string())];
        assert_eq!(
            fill_placeholders("echo {x} {y}", &vars, true),
            r"echo 'it'\''s' {y}"
        );
    }
}
