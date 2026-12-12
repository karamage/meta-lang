//! The Cognition Index (`meta.index`): one dense, agent-authored line per
//! file that records what the file is for (F), what must be read with it (R),
//! what callers depend on (A), and what cannot be inferred from the code but
//! must not be broken (S).
//!
//! The model owns meaning; this module owns the machine contract:
//!
//! - every entry is bound to the SHA-256 of the source it describes, so an
//!   edit makes the entry **stale** until it is re-read and re-written;
//! - every `R` relation must name a file that exists;
//! - every `A` identifier must actually occur in the file (declared symbols
//!   first, whole-word code occurrences as a fallback), so hallucinated APIs
//!   are rejected instead of silently entering the index;
//! - tags come from the index's own dictionary, the scale tag is computed from
//!   the line count, and `S` is budgeted by importance;
//! - writes are all-or-nothing, compare-and-swap on both the source hash and
//!   the index file, and atomic (temp file + rename).
//!
//! The format is plain text and rendered canonically (sorted sections and
//! entries) so diffs stay small and merges stay sane.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;
use serde::Serialize;

use crate::engine::symbols;
use crate::engine::workspace::Workspace;
use crate::lock::hash_bytes;

pub use crate::ir::DEFAULT_INDEX;
pub const MAGIC: &str = "#META-INDEX 1";
/// Hex characters of the SHA-256 kept per entry.
pub const HASH_LEN: usize = 12;
pub const MAX_F_CHARS: usize = 200;
pub const MAX_R_ITEMS: usize = 12;
pub const MAX_A_ITEMS: usize = 16;
const ROOT_SECTION: &str = "./";

/// The starter header written by `meta index init`. Projects may edit the
/// `#layer`, `#domain` and `#s-budget` directives; the field limits above
/// belong to the binary and cannot be widened from the file.
pub const STARTER_HEADER: &str = "#META-INDEX 1
# Cognition Index: one line per file, authored by the coding agent from the actual
# source and verified by `meta index status` / `meta check`. Do not edit hashes.
# <name> [<Layer><Domain><Importance><Scale>] @<sha256:12> F: <function> | R: <read-with> | A: <api> | S: <non-obvious constraints>
#layer E=Entry A=Application D=Domain K=Kernel P=Persistence I=Integration F=Foundation C=Config T=Test S=Spec O=Ops X=Tooling Z=Other
#domain G=General U=Interface B=Business M=Model N=Network S=Security C=Config O=Observability R=Reliability P=Performance V=Build Q=Quality A=Analysis E=Extension Z=Other
#importance 9=core 8=critical 7=high 6=above-average 5=routine 4=supporting 3=low 2=minor 1=edge
#scale T<100 S<200 M<400 L>=400 lines (computed by meta)
#s-budget 9-8=400 7-4=240 3-1=120
";

#[derive(Clone, Debug, Serialize)]
pub struct Dictionary {
    pub layers: Vec<(char, String)>,
    pub domains: Vec<(char, String)>,
    /// Maximum `S` characters per importance (index 1..=9).
    pub s_budget: [usize; 10],
}

impl Default for Dictionary {
    fn default() -> Self {
        let idx = parse(STARTER_HEADER);
        idx.dict
    }
}

impl Dictionary {
    pub fn layer_name(&self, c: char) -> Option<&str> {
        self.layers
            .iter()
            .find(|(k, _)| *k == c)
            .map(|(_, v)| v.as_str())
    }

    pub fn domain_name(&self, c: char) -> Option<&str> {
        self.domains
            .iter()
            .find(|(k, _)| *k == c)
            .map(|(_, v)| v.as_str())
    }

