//! `meta mcp`: a Model Context Protocol server over stdio (newline-delimited
//! JSON-RPC 2.0).
//!
//! Every tool runs the same `meta` binary as a subprocess, so the CLI and the
//! MCP surface share one implementation and one set of exit codes: an agent
//! that calls `meta_check` sees exactly what CI sees. stdout carries only
//! JSON-RPC; diagnostics go to stderr.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{json, Value};

pub const SERVER_NAME: &str = "meta-lang";
const PROTOCOLS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
/// Default chunk budget for whole-index delivery.
pub const DEFAULT_CHUNK_TOKENS: usize = 12_000;

const INSTRUCTIONS: &str = "meta-lang is this repository's deterministic harness. \
Start a session with `meta_map` (architecture, ADRs, formal models) and `meta_index_overview` \
(the Cognition Index: one line per file with its function, relations, API, and non-obvious \
constraints; follow next_cursor to the last chunk). Before editing a file call `meta_contract`. \
After editing, update the entries of the files you changed with `meta_index_update` (use \
`meta_index_plan` for the evidence and the source_sha) and finish only when `meta_check` passes. \
Never edit protected files, never weaken tests, and never re-stamp an index entry you have not re-read.";

pub struct Server {
    exe: PathBuf,
    spec: PathBuf,
    root: Option<PathBuf>,
}