    fn letters(v: &[(char, String)]) -> String {
        v.iter().map(|(c, _)| *c).collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Entry {
    /// Repository-relative path, `/`-separated.
    pub path: String,
    pub layer: char,
    pub domain: char,
    pub importance: u8,
    pub scale: char,
    pub hash: String,
    pub f: String,
    pub r: Vec<String>,
    pub a: Vec<String>,
    pub s: Option<String>,
    /// One-based line in the index file (0 for entries not read from disk).
    #[serde(skip_serializing_if = "is_zero")]
    pub line: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl Entry {
    pub fn tags(&self) -> String {
        format!(
            "{}{}{}{}",
            self.layer, self.domain, self.importance, self.scale
        )
    }

    /// The canonical one-line rendering, using `name` (the basename inside a
    /// section, or the full path in projections).
    pub fn render_as(&self, name: &str) -> String {
        let list = |v: &[String]| {
            if v.is_empty() {
                "-".to_string()
            } else {
                v.join(", ")
            }
        };
        format!(
            "{name} [{}] @{} F: {} | R: {} | A: {} | S: {}",
            self.tags(),
            self.hash,
            self.f,
            list(&self.r),
            list(&self.a),
            self.s.as_deref().unwrap_or("-")
        )
    }

    pub fn render_full(&self) -> String {
        self.render_as(&self.path)
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct ParseIssue {
    pub line: usize,
    pub message: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Index {
    /// Header lines (everything before the first section), kept verbatim.
    pub header: Vec<String>,
    pub dict: Dictionary,
    pub entries: BTreeMap<String, Entry>,
    pub issues: Vec<ParseIssue>,
}

impl Index {
    pub fn starter() -> Index {
        parse(STARTER_HEADER)
    }

    /// Canonical rendering: header verbatim, then one section per directory,
    /// sections and entries sorted.
    pub fn render(&self) -> String {
        let mut out = String::new();
        for h in &self.header {
            out.push_str(h);
            out.push('\n');
        }
        let mut sections: BTreeMap<String, Vec<&Entry>> = BTreeMap::new();
        for e in self.entries.values() {
            let (dir, _) = split_path(&e.path);
            sections.entry(dir).or_default().push(e);
        }
        for (dir, entries) in sections {
            out.push('\n');
            out.push_str(&format!("== {dir} ==\n"));
            for e in entries {
                let (_, name) = split_path(&e.path);
                out.push_str(&e.render_as(&name));
                out.push('\n');
            }
        }
        out
    }
}

/// `src/engine/mod.rs` -> (`src/engine/`, `mod.rs`); `README.md` -> (`./`, `README.md`).
fn split_path(path: &str) -> (String, String) {
    match path.rfind('/') {
        Some(i) => (path[..=i].to_string(), path[i + 1..].to_string()),
        None => (ROOT_SECTION.to_string(), path.to_string()),
    }
}

fn entry_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^(?P<name>\S(?:.*?\S)?) \[(?P<tags>[^\]]*)\] @(?P<hash>[0-9a-fA-F]+) F: ?(?P<rest>.*)$")
            .expect("static entry regex")
    })
}

fn parse_dict_pairs(body: &str) -> Vec<(char, String)> {
    body.split_whitespace()
        .filter_map(|tok| {
            let (k, v) = tok.split_once('=').or_else(|| tok.split_once('-'))?;
            let mut chars = k.chars();
            let c = chars.next()?;
            if chars.next().is_some() || !c.is_ascii_alphanumeric() {
                return None;
            }
            Some((c.to_ascii_uppercase(), v.to_string()))
        })
        .collect()
}

fn parse_budget(body: &str, budget: &mut [usize; 10]) {
    for tok in body.split_whitespace() {
        let Some((range, n)) = tok.split_once('=') else {
            continue;
        };
        let Ok(n) = n.parse::<usize>() else {
            continue;
        };
        let (hi, lo) = match range.split_once('-') {
            Some((a, b)) => (a.parse::<usize>().ok(), b.parse::<usize>().ok()),
            None => (range.parse::<usize>().ok(), range.parse::<usize>().ok()),
        };
        if let (Some(hi), Some(lo)) = (hi, lo) {
            let (lo, hi) = (lo.min(hi), lo.max(hi));
            for slot in budget.iter_mut().take(hi.min(9) + 1).skip(lo.max(1)) {
                *slot = n;
            }
        }
    }
}

/// Parse an index file. Never fails: malformed lines become [`ParseIssue`]s.
pub fn parse(text: &str) -> Index {
    let mut header = Vec::new();
    let mut layers = Vec::new();
    let mut domains = Vec::new();
    let mut s_budget = [0usize; 10];
    let mut entries = BTreeMap::new();
    let mut issues = Vec::new();
    let mut section: Option<String> = None;
    let mut seen_magic = false;

    for (i, raw) in text.lines().enumerate() {
        let lineno = i + 1;
        let line = raw.trim_end_matches('\r');
        let trimmed = line.trim();
        if section.is_none() && (trimmed.starts_with('#') || trimmed.is_empty()) {
            if trimmed == MAGIC {
                seen_magic = true;
            }
            if let Some(body) = trimmed.strip_prefix("#layer ") {
                layers = parse_dict_pairs(body);
            } else if let Some(body) = trimmed.strip_prefix("#domain ") {
                domains = parse_dict_pairs(body);
            } else if let Some(body) = trimmed.strip_prefix("#s-budget ") {
                parse_budget(body, &mut s_budget);
            }
            if !(trimmed.is_empty() && header.is_empty()) {
                header.push(line.to_string());
            }
            continue;
        }
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(inner) = trimmed
            .strip_prefix("== ")
            .and_then(|s| s.strip_suffix(" =="))
        {
            let mut dir = inner.trim().trim_start_matches("./").to_string();
            if dir.is_empty() || dir == "." {
                dir = ROOT_SECTION.to_string();
            } else if !dir.ends_with('/') {
                dir.push('/');
            }
            section = Some(dir);
            continue;
        }
        let Some(dir) = &section else {
            issues.push(ParseIssue {
                line: lineno,
                message: "entry before any `== <dir>/ ==` section".into(),
            });
            continue;
        };
        match parse_entry(trimmed, dir, lineno) {
            Ok(e) => {
                if entries.contains_key(&e.path) {
                    issues.push(ParseIssue {
                        line: lineno,
                        message: format!("duplicate entry for `{}`", e.path),
                    });
                } else {
                    entries.insert(e.path.clone(), e);
                }
            }
            Err(msg) => issues.push(ParseIssue {
                line: lineno,
                message: msg,
            }),
        }
    }
    while header.last().is_some_and(|l| l.trim().is_empty()) {
        header.pop();
    }
    if !seen_magic && !text.trim().is_empty() {
        issues.push(ParseIssue {
            line: 1,
            message: format!("missing `{MAGIC}` header line"),
        });
    }
    if s_budget.iter().all(|&n| n == 0) {
        parse_budget("9-8=400 7-4=240 3-1=120", &mut s_budget);
    }
    Index {
        header,
        dict: Dictionary {
            layers,
            domains,
            s_budget,
        },
        entries,
        issues,
    }
}

fn split_list(s: &str) -> Vec<String> {
    let s = s.trim();
    if s.is_empty() || s == "-" {
        return Vec::new();
    }
    s.split(',')
        .map(|x| x.trim().trim_matches('`').to_string())
        .filter(|x| !x.is_empty())
        .collect()
}

fn parse_entry(line: &str, dir: &str, lineno: usize) -> Result<Entry, String> {
    let caps = entry_re().captures(line).ok_or_else(|| {
        "malformed entry; expected `<name> [TAGS] @<hash> F: ... | R: ... | A: ... | S: ...`"
            .to_string()
    })?;
    let name = &caps["name"];
    let (layer, domain, importance, scale) = parse_tags(&caps["tags"], true)?;
    let mut f = String::new();
    let mut r = Vec::new();
    let mut a = Vec::new();
    let mut s = None;
    let mut seen = BTreeSet::new();
    for (i, part) in caps["rest"].split(" | ").enumerate() {
        let (key, body) = if i == 0 {
            ("F", part)
        } else {
            let (k, b) = part
                .split_once(':')
                .ok_or_else(|| format!("field `{}` has no `X:` key", part.trim()))?;
            (k.trim(), b)
        };
        if !seen.insert(key.to_string()) {
            return Err(format!("field `{key}` appears twice"));
        }
        match key {
            "F" => f = body.trim().to_string(),
            "R" => r = split_list(body),
            "A" => a = split_list(body),
            "S" => {
                let b = body.trim();
                s = (!b.is_empty() && b != "-").then(|| b.to_string());
            }
            other => return Err(format!("unknown field `{other}:` (expected F, R, A or S)")),
        }
    }
    let path = if dir == ROOT_SECTION {
        name.to_string()
    } else {
        format!("{dir}{name}")
    };
    Ok(Entry {
        path,
        layer,
        domain,
        importance,
        scale: scale.unwrap_or('?'),
        hash: caps["hash"].to_ascii_lowercase(),
        f,
        r,
        a,
        s,
        line: lineno,
    })
}

/// Parse `KG9L` (or `KG9` when `need_scale` is false).
pub fn parse_tags(tags: &str, need_scale: bool) -> Result<(char, char, u8, Option<char>), String> {
    let t: Vec<char> = tags.trim().chars().collect();
    let bad = || {
        format!(
            "tags `{tags}` must be <Layer><Domain><Importance 1-9>{}, e.g. `KG9{}`",
            if need_scale { "<Scale>" } else { "" },
            if need_scale { "L" } else { "" }
        )
    };
    if t.len() < 3 || t.len() > 4 || (need_scale && t.len() != 4) {
        return Err(bad());
    }
    let importance = t[2]
        .to_digit(10)
        .filter(|d| (1..=9).contains(d))
        .ok_or_else(bad)? as u8;
    Ok((
        t[0].to_ascii_uppercase(),
        t[1].to_ascii_uppercase(),
        importance,
        t.get(3).map(|c| c.to_ascii_uppercase()),
    ))
}

/// Normalized SHA-256 (CRLF -> LF) of a source text, truncated to [`HASH_LEN`].
pub fn content_hash(text: &str) -> String {
    let normalized = text.replace("\r\n", "\n");
    let mut h = hash_bytes(normalized.as_bytes());
    h.truncate(HASH_LEN);
    h
}

pub fn line_count(text: &str) -> usize {
    text.lines().count()
}

/// T < 100 <= S < 200 <= M < 400 <= L lines.
pub fn scale_for(lines: usize) -> char {
    match lines {
        0..=99 => 'T',
        100..=199 => 'S',
        200..=399 => 'M',
        _ => 'L',
    }
}

fn ident_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^[A-Za-z_$][A-Za-z0-9_$]*(?:(?:::|\.|#)[A-Za-z_$][A-Za-z0-9_$]*)*(?:\(\))?$")
            .expect("static ident regex")
    })
}

/// True if symbol extraction understands this file, so `A` identifiers in it
/// are grounded against the source.
pub fn grounded_language(path: &str) -> bool {
    matches!(
        path.rsplit('.').next().unwrap_or(""),
        "rs" | "ts"
            | "tsx"
            | "mts"
            | "cts"
            | "js"
            | "jsx"
            | "mjs"
            | "cjs"
            | "py"
            | "pyi"
            | "go"
            | "c"
            | "h"
            | "cc"
            | "cpp"
            | "cxx"
            | "hpp"
    )
}

fn whole_word(text: &str, word: &str) -> bool {
    let bytes = text.as_bytes();
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$';
    let mut from = 0;
    while let Some(pos) = text[from..].find(word) {
        let start = from + pos;
        let end = start + word.len();
        let before_ok = start == 0 || !is_ident(bytes[start - 1]);
        let after_ok = end >= bytes.len() || !is_ident(bytes[end]);
        if before_ok && after_ok {
            return true;
        }
        from = start + word.len().max(1);
    }
    false
}

/// How an `A` item was grounded against the source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Grounding {
    Declared,
    Referenced,
    Prose,
    Missing,
}

pub fn ground_api_item(item: &str, declared: &BTreeSet<String>, code: &str) -> Grounding {
    let item = item.trim();
    if !ident_re().is_match(item) {
        return Grounding::Prose;
    }
    let bare = item.trim_end_matches("()");
    let last = bare.rsplit(['.', ':', '#']).next().unwrap_or(bare);
    if declared.contains(last) {
        Grounding::Declared
    } else if whole_word(code, last) {
        Grounding::Referenced
    } else {
        Grounding::Missing
    }
}

/// Strip `//`, `/* */` and `#` line comments so a name that only appears in a
/// comment does not count as present in the code. Deliberately simple: it is
/// a hallucination guard, not a parser.
fn strip_comments(path: &str, text: &str) -> String {
    let hash_comments = matches!(path.rsplit('.').next().unwrap_or(""), "py" | "pyi");
    let mut out = String::with_capacity(text.len());
    let mut in_block = false;
    for line in text.lines() {
        let mut l = line;
        if in_block {
            match l.find("*/") {
                Some(p) => {
                    l = &l[p + 2..];
                    in_block = false;
                }
                None => {
                    out.push('\n');
                    continue;
                }
            }
        }
        let mut kept = String::new();
        let mut rest = l;
        loop {
            let line_c = if hash_comments {
                rest.find('#')
            } else {
                rest.find("//")
            };
            let block_c = if hash_comments { None } else { rest.find("/*") };
            match (line_c, block_c) {
                (Some(lc), Some(bc)) if bc < lc => {
                    kept.push_str(&rest[..bc]);
                    match rest[bc + 2..].find("*/") {
                        Some(e) => rest = &rest[bc + 2 + e + 2..],
                        None => {
                            in_block = true;
                            rest = "";
                            break;
                        }
                    }
                }
                (None, Some(bc)) => {
                    kept.push_str(&rest[..bc]);
                    match rest[bc + 2..].find("*/") {
                        Some(e) => rest = &rest[bc + 2 + e + 2..],
                        None => {
                            in_block = true;
                            rest = "";
                            break;
                        }
                    }
                }
                (Some(lc), _) => {
                    kept.push_str(&rest[..lc]);
                    rest = "";
                    break;
                }
                (None, None) => break,
            }
        }
        kept.push_str(rest);
        out.push_str(&kept);
        out.push('\n');
    }
    out
}