impl Server {
    pub fn new(spec: &Path, root: Option<&Path>) -> Server {
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("meta"));
        Server {
            exe,
            spec: spec.to_path_buf(),
            root: root.map(Path::to_path_buf),
        }
    }

    pub fn serve_stdio(&self) -> std::io::Result<()> {
        let stdin = std::io::stdin();
        let mut stdout = std::io::stdout().lock();
        for line in stdin.lock().lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            if let Some(resp) = self.handle_line(&line) {
                writeln!(stdout, "{resp}")?;
                stdout.flush()?;
            }
        }
        Ok(())
    }

    /// Handle one JSON-RPC message; `None` for notifications.
    pub fn handle_line(&self, line: &str) -> Option<String> {
        let msg: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                return Some(
                    json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":format!("parse error: {e}")}})
                        .to_string(),
                )
            }
        };
        if let Value::Array(batch) = &msg {
            let out: Vec<Value> = batch.iter().filter_map(|m| self.handle(m)).collect();
            return (!out.is_empty()).then(|| Value::Array(out).to_string());
        }
        self.handle(&msg).map(|v| v.to_string())
    }

    fn handle(&self, msg: &Value) -> Option<Value> {
        let id = msg.get("id").cloned();
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        let id = id?; // notifications get no response
        let result = match method {
            "initialize" => Ok(self.initialize(&params)),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": tools() })),
            "tools/call" => self.call(&params),
            "resources/list" => Ok(json!({ "resources": [] })),
            "prompts/list" => Ok(json!({ "prompts": [] })),
            _ => Err((-32601, format!("method not found: {method}"))),
        };
        Some(match result {
            Ok(r) => json!({"jsonrpc":"2.0","id":id,"result":r}),
            Err((code, message)) => {
                json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
            }
        })
    }

    fn initialize(&self, params: &Value) -> Value {
        let requested = params
            .get("protocolVersion")
            .and_then(Value::as_str)
            .unwrap_or(PROTOCOLS[0]);
        let version = if PROTOCOLS.contains(&requested) {
            requested
        } else {
            PROTOCOLS[0]
        };
        json!({
            "protocolVersion": version,
            "capabilities": { "tools": { "listChanged": false } },
            "serverInfo": { "name": SERVER_NAME, "version": env!("CARGO_PKG_VERSION") },
            "instructions": INSTRUCTIONS,
        })
    }

    fn base_args(&self) -> Vec<String> {
        let mut v = vec!["--no-color".to_string()];
        v.push("--spec".into());
        v.push(self.spec.display().to_string());
        if let Some(r) = &self.root {
            v.push("--root".into());
            v.push(r.display().to_string());
        }
        v
    }

    fn run(&self, args: &[String], stdin: Option<&str>) -> (i32, String) {
        let mut cmd = Command::new(&self.exe);
        cmd.args(args)
            .env("NO_COLOR", "1")
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => return (2, format!("cannot start {}: {e}", self.exe.display())),
        };
        if let (Some(input), Some(mut pipe)) = (stdin, child.stdin.take()) {
            let _ = pipe.write_all(input.as_bytes());
        }
        match child.wait_with_output() {
            Ok(out) => {
                let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
                let err = String::from_utf8_lossy(&out.stderr);
                if !err.trim().is_empty() {
                    if !text.is_empty() && !text.ends_with('\n') {
                        text.push('\n');
                    }
                    text.push_str(err.trim_end());
                    text.push('\n');
                }
                (out.status.code().unwrap_or(2), text)
            }
            Err(e) => (2, format!("{} failed: {e}", self.exe.display())),
        }
    }

    /// Spec-positional commands (`meta check <spec>`) take the spec as an
    /// argument instead of `--spec`.
    fn spec_positional(&self, sub: &str, extra: &[String]) -> Vec<String> {
        let mut v = vec!["--no-color".to_string(), sub.to_string()];
        v.push(self.spec.display().to_string());
        if let Some(r) = &self.root {
            v.push("--root".into());
            v.push(r.display().to_string());
        }
        v.extend(extra.iter().cloned());
        v
    }

    fn call(&self, params: &Value) -> Result<Value, (i64, String)> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or((-32602, "missing tool name".to_string()))?;
        let args = params.get("arguments").cloned().unwrap_or(json!({}));
        let s = |k: &str| args.get(k).and_then(Value::as_str).map(str::to_string);
        let n = |k: &str| args.get(k).and_then(Value::as_u64);
        let strs = |k: &str| -> Vec<String> {
            match args.get(k) {
                Some(Value::Array(a)) => a
                    .iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect(),
                Some(Value::String(x)) => vec![x.clone()],
                _ => Vec::new(),
            }
        };
        let need = |k: &str| s(k).ok_or((-32602, format!("`{k}` is required")));

        let (code, text) = match name {
            "meta_map" => self.run(&self.spec_positional("map", &[]), None),
            "meta_contract" => {
                let mut a = vec!["--no-color".to_string(), "contract".into()];
                a.extend(strs("path"));
                a.extend(strs("paths"));
                if a.len() == 2 {
                    return Err((-32602, "`path` is required".into()));
                }
                a.push("--spec".into());
                a.push(self.spec.display().to_string());
                if let Some(r) = &self.root {
                    a.push("--root".into());
                    a.push(r.display().to_string());
                }
                self.run(&a, None)
            }
            "meta_check" => {
                let mut extra = vec!["--format".to_string(), "agent".into()];
                if let Some(only) = s("only") {
                    extra.push("--only".into());
                    extra.push(only);
                }
                if args.get("strict").and_then(Value::as_bool) == Some(true) {
                    extra.push("--strict".into());
                }
                if args.get("only_new").and_then(Value::as_bool) == Some(true) {
                    extra.push("--only-new".into());
                }
                if args.get("static_only").and_then(Value::as_bool) == Some(true) {
                    extra.push("--static-only".into());
                }
                self.run(&self.spec_positional("check", &extra), None)
            }
            "meta_verify" => self.run(
                &self.spec_positional("verify", &["--format".into(), "agent".into()]),
                None,
            ),
            "meta_mutate" => {
                let mut extra = vec!["--format".to_string(), "json".into()];
                if let Some(t) = s("target") {
                    extra.push("--target".into());
                    extra.push(t);
                }
                if let Some(m) = args.get("min_score").and_then(Value::as_f64) {
                    extra.push("--min-score".into());
                    extra.push(m.to_string());
                }
                if let Some(m) = n("max_mutants") {
                    extra.push("--max-mutants".into());
                    extra.push(m.to_string());
                }
                self.run(&self.spec_positional("mutate", &extra), None)
            }
            "meta_linearize" => {
                let mut a = vec!["--no-color".to_string(), "linearize".into()];
                a.push(self.spec.display().to_string());
                a.push(need("history")?);
                a.extend(["--format".to_string(), "json".into()]);
                if let Some(m) = s("machine") {
                    a.push("--machine".into());
                    a.push(m);
                }
                if let Some(m) = n("max_configs") {
                    a.push("--max-configs".into());
                    a.push(m.to_string());
                }
                self.run(&a, None)
            }
            "meta_sim" => {
                let mut extra = vec!["--format".to_string(), "json".into()];
                if let Some(m) = s("machine") {
                    extra.push("--machine".into());
                    extra.push(m);
                }
                if let Some(r) = n("runs") {
                    extra.push("--runs".into());
                    extra.push(r.to_string());
                }
                if let Some(st) = n("steps") {
                    extra.push("--steps".into());
                    extra.push(st.to_string());
                }
                if let Some(sd) = n("seed") {
                    extra.push("--seed".into());
                    extra.push(sd.to_string());
                }
                if let Some(obs) = s("observe") {
                    extra.push("--observe".into());
                    extra.push(obs);
                }
                if args.get("stop_on_hit").and_then(Value::as_bool) == Some(true) {
                    extra.push("--stop-on-hit".into());
                }
                self.run(&self.spec_positional("sim", &extra), None)
            }
            "meta_trace" => {
                let mut extra = vec!["--format".to_string(), "json".into()];
                if let Some(m) = s("machine") {
                    extra.push("--machine".into());
                    extra.push(m);
                }
                if let Some(steps) = s("steps") {
                    extra.push("--steps".into());
                    extra.push(steps);
                }
                if let Some(replay) = s("replay") {
                    extra.push("--replay".into());
                    extra.push(replay);
                }
                if let Some(sc) = s("scenario") {
                    extra.push("--scenario".into());
                    extra.push(sc);
                }
                if let Some(log) = s("validate_log") {
                    extra.push("--validate-log".into());
                    extra.push(log);
                }
                if let Some(ext) = n("extend") {
                    extra.push("--extend".into());
                    extra.push(ext.to_string());
                }
                self.run(&self.spec_positional("trace", &extra), None)
            }
            "meta_inspect" => {
                let mut a = vec!["--no-color".to_string(), "inspect".into(), need("id")?];
                if let Some(t) = n("max_tokens") {
                    a.push("--max-tokens".into());
                    a.push(t.to_string());
                }
                if args.get("snippets").and_then(Value::as_bool) == Some(true) {
                    a.push("--snippets".into());
                }
                a.push("--spec".into());
                a.push(self.spec.display().to_string());
                if let Some(r) = &self.root {
                    a.push("--root".into());
                    a.push(r.display().to_string());
                }
                self.run(&a, None)
            }
            "meta_reconcile" => {
                let mut extra = Vec::new();
                if let Some(gw) = n("git_window") {
                    extra.push("--git-window".into());
                    extra.push(gw.to_string());
                }
                self.run(&self.spec_positional("reconcile", &extra), None)
            }
            "meta_scan" => {
                let mut a = vec!["--no-color".to_string(), "scan".into()];
                if let Some(r) = &self.root {
                    a.push("--root".into());
                    a.push(r.display().to_string());
                }
                if let Some(sec) = s("section") {
                    a.push("--section".into());
                    a.push(sec);
                }
                if args.get("anchors").and_then(Value::as_bool) == Some(true) {
                    a.push("--anchors".into());
                    if let Some(p) = s("path") {
                        a.push("--path".into());
                        a.push(p);
                    }
                    if let Some(m) = s("match") {
                        a.push("--match".into());
                        a.push(m);
                    }
                }
                self.run(&a, None)
            }
            "meta_diff" => {
                let mut a = vec![
                    "--no-color".to_string(),
                    "diff".into(),
                    "--spec".into(),
                    self.spec.display().to_string(),
                ];
                if let Some(r) = &self.root {
                    a.push("--root".into());
                    a.push(r.display().to_string());
                }
                if let Some(b) = s("base") {
                    a.push("--base".into());
                    a.push(b);
                }
                if let Some(h) = s("head") {
                    a.push(h);
                }
                self.run(&a, None)
            }
            "meta_history" => {
                let mut a = vec![
                    "--no-color".to_string(),
                    "history".into(),
                    need("id")?,
                    "--spec".into(),
                    self.spec.display().to_string(),
                ];
                if let Some(r) = &self.root {
                    a.push("--root".into());
                    a.push(r.display().to_string());
                }
                if let Some(c) = n("commits") {
                    a.push("--commits".into());
                    a.push(c.to_string());
                }
                self.run(&a, None)
            }
            "meta_index_overview" => return Ok(self.overview(&args)),
            "meta_index_status" => self.index(&["status".into()], None),
            "meta_index_plan" => {
                let mut a = vec!["plan".to_string()];
                a.extend(strs("files"));
                a.push("--limit".into());
                a.push(n("limit").unwrap_or(10).to_string());
                self.index(&a, None)
            }
            "meta_index_update" => {
                let batch = json!({
                    "upsert": args.get("entries").cloned().unwrap_or(json!([])),
                    "confirm": args.get("confirm").cloned().unwrap_or(json!([])),
                    "remove": args.get("remove").cloned().unwrap_or(json!([])),
                });
                self.index(&["apply".into(), "-".into()], Some(&batch.to_string()))
            }
            "meta_index_search" => {
                let mut a = vec!["search".to_string(), need("query")?];
                if let Some(l) = n("limit") {
                    a.push("--limit".into());
                    a.push(l.to_string());
                }
                self.index(&a, None)
            }
            "meta_index_impact" => {
                let mut a = vec!["impact".to_string(), need("path")?];
                if let Some(d) = n("depth") {
                    a.push("--depth".into());
                    a.push(d.to_string());
                }
                self.index(&a, None)
            }
            other => return Err((-32602, format!("unknown tool `{other}`"))),
        };
        Ok(tool_result(code, text))
    }

    fn index(&self, sub: &[String], stdin: Option<&str>) -> (i32, String) {
        let mut a = vec!["index".to_string()];
        a.extend(self.base_args());
        a.extend(sub.iter().cloned());
        self.run(&a, stdin)
    }

    fn overview(&self, args: &Value) -> Value {
        let cursor = args.get("cursor").and_then(Value::as_u64).unwrap_or(0);
        let budget = args
            .get("max_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_CHUNK_TOKENS as u64)
            .clamp(2_000, 48_000);
        let expected = args
            .get("index_sha")
            .and_then(Value::as_str)
            .map(str::to_string);
        let fetch = |c: u64| {
            self.index(
                &[
                    "show".into(),
                    "--json".into(),
                    "--max-tokens".into(),
                    budget.to_string(),
                    "--cursor".into(),
                    c.to_string(),
                ],
                None,
            )
        };
        let (code, text) = fetch(cursor);
        if code != 0 {
            return tool_result(code, text);
        }
        let Ok(mut chunk) = serde_json::from_str::<Value>(&text) else {
            return tool_result(2, text);
        };
        let mut notice = String::new();
        let current = chunk
            .get("index_sha")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if let Some(exp) = expected.filter(|e| !e.is_empty() && *e != current) {
            if cursor != 0 {
                // The index changed mid-delivery: never mix two versions.
                let (code0, text0) = fetch(0);
                if code0 != 0 {
                    return tool_result(code0, text0);
                }
                if let Ok(c0) = serde_json::from_str::<Value>(&text0) {
                    chunk = c0;
                }
            }
            notice = format!(
                "NOTICE: the index changed during delivery (@{exp} -> @{current}); discard earlier chunks and restart from this chunk 0.\n"
            );
        }
        let cur = chunk.get("cursor").and_then(Value::as_u64).unwrap_or(0);
        let total = chunk.get("chunks").and_then(Value::as_u64).unwrap_or(1);
        let next = chunk.get("next_cursor").and_then(Value::as_u64);
        let body = chunk.get("text").and_then(Value::as_str).unwrap_or("");
        let footer = match next {
            Some(nx) => format!(
                "\n-- chunk {}/{} of the Cognition Index @{current}. Continue NOW with meta_index_overview {{\"cursor\": {nx}, \"index_sha\": \"{current}\"}} until the last chunk; partial delivery is not a complete picture.\n",
                cur + 1,
                total
            ),
            None => format!(
                "\n-- chunk {}/{} (last) of the Cognition Index @{current}. Delivery complete.\n",
                cur + 1,
                total
            ),
        };
        tool_result(0, format!("{notice}{body}{footer}"))
    }
}

fn tool_result(code: i32, text: String) -> Value {
    let text = if text.trim().is_empty() {
        format!("(no output, exit code {code})")
    } else {
        text
    };
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": code != 0,
    })
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": props, "required": required })
}

/// The tool catalogue. Names and schemas are part of the public contract.
pub fn tools() -> Vec<Value> {
    let entry_schema = json!({
        "type": "object",
        "properties": {
            "path": { "type": "string", "description": "Repository-relative file the entry describes." },
            "tags": { "type": "string", "description": "<Layer><Domain><Importance 1-9>, e.g. KG9; letters from the index dictionary. Scale is computed." },
            "f": { "type": "string", "description": "F: the file's responsibility in one clause." },
            "r": { "type": "array", "items": { "type": "string" }, "description": "R: repository paths that must be read together to change it safely (strong relations only)." },
            "a": { "type": "array", "items": { "type": "string" }, "description": "A: identifiers callers depend on; each must occur in the file." },
            "s": { "type": "string", "description": "S: non-obvious constraints that must not be broken, or '-'." },
            "source_sha": { "type": "string", "description": "Source hash from meta_index_plan; the write is refused if the file changed since." }
        },
        "required": ["path", "tags", "f"]
    });
    vec![
        json!({
            "name": "meta_map",
            "description": "System architecture map: components and their file ownership, allowed/forbidden dependencies, ADRs with rejected alternatives, formal models, requirements, and Cognition Index coverage. Read once at the start of a session.",
            "inputSchema": obj(json!({}), &[]),
            "annotations": { "readOnlyHint": true },
        }),
        json!({
            "name": "meta_contract",
            "description": "Edit contract for one or more files BEFORE editing: owning component, forbidden imports, locked signatures and @meta-label sections, governing ADRs, the file's Cognition Index entry, files that list it in R, and the command that verifies the change.",
            "inputSchema": obj(json!({
                "path": { "type": "string", "description": "File to edit (repository-relative)." },
                "paths": { "type": "array", "items": { "type": "string" } }
            }), &[]),
            "annotations": { "readOnlyHint": true },
        }),
        json!({
            "name": "meta_check",
            "description": "Run the full Quality Gate (formal proofs, architecture, locks, Cognition Index freshness, tests and commands) and return agent-formatted failures with fixes. A change is done only when this passes.",
            "inputSchema": obj(json!({
                "only": { "type": "string", "description": "Comma-separated requirement ids to run." },
                "strict": { "type": "boolean", "description": "Fail on warnings and expired/unused waivers too." },
                "only_new": { "type": "boolean", "description": "Report only newly introduced static failures vs base." },
                "static_only": { "type": "boolean", "description": "Skip slow exec checks for instant static feedback." }
            }), &[]),
        }),
        json!({
            "name": "meta_verify",
            "description": "Formally verify the spec (types, decision tables, state machines, LTL, Markov SLAs) without running commands.",
            "inputSchema": obj(json!({}), &[]),
            "annotations": { "readOnlyHint": true },
        }),
        json!({
            "name": "meta_mutate",
            "description": "Plant bugs in the spec's own guards, updates, tables and functions, and list the ones its claims do not catch (each with the shortest run that shows the difference). Exit 1 when the score is below `min_score`. Fix survivors by adding claims, never by lowering the score.",
            "inputSchema": obj(json!({
                "target": { "type": "string", "description": "Only this machine, decision table or function." },
                "min_score": { "type": "number", "minimum": 0, "maximum": 100, "description": "Percentage of planted bugs that must be caught (default 100)." },
                "max_mutants": { "type": "integer", "minimum": 1, "description": "Check at most this many, spread evenly (default 1000)." }
            }), &[]),
            "annotations": { "readOnlyHint": true },
        }),
        json!({
            "name": "meta_linearize",
            "description": "Decide whether a recorded concurrent history (JSON Lines, one call per line) is linearizable with a `machine` as the sequential specification. A failure names the first call that no order explains.",
            "inputSchema": obj(json!({
                "history": { "type": "string", "description": "Path to the recorded history." },
                "machine": { "type": "string", "description": "Machine name, when the spec has several." },
                "max_configs": { "type": "integer", "minimum": 1, "description": "Search budget; exit 2 (undecided) beyond it." }
            }), &["history"]),
            "annotations": { "readOnlyHint": true },
        }),
        json!({
            "name": "meta_sim",
            "description": "Run deterministic Monte Carlo simulations of a state machine with optional `reachable` goal observation (`--observe`, `--stop-on-hit`).",
            "inputSchema": obj(json!({
                "machine": { "type": "string", "description": "Machine name to simulate." },
                "runs": { "type": "integer", "minimum": 1, "description": "Number of independent random runs." },
                "steps": { "type": "integer", "minimum": 1, "description": "Maximum steps per run." },
                "seed": { "type": "integer", "minimum": 0, "description": "Deterministic PRNG seed." },
                "observe": { "type": "string", "description": "Named `reachable` goal to observe across runs." },
                "stop_on_hit": { "type": "boolean", "description": "Stop on the first run satisfying `observe` (exit 1 if never reached)." }
            }), &[]),
            "annotations": { "readOnlyHint": true },
        }),
        json!({
            "name": "meta_trace",
            "description": "Run a guided trace, strictly replay a `meta-trace/v1` file (`replay`), run a named `scenario`, or offline-validate a recorded `meta-machine/v1` log (`validate_log`).",
            "inputSchema": obj(json!({
                "machine": { "type": "string", "description": "Machine name to trace." },
                "steps": { "type": "string", "description": "Comma-separated action steps to execute." },
                "replay": { "type": "string", "description": "Path to a saved `meta-trace/v1` trace file to strictly replay." },
                "scenario": { "type": "string", "description": "Named `scenario` block inside the machine to run." },
                "validate_log": { "type": "string", "description": "Path to a recorded `meta-machine/v1` conformance log to validate offline." },
                "extend": { "type": "integer", "minimum": 0, "description": "Explore N additional steps beyond the trace." }
            }), &[]),
            "annotations": { "readOnlyHint": true },
        }),
        json!({
            "name": "meta_inspect",
            "description": "Inspect a component, ADR, requirement, or formal model within a token budget.",
            "inputSchema": obj(json!({
                "id": { "type": "string" },
                "max_tokens": { "type": "integer", "minimum": 200 },
                "snippets": { "type": "boolean", "description": "Include bounded source snippets for locked symbols and @meta-label sections." }
            }), &["id"]),
            "annotations": { "readOnlyHint": true },
        }),
        json!({
            "name": "meta_index_overview",
            "description": "Deliver the whole Cognition Index (one line per file: tags, F function, R relations, A api, S constraints) in chunks. Start with cursor 0 and keep calling with next_cursor and index_sha until the last chunk; if the index changes mid-delivery you are restarted at chunk 0.",
            "inputSchema": obj(json!({
                "cursor": { "type": "integer", "minimum": 0 },
                "max_tokens": { "type": "integer", "minimum": 2000, "maximum": 48000, "description": "Chunk budget (default 12000)." },
                "index_sha": { "type": "string", "description": "index_sha from the previous chunk." }
            }), &[]),
            "annotations": { "readOnlyHint": true },
            "_meta": { "anthropic/maxResultSizeChars": 200000 },
        }),
        json!({
            "name": "meta_index_status",
            "description": "Cognition Index drift: fresh, stale (source changed), missing, invalid (ungrounded A, dangling R, bad tags), and orphan entries, plus coverage and compression.",
            "inputSchema": obj(json!({}), &[]),
            "annotations": { "readOnlyHint": true },
        }),
        json!({
            "name": "meta_index_plan",
            "description": "Work queue of entries to write or refresh, with the evidence needed to author each one: source_sha, line count, public symbols, imports, importers, owning component, the current entry, and validation errors.",
            "inputSchema": obj(json!({
                "files": { "type": "array", "items": { "type": "string" }, "description": "Restrict to these files." },
                "limit": { "type": "integer", "minimum": 0, "description": "Maximum items (default 10, 0 = all)." }
            }), &[]),
            "annotations": { "readOnlyHint": true },
        }),
        json!({
            "name": "meta_index_update",
            "description": "Write, confirm, or remove Cognition Index entries as one all-or-nothing batch. Every entry is validated (dictionary tags, existing R paths, A identifiers that occur in the file, S budget) and bound to the current source hash. `confirm` re-binds entries you re-read and found still accurate.",
            "inputSchema": obj(json!({
                "entries": { "type": "array", "items": entry_schema },
                "confirm": { "type": "array", "items": { "type": "string" } },
                "remove": { "type": "array", "items": { "type": "string" } }
            }), &[]),
            "annotations": { "destructiveHint": false, "idempotentHint": true },
        }),
        json!({
            "name": "meta_index_search",
            "description": "Search Cognition Index entries; every term must match. Cheaper than grepping the source when you need to find where a responsibility lives.",
            "inputSchema": obj(json!({
                "query": { "type": "string" },
                "limit": { "type": "integer", "minimum": 1 }
            }), &["query"]),
            "annotations": { "readOnlyHint": true },
        }),
        json!({
            "name": "meta_index_impact",
            "description": "Which files to re-check when this file changes: reverse closure over authored R relations, code importers, and consumer components.",
            "inputSchema": obj(json!({
                "path": { "type": "string" },
                "depth": { "type": "integer", "minimum": 1, "maximum": 8 }
            }), &["path"]),
            "annotations": { "readOnlyHint": true },
        }),
        json!({
            "name": "meta_reconcile",
            "description": "Compare declared components against live source imports and Git co-change: file and public symbol coverage, divergences, absences, failing forbids, cohesion, and instability.",
            "inputSchema": obj(json!({
                "git_window": { "type": "integer", "minimum": 0, "description": "Git commits for cross-component co-change (default 300)." }
            }), &[]),
            "annotations": { "readOnlyHint": true },
        }),
        json!({
            "name": "meta_scan",
            "description": "Zero-config codebase scan (module groups, Tarjan cycles, external deps, Git churn hotspots, hidden temporal coupling) or paste-ready anchor recipes (`anchors: true`).",
            "inputSchema": obj(json!({
                "section": { "type": "string", "description": "Optional section filter: units, groups, cycles, one-way, external, hotspots, cochange." },
                "anchors": { "type": "boolean", "description": "Return paste-ready `lock symbol`, `lock label`, and `verified_by` snippets." },
                "path": { "type": "string", "description": "Path prefix filter when `anchors` is true." },
                "match": { "type": "string", "description": "Symbol/label substring filter when `anchors` is true." }
            }), &[]),
            "annotations": { "readOnlyHint": true },
        }),
        json!({
            "name": "meta_diff",
            "description": "Semantic contract diff of the spec and meta.lock against a Git base revision, classifying Breaking, Review Required, and Non-Breaking changes.",
            "inputSchema": obj(json!({
                "base": { "type": "string", "description": "Base Git revision (default HEAD)." },
                "head": { "type": "string", "description": "Optional head Git revision (default working tree)." }
            }), &[]),
            "annotations": { "readOnlyHint": true },
        }),
        json!({
            "name": "meta_history",
            "description": "Decision history and Git provenance for a component, ADR, or requirement (including rejected alternatives).",
            "inputSchema": obj(json!({
                "id": { "type": "string", "description": "Component, ADR, or requirement id." },
                "commits": { "type": "integer", "minimum": 1, "description": "Maximum Git commits to include." }
            }), &["id"]),
            "annotations": { "readOnlyHint": true },
        }),
    ]
}