/// Everything an agent may need about a file to author or check its entry.
pub struct SourceFacts {
    pub text: String,
    pub hash: String,
    pub lines: usize,
    pub declared: BTreeSet<String>,
    pub public: Vec<String>,
    code: String,
}

impl SourceFacts {
    pub fn read(ws: &Workspace, path: &str) -> Option<SourceFacts> {
        let text = ws.read_text(path)?;
        Some(SourceFacts::from_text(path, text))
    }

    pub fn from_text(path: &str, text: String) -> SourceFacts {
        let syms = symbols::extract_symbols(path, &text);
        let declared = syms.iter().map(|s| s.name.clone()).collect();
        let mut public: Vec<String> = syms
            .iter()
            .filter(|s| s.public)
            .map(|s| s.name.clone())
            .collect();
        public.dedup();
        let code = strip_comments(path, &text);
        SourceFacts {
            hash: content_hash(&text),
            lines: line_count(&text),
            declared,
            public,
            code,
            text,
        }
    }

    pub fn ground(&self, item: &str) -> Grounding {
        ground_api_item(item, &self.declared, &self.code)
    }
}

/// Field-level problems with an entry, independent of freshness.
pub fn validate_entry(
    ws: &Workspace,
    dict: &Dictionary,
    e: &Entry,
    facts: Option<&SourceFacts>,
) -> Vec<String> {
    let mut errs = Vec::new();
    if !dict.layers.is_empty() && dict.layer_name(e.layer).is_none() {
        errs.push(format!(
            "layer tag `{}` is not in the dictionary ({})",
            e.layer,
            Dictionary::letters(&dict.layers)
        ));
    }
    if !dict.domains.is_empty() && dict.domain_name(e.domain).is_none() {
        errs.push(format!(
            "domain tag `{}` is not in the dictionary ({})",
            e.domain,
            Dictionary::letters(&dict.domains)
        ));
    }
    if e.f.is_empty() || e.f == "-" {
        errs.push("F (function) is empty; say what the file is responsible for".into());
    } else if e.f.chars().count() > MAX_F_CHARS {
        errs.push(format!(
            "F is {} chars (limit {MAX_F_CHARS}); state the responsibility, not a summary",
            e.f.chars().count()
        ));
    }
    for (field, text) in [("F", Some(e.f.as_str())), ("S", e.s.as_deref())] {
        if let Some(t) = text {
            if t.contains(" | ") || t.contains('\n') {
                errs.push(format!("{field} must not contain ` | ` or a newline"));
            }
        }
    }
    if e.r.len() > MAX_R_ITEMS {
        errs.push(format!(
            "R lists {} files (limit {MAX_R_ITEMS}); keep only strong relations",
            e.r.len()
        ));
    }
    for rel in &e.r {
        if rel == &e.path {
            errs.push(format!("R lists the file itself (`{rel}`)"));
        } else if ws.files.binary_search(rel).is_err() {
            errs.push(format!("R names `{rel}`, which does not exist"));
        }
    }
    if e.a.len() > MAX_A_ITEMS {
        errs.push(format!(
            "A lists {} items (limit {MAX_A_ITEMS}); keep the contract callers rely on",
            e.a.len()
        ));
    }
    if let Some(facts) = facts {
        if grounded_language(&e.path) {
            for item in &e.a {
                if facts.ground(item) == Grounding::Missing {
                    errs.push(format!(
                        "A names `{item}`, but `{}` neither declares nor uses it",
                        e.path
                    ));
                }
            }
        }
    }
    if let Some(s) = &e.s {
        let budget = dict.s_budget[e.importance as usize];
        let n = s.chars().count();
        if budget > 0 && n > budget {
            errs.push(format!(
                "S is {n} chars; importance {} allows {budget}",
                e.importance
            ));
        }
        if s.trim().eq_ignore_ascii_case(e.f.trim()) {
            errs.push("S repeats F; record what cannot be inferred, or write `-`".into());
        }
    }
    errs
}

#[derive(Clone, Debug, Serialize)]
pub struct StaleEntry {
    pub path: String,
    pub line: usize,
    pub recorded: String,
    pub current: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct InvalidEntry {
    pub path: String,
    pub line: usize,
    pub errors: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Coverage {
    pub files: usize,
    pub lines: usize,
    pub source_tokens: usize,
    pub index_tokens: usize,
}

impl Coverage {
    pub fn compression(&self) -> f64 {
        if self.index_tokens == 0 {
            0.0
        } else {
            self.source_tokens as f64 / self.index_tokens as f64
        }
    }
}

/// The result of auditing an index against the working tree.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Audit {
    pub index_path: String,
    pub exists: bool,
    pub in_scope: usize,
    pub fresh: Vec<String>,
    pub missing: Vec<String>,
    pub stale: Vec<StaleEntry>,
    pub orphan: Vec<StaleEntry>,
    pub invalid: Vec<InvalidEntry>,
    pub parse_issues: Vec<ParseIssue>,
    /// Text files in scope that cannot be indexed (binary or unreadable).
    pub skipped: Vec<String>,
    pub coverage: Coverage,
}

impl Audit {
    pub fn is_clean(&self) -> bool {
        self.exists
            && self.missing.is_empty()
            && self.stale.is_empty()
            && self.orphan.is_empty()
            && self.invalid.is_empty()
            && self.parse_issues.is_empty()
    }