/// Hosts `meta mcp install` can configure.
pub const INSTALL_TARGETS: [&str; 5] = ["claude-code", "cursor", "vscode", "codex", "all"];

/// Write project-level MCP configuration for a host. The command defaults to
/// `meta` on PATH, so the file is portable across machines and safe to commit.
pub fn install(
    root: &Path,
    target: &str,
    command: &str,
    spec_rel: &str,
) -> Result<Vec<String>, String> {
    let targets: Vec<&str> = if target == "all" {
        INSTALL_TARGETS[..4].to_vec()
    } else if INSTALL_TARGETS.contains(&target) {
        vec![target]
    } else {
        return Err(format!(
            "unknown MCP host `{target}`; expected one of: {}",
            INSTALL_TARGETS.join(", ")
        ));
    };
    let mut args = vec![json!("mcp")];
    if spec_rel != crate::driver::DEFAULT_SPEC {
        args.push(json!("--spec"));
        args.push(json!(spec_rel));
    }
    let mut done = Vec::new();
    for t in targets {
        match t {
            "claude-code" | "cursor" => {
                let rel = if t == "cursor" {
                    ".cursor/mcp.json"
                } else {
                    ".mcp.json"
                };
                let server = json!({ "command": command, "args": args });
                merge_json(&root.join(rel), &["mcpServers", SERVER_NAME], server)?;
                done.push(format!("{t}: registered `{SERVER_NAME}` in {rel}"));
            }
            "vscode" => {
                let rel = ".vscode/mcp.json";
                let server = json!({ "type": "stdio", "command": command, "args": args });
                merge_json(&root.join(rel), &["servers", SERVER_NAME], server)?;
                done.push(format!("vscode: registered `{SERVER_NAME}` in {rel}"));
            }
            "codex" => {
                let rel = ".codex/config.toml";
                let path = root.join(rel);
                let existing = std::fs::read_to_string(&path).unwrap_or_default();
                let header = format!("[mcp_servers.{SERVER_NAME}]");
                if existing.contains(&header) {
                    done.push(format!("codex: `{SERVER_NAME}` already present in {rel}"));
                    continue;
                }
                let arg_list = args
                    .iter()
                    .map(|a| a.to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                let mut text = existing;
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&format!(
                    "{header}\ncommand = {}\nargs = [{arg_list}]\n",
                    json!(command)
                ));
                write_file(&path, &text)?;
                done.push(format!("codex: registered `{SERVER_NAME}` in {rel}"));
            }
            _ => {}
        }
    }
    Ok(done)
}