    pub fn drift_count(&self) -> usize {
        self.missing.len()
            + self.stale.len()
            + self.orphan.len()
            + self.invalid.len()
            + self.parse_issues.len()
    }
}

fn estimate_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

/// Load the index file (`None` if it does not exist).
pub fn load(ws: &Workspace, index_rel: &str) -> Option<Index> {
    let path = ws.abs(index_rel);
    let text = std::fs::read_to_string(path).ok()?;
    Some(parse(&text))
}

/// Audit `index_rel` against every workspace file for which `in_scope` holds.
/// The index file itself is never in scope.
pub fn audit(ws: &Workspace, index_rel: &str, in_scope: &dyn Fn(&str) -> bool) -> Audit {
    let mut a = Audit {
        index_path: index_rel.to_string(),
        ..Audit::default()
    };
    let raw = std::fs::read_to_string(ws.abs(index_rel)).ok();
    a.exists = raw.is_some();
    let idx = raw.as_deref().map(parse).unwrap_or_else(Index::starter);
    a.parse_issues = idx.issues.clone();
    a.coverage.index_tokens = raw.as_deref().map(estimate_tokens).unwrap_or(0);

    let scope: Vec<&String> = ws
        .files
        .iter()
        .filter(|f| f.as_str() != index_rel && in_scope(f))
        .collect();
    a.in_scope = scope.len();
    let mut facts_cache: BTreeMap<String, Option<SourceFacts>> = BTreeMap::new();
    for f in &scope {
        let facts = SourceFacts::read(ws, f);
        match &facts {
            None => a.skipped.push((*f).clone()),
            Some(sf) => {
                a.coverage.files += 1;
                a.coverage.lines += sf.lines;
                a.coverage.source_tokens += estimate_tokens(&sf.text);
                if !idx.entries.contains_key(f.as_str()) {
                    a.missing.push((*f).clone());
                }
            }
        }
        facts_cache.insert((*f).clone(), facts);
    }

    for e in idx.entries.values() {
        if ws.files.binary_search(&e.path).is_err() {
            a.orphan.push(StaleEntry {
                path: e.path.clone(),
                line: e.line,
                recorded: e.hash.clone(),
                current: String::new(),
            });
            continue;
        }
        let facts = match facts_cache.remove(&e.path) {
            Some(f) => f,
            None => SourceFacts::read(ws, &e.path),
        };
        let mut errors = validate_entry(ws, &idx.dict, e, facts.as_ref());
        let mut is_stale = false;
        if let Some(sf) = &facts {
            if sf.hash != e.hash {
                is_stale = true;
                a.stale.push(StaleEntry {
                    path: e.path.clone(),
                    line: e.line,
                    recorded: e.hash.clone(),
                    current: sf.hash.clone(),
                });
            } else if scale_for(sf.lines) != e.scale {
                errors.push(format!(
                    "scale tag `{}` does not match {} lines (expected `{}`)",
                    e.scale,
                    sf.lines,
                    scale_for(sf.lines)
                ));
            }
        } else {
            errors.push("source is binary or unreadable and cannot be indexed".into());
        }
        if !errors.is_empty() {
            a.invalid.push(InvalidEntry {
                path: e.path.clone(),
                line: e.line,
                errors,
            });
        } else if !is_stale {
            a.fresh.push(e.path.clone());
        }
    }
    a
}

/// One entry to write, as an agent (CLI or MCP) submits it.
#[derive(Clone, Debug, Default, serde::Deserialize, Serialize)]
pub struct EntryInput {
    pub path: String,
    /// `<Layer><Domain><Importance>` (the scale is computed), e.g. `KG9`.
    pub tags: String,
    pub f: String,
    #[serde(default)]
    pub r: Vec<String>,
    #[serde(default)]
    pub a: Vec<String>,
    #[serde(default)]
    pub s: Option<String>,
    /// The source hash the author read (from `meta index plan`). When set,
    /// the write is refused if the file has changed since.
    #[serde(default)]
    pub source_sha: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ApplyReport {
    pub written: Vec<String>,
    pub confirmed: Vec<String>,
    pub removed: Vec<String>,
    pub index_path: String,
}

#[derive(Clone, Debug, Default)]
pub struct ApplyRequest {
    pub upserts: Vec<EntryInput>,
    pub confirms: Vec<String>,
    pub removes: Vec<String>,
}

/// Normalize a user-supplied path to the repository-relative form.
pub fn normalize_rel(ws: &Workspace, raw: &str) -> String {
    let p = Path::new(raw);
    let rel = if p.is_absolute() {
        let root = ws.root.canonicalize().unwrap_or_else(|_| ws.root.clone());
        let abs = p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        abs.strip_prefix(&root)
            .map(crate::engine::fs::to_slash)
            .unwrap_or_else(|_| raw.to_string())
    } else {
        raw.replace('\\', "/")
    };
    rel.trim_start_matches("./").to_string()
}

/// Validate and apply a batch of changes. All-or-nothing: if any entry is
/// rejected nothing is written, and every rejection is reported.
pub fn apply(
    ws: &Workspace,
    index_rel: &str,
    req: &ApplyRequest,
) -> Result<ApplyReport, Vec<String>> {
    let index_abs = ws.abs(index_rel);
    let before = std::fs::read(&index_abs).ok();
    let mut idx = before
        .as_deref()
        .map(|b| parse(&String::from_utf8_lossy(b)))
        .unwrap_or_else(Index::starter);
    if !idx.issues.is_empty() {
        return Err(idx
            .issues
            .iter()
            .map(|i| format!("{index_rel}:{}: {}", i.line, i.message))
            .collect());
    }
    let mut errors = Vec::new();
    let mut report = ApplyReport {
        index_path: index_rel.to_string(),
        ..ApplyReport::default()
    };

    for input in &req.upserts {
        let path = normalize_rel(ws, &input.path);
        let ctx = |m: String| format!("{path}: {m}");
        if path == index_rel {
            errors.push(ctx("the index cannot describe itself".into()));
            continue;
        }
        if ws.files.binary_search(&path).is_err() {
            errors.push(ctx("no such file in the workspace".into()));
            continue;
        }
        let Some(facts) = SourceFacts::read(ws, &path) else {
            errors.push(ctx("binary or unreadable files cannot be indexed".into()));
            continue;
        };
        if let Some(expected) = &input.source_sha {
            let exp = expected.trim().trim_start_matches('@').to_ascii_lowercase();
            if !exp.is_empty() && !facts.hash.starts_with(&exp) && !exp.starts_with(&facts.hash) {
                errors.push(ctx(format!(
                    "the file changed since you read it (read @{exp}, now @{}); re-read it and describe the current code",
                    facts.hash
                )));
                continue;
            }
        }
        let (layer, domain, importance, scale) = match parse_tags(&input.tags, false) {
            Ok(t) => t,
            Err(e) => {
                errors.push(ctx(e));
                continue;
            }
        };
        let computed = scale_for(facts.lines);
        if let Some(sc) = scale {
            if sc != computed {
                errors.push(ctx(format!(
                    "scale `{sc}` does not match {} lines; omit it and meta computes `{computed}`",
                    facts.lines
                )));
                continue;
            }
        }
        let clean = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        let entry = Entry {
            path: path.clone(),
            layer,
            domain,
            importance,
            scale: computed,
            hash: facts.hash.clone(),
            f: clean(&input.f),
            r: input
                .r
                .iter()
                .map(|x| normalize_rel(ws, x.trim()))
                .filter(|x| !x.is_empty() && x != "-")
                .collect(),
            a: input
                .a
                .iter()
                .map(|x| x.trim().trim_matches('`').to_string())
                .filter(|x| !x.is_empty() && x != "-")
                .collect(),
            s: input
                .s
                .as_deref()
                .map(clean)
                .filter(|x| !x.is_empty() && x != "-"),
            line: 0,
        };
        let errs = validate_entry(ws, &idx.dict, &entry, Some(&facts));
        if !errs.is_empty() {
            errors.extend(errs.into_iter().map(ctx));
            continue;
        }
        idx.entries.insert(path.clone(), entry);
        report.written.push(path);
    }

    for raw in &req.confirms {
        let path = normalize_rel(ws, raw);
        let Some(existing) = idx.entries.get(&path).cloned() else {
            errors.push(format!(
                "{path}: no entry to confirm; write one with `meta index set`"
            ));
            continue;
        };
        let Some(facts) = SourceFacts::read(ws, &path) else {
            errors.push(format!(
                "{path}: file is missing or unreadable; remove the entry instead"
            ));
            continue;
        };
        let mut e = existing;
        e.hash = facts.hash.clone();
        e.scale = scale_for(facts.lines);
        let errs = validate_entry(ws, &idx.dict, &e, Some(&facts));
        if !errs.is_empty() {
            errors.extend(errs.into_iter().map(|m| {
                format!("{path}: {m} (the entry no longer matches the code; rewrite it)")
            }));
            continue;
        }
        idx.entries.insert(path.clone(), e);
        report.confirmed.push(path);
    }

    for raw in &req.removes {
        let path = normalize_rel(ws, raw);
        if idx.entries.remove(&path).is_some() {
            report.removed.push(path);
        } else {
            errors.push(format!("{path}: no entry to remove"));
        }
    }

    if !errors.is_empty() {
        return Err(errors);
    }
    let rendered = idx.render();
    // Compare-and-swap on the index file: refuse to clobber a concurrent write.
    let now = std::fs::read(&index_abs).ok();
    if now != before {
        return Err(vec![format!(
            "{index_rel} changed while this batch was being validated; re-run the command"
        )]);
    }
    write_atomic(&index_abs, rendered.as_bytes()).map_err(|e| vec![e])?;
    Ok(report)
}

/// Write via a sibling temporary file and rename, so readers never observe a
/// half-written index.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| DEFAULT_INDEX.to_string());
    let tmp = dir.join(format!(".{name}.tmp-{}", std::process::id()));
    std::fs::write(&tmp, bytes).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("cannot replace {}: {e}", path.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "#META-INDEX 1
#layer K=Kernel F=Foundation
#domain G=General
#s-budget 9-1=50

== src/ ==
lib.rs [FG5T] @0123456789ab F: Crate root | R: - | A: - | S: -

== ./ ==
README.md [FG3T] @aaaaaaaaaaaa F: Explains the project | R: src/lib.rs | A: - | S: Keep the install line first
";

    #[test]
    fn parses_sections_dictionary_and_fields() {
        let idx = parse(SAMPLE);
        assert!(idx.issues.is_empty(), "{:?}", idx.issues);
        assert_eq!(idx.entries.len(), 2);
        let readme = &idx.entries["README.md"];
        assert_eq!(readme.r, vec!["src/lib.rs"]);
        assert_eq!(readme.s.as_deref(), Some("Keep the install line first"));
        let lib = &idx.entries["src/lib.rs"];
        assert_eq!(lib.tags(), "FG5T");
        assert_eq!(idx.dict.layer_name('K'), Some("Kernel"));
        assert_eq!(idx.dict.s_budget[9], 50);
        assert_eq!(idx.dict.s_budget[1], 50);
    }

    #[test]
    fn render_is_canonical_and_round_trips() {
        let idx = parse(SAMPLE);
        let out = idx.render();
        // Root section sorts before `src/`.
        assert!(out.find("== ./ ==").unwrap() < out.find("== src/ ==").unwrap());
        let again = parse(&out);
        assert_eq!(again.entries, {
            let mut e = idx.entries.clone();
            for v in e.values_mut() {
                v.line = 0;
            }
            for (k, v) in again.entries.iter() {
                e.get_mut(k).unwrap().line = v.line;
            }
            e
        });
        assert_eq!(parse(&out).render(), out);
    }

    #[test]
    fn malformed_lines_become_issues() {
        let idx = parse(
            "#META-INDEX 1\nstray [KG9T] @00 F: x\n== src/ ==\nbad line\nx.rs [KG] @00 F: x\n",
        );
        assert_eq!(idx.issues.len(), 3, "{:?}", idx.issues);
    }

    #[test]
    fn grounding_distinguishes_declared_referenced_prose_and_missing() {
        let facts = SourceFacts::from_text(
            "a.rs",
            "pub fn parse() {}\nconst LIMIT: usize = 3;\n// ghost_fn is only mentioned here\n"
                .to_string(),
        );
        assert_eq!(facts.ground("parse"), Grounding::Declared);
        assert_eq!(facts.ground("crate::a::parse()"), Grounding::Declared);
        assert_eq!(facts.ground("LIMIT"), Grounding::Referenced);
        assert_eq!(facts.ground("ghost_fn"), Grounding::Missing);
        assert_eq!(facts.ground("--json flag"), Grounding::Prose);
    }

    #[test]
    fn hash_ignores_line_endings_and_scale_buckets() {
        assert_eq!(content_hash("a\r\nb\n"), content_hash("a\nb\n"));
        assert_eq!(content_hash("x").len(), HASH_LEN);
        assert_eq!(scale_for(99), 'T');
        assert_eq!(scale_for(100), 'S');
        assert_eq!(scale_for(399), 'M');
        assert_eq!(scale_for(400), 'L');
    }

    #[test]
    fn tags_require_dictionary_shape() {
        assert_eq!(parse_tags("kg9", false).unwrap(), ('K', 'G', 9, None));
        assert!(parse_tags("KG0", false).is_err());
        assert!(parse_tags("KG9", true).is_err());
        assert_eq!(parse_tags("KG9L", true).unwrap().3, Some('L'));
    }
}