fn write_file(path: &Path, text: &str) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    std::fs::write(path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

fn merge_json(path: &Path, keys: &[&str; 2], value: Value) -> Result<(), String> {
    let mut doc: Value = match std::fs::read_to_string(path) {
        Ok(t) if !t.trim().is_empty() => serde_json::from_str(&t)
            .map_err(|e| format!("{} is not valid JSON ({e}); fix it first", path.display()))?,
        _ => json!({}),
    };
    let root = doc
        .as_object_mut()
        .ok_or_else(|| format!("{} must contain a JSON object", path.display()))?;
    let servers = root
        .entry(keys[0])
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| format!("`{}` in {} must be an object", keys[0], path.display()))?;
    servers.insert(keys[1].to_string(), value);
    let text = serde_json::to_string_pretty(&doc).expect("json") + "\n";
    write_file(path, &text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server() -> Server {
        Server::new(Path::new("gate.meta"), None)
    }

    #[test]
    fn initialize_negotiates_protocol_and_lists_tools() {
        let s = server();
        let r = s
            .handle_line(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#)
            .unwrap();
        let v: Value = serde_json::from_str(&r).unwrap();
        assert_eq!(v["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(v["result"]["serverInfo"]["name"], SERVER_NAME);
        let r = s
            .handle_line(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#)
            .unwrap();
        let v: Value = serde_json::from_str(&r).unwrap();
        let names: Vec<&str> = v["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"meta_index_overview"));
        assert!(names.contains(&"meta_check"));
        assert!(names.contains(&"meta_reconcile"));
        assert!(names.contains(&"meta_scan"));
        assert!(names.contains(&"meta_diff"));
        assert!(names.contains(&"meta_history"));
        assert!(names.contains(&"meta_sim"));
        assert!(names.contains(&"meta_trace"));
        assert!(names.contains(&"meta_mutate"));
        assert!(names.contains(&"meta_linearize"));
        assert_eq!(names.len(), 19);
    }

    #[test]
    fn notifications_get_no_response_and_unknown_methods_error() {
        let s = server();
        assert!(s
            .handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
            .is_none());
        let r = s
            .handle_line(r#"{"jsonrpc":"2.0","id":3,"method":"nope"}"#)
            .unwrap();
        assert!(r.contains("-32601"));
        assert!(s.handle_line("{not json").unwrap().contains("-32700"));
    }

    #[test]
    fn install_merges_existing_configuration() {
        let dir = std::env::temp_dir().join(format!("meta-mcp-install-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(".mcp.json"),
            r#"{"mcpServers":{"other":{"command":"x"}}}"#,
        )
        .unwrap();
        install(&dir, "all", "meta", "gate.meta").unwrap();
        let v: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join(".mcp.json")).unwrap()).unwrap();
        assert_eq!(v["mcpServers"]["other"]["command"], "x");
        assert_eq!(v["mcpServers"][SERVER_NAME]["args"][0], "mcp");
        assert!(dir.join(".cursor/mcp.json").exists());
        assert!(dir.join(".vscode/mcp.json").exists());
        let toml = std::fs::read_to_string(dir.join(".codex/config.toml")).unwrap();
        assert!(toml.contains("[mcp_servers.meta-lang]"));
        // Idempotent.
        install(&dir, "codex", "meta", "gate.meta").unwrap();
        let again = std::fs::read_to_string(dir.join(".codex/config.toml")).unwrap();
        assert_eq!(toml, again);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
