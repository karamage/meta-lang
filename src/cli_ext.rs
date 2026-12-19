//! Extended CLI subcommands for Agentic Engineering & Architecture Intelligence:
//! `scan`, `reconcile`, `map`, `contract`, `inspect`, `history`, `diff`,
//! `setup`, `watch`, `doctor`, `doc`, `serve`, and extended `hook` commands.

use std::io::Read;
use std::path::{Path, PathBuf};

use clap::Args;

use meta_lang::doc;
use meta_lang::driver::{self, DEFAULT_SPEC};
use meta_lang::intel::{contract, diff, query, reconcile, scan};
use meta_lang::ops;
use meta_lang::report::{self, Format};
use meta_lang::serve::{self, ServeConfig};
use meta_lang::style::{paint, Tone};

use crate::{fail, SpecArgs, EXIT_ERROR, EXIT_FAIL, EXIT_PASS};

#[derive(Args)]
pub struct ScanArgs {
    /// Directory to scan (default: current directory).
    #[arg(long)]
    pub root: Option<PathBuf>,
    /// Show a specific section: units, groups, cycles, one-way, external, hotspots, cochange.
    #[arg(long)]
    pub section: Option<String>,
    /// Maximum rows per section (0 = unlimited).
    #[arg(long, default_value_t = 15)]
    pub limit: usize,
    /// Number of Git commits to inspect for churn & co-change (0 = disable).
    #[arg(long, default_value_t = 300)]
    pub git_window: usize,
    /// Print paste-ready `lock symbol`, `lock label`, and `verified_by` anchor recipes.
    #[arg(long)]
    pub anchors: bool,
    /// Filter `--anchors` to files matching this path prefix or substring.
    #[arg(long)]
    pub path: Option<String>,
    /// Filter `--anchors` to symbols/labels matching this substring.
    #[arg(long, name = "match")]
    pub name_match: Option<String>,
    /// Include non-public symbols in `--anchors`.
    #[arg(long)]
    pub internal: bool,
    /// Emit JSON.
    #[arg(long)]
    pub json: bool,
}

#[derive(Args)]
pub struct ReconcileArgs {
    #[command(flatten)]
    pub spec: SpecArgs,
    /// Number of Git commits for cross-component co-change (0 = disable).
    #[arg(long, default_value_t = 300)]
    pub git_window: usize,
    /// Emit JSON.
    #[arg(long)]
    pub json: bool,
}

#[derive(Args)]
pub struct MapArgs {
    #[command(flatten)]
    pub spec: SpecArgs,
    /// Emit Mermaid architecture diagram.
    #[arg(long)]
    pub mermaid: bool,
    /// Overlay live `forbids` violations onto `--mermaid` output.
    #[arg(long)]
    pub with_check: bool,
    /// Emit JSON.
    #[arg(long)]
    pub json: bool,
}

#[derive(Args)]
pub struct ContractArgs {
    /// One or more files to project edit contracts for (or `-` to read paths from stdin).
    #[arg(required = true)]
    pub files: Vec<String>,
    /// Input format when reading `-` from stdin: `lines` or `json` (NDJSON from `meta check --format ndjson`).
    #[arg(long, default_value = "lines", value_parser = ["lines", "json"])]
    pub stdin_format: String,
    /// Path to the spec.
    #[arg(long, default_value = DEFAULT_SPEC)]
    pub spec: PathBuf,
    /// Directory globs are relative to.
    #[arg(long)]
    pub root: Option<PathBuf>,
    /// Emit JSON.
    #[arg(long)]
    pub json: bool,
}

#[derive(Args)]
pub struct InspectArgs {
    /// Entity IDs to inspect (component, adr, req, machine, decision, law), or `-` for stdin.
    #[arg(required = true)]
    pub ids: Vec<String>,
    /// Input format when reading `-` from stdin: `lines` or `json`.
    #[arg(long, default_value = "lines", value_parser = ["lines", "json"])]
    pub stdin_format: String,
    /// Path to the spec.
    #[arg(long, default_value = DEFAULT_SPEC)]
    pub spec: PathBuf,
    /// Directory globs are relative to.
    #[arg(long)]
    pub root: Option<PathBuf>,
    /// Token budget (0 = unlimited).
    #[arg(long, default_value_t = 2500)]
    pub max_tokens: usize,
    /// Include bounded source snippets for locked symbols and `@meta-label` blocks.
    #[arg(long)]
    pub snippets: bool,
    /// Emit JSON.
    #[arg(long)]
    pub json: bool,
}

#[derive(Args)]
pub struct HistoryArgs {
    /// Entity IDs to inspect history for (component, adr, req), or `-` for stdin.
    #[arg(required = true)]
    pub ids: Vec<String>,
    /// Input format when reading `-` from stdin: `lines` or `json`.
    #[arg(long, default_value = "lines", value_parser = ["lines", "json"])]
    pub stdin_format: String,
    /// Path to the spec.
    #[arg(long, default_value = DEFAULT_SPEC)]
    pub spec: PathBuf,
    /// Directory globs are relative to.
    #[arg(long)]
    pub root: Option<PathBuf>,
    /// Maximum Git commits to display.
    #[arg(long, default_value_t = 20)]
    pub commits: usize,
    /// Emit JSON.
    #[arg(long)]
    pub json: bool,
}

#[derive(Args)]
pub struct DiffArgs {
    /// Base Git revision to compare against (default: HEAD).
    #[arg(long, default_value = "HEAD")]
    pub base: String,
    /// Optional target Git revision (default: working tree).
    pub head: Option<String>,
    /// Path to the spec.
    #[arg(long, default_value = DEFAULT_SPEC)]
    pub spec: PathBuf,
    /// Directory globs are relative to.
    #[arg(long)]
    pub root: Option<PathBuf>,
    /// Exit 1 if any breaking contract change is detected.
    #[arg(long)]
    pub fail_on_breaking: bool,
    /// Render as collapsible GitHub PR comment Markdown.
    #[arg(long)]
    pub pr_comment: bool,
    /// Emit JSON.
    #[arg(long)]
    pub json: bool,
}

#[derive(Args)]
pub struct SetupArgs {
    /// Path to the spec to create (default: gate.meta).
    #[arg(default_value = DEFAULT_SPEC)]
    pub spec: PathBuf,
    /// Repository root (default: current directory).
    #[arg(long)]
    pub root: Option<PathBuf>,
    /// Overwrite an existing spec or skill files.
    #[arg(long)]
    pub force: bool,
    /// Skip installing Agent Skills.
    #[arg(long)]
    pub no_skills: bool,
    /// Emit JSON summary.
    #[arg(long)]
    pub json: bool,
}

#[derive(Args)]
pub struct WatchArgs {
    #[command(flatten)]
    pub spec: SpecArgs,
    /// Git ref to diff against.
    #[arg(long)]
    pub base: Option<String>,
    /// Polling interval in milliseconds.
    #[arg(long, default_value_t = 250)]
    pub interval_ms: u64,
    /// Stream NDJSON events instead of human output.
    #[arg(long)]
    pub ndjson: bool,
    /// Run static & architecture checks only (skip slow `run` commands).
    #[arg(long)]
    pub static_only: bool,
    /// Stop after N events (useful for scripts and tests).
    #[arg(long, hide = true)]
    pub max_events: Option<usize>,
}

#[derive(Args)]
pub struct DoctorArgs {
    #[command(flatten)]
    pub spec: SpecArgs,
    /// Emit JSON.
    #[arg(long)]
    pub json: bool,
}

#[derive(Args)]
pub struct DocArgs {
    /// Topic to read (omit to list all offline topics).
    pub topic: Option<String>,
    /// Emit JSON.
    #[arg(long)]
    pub json: bool,
}

#[derive(Args)]
pub struct ServeArgs {
    #[command(flatten)]
    pub spec: SpecArgs,
    /// Bind address (default: 127.0.0.1).
    #[arg(long, default_value = "127.0.0.1")]
    pub host: String,
    /// Port to listen on (default: 5273; 0 = random).
    #[arg(long, default_value_t = 5273)]
    pub port: u16,
    /// Serve read-only JSON API only without the embedded Workbench UI.
    #[arg(long)]
    pub api_only: bool,
}

pub fn cmd_scan(a: ScanArgs, color_out: bool) -> u8 {
    let root = a.root.unwrap_or_else(|| PathBuf::from("."));
    if a.anchors {
        let recipes = scan::build_anchor_recipes(
            &root,
            a.path.as_deref(),
            a.name_match.as_deref(),
            a.internal,
        );
        if a.json {
            println!("{}", serde_json::to_string_pretty(&recipes).expect("json"));
        } else {
            print!("{}", scan::render_anchor_recipes(&recipes, color_out));
        }
        return EXIT_PASS;
    }
    let rep = scan::run(
        &root,
        &scan::ScanOptions {
            git_window: a.git_window,
            limit: a.limit,
            section: a.section.clone(),
        },
    );
    if a.json {
        println!("{}", serde_json::to_string_pretty(&rep).expect("json"));
    } else {
        print!(
            "{}",
            scan::render_human(&rep, a.section.as_deref(), color_out)
        );
    }
    EXIT_PASS
}

pub fn cmd_reconcile(a: ReconcileArgs, color_out: bool, color_err: bool) -> u8 {
    let (loaded, gate) = match load_and_compile(&a.spec.spec, a.spec.root.as_deref(), color_err) {
        Ok(x) => x,
        Err(code) => return code,
    };
    let rep = reconcile::run(&gate, &loaded.spec_rel, &loaded.root, a.git_window);
    if a.json {
        println!("{}", serde_json::to_string_pretty(&rep).expect("json"));
    } else {
        print!("{}", reconcile::render_human(&rep, color_out));
    }
    EXIT_PASS
}

pub fn cmd_map(a: MapArgs, color_err: bool) -> u8 {
    let (loaded, gate) = match load_and_compile(&a.spec.spec, a.spec.root.as_deref(), color_err) {
        Ok(x) => x,
        Err(code) => return code,
    };
    let m = query::build_map(&gate, &loaded.spec_rel, &loaded.root);
    if a.json {
        println!("{}", serde_json::to_string_pretty(&m).expect("json"));
    } else if a.mermaid {
        let violations = if a.with_check {
            let rec = reconcile::run(&gate, &loaded.spec_rel, &loaded.root, 0);
            rec.failing_forbids
                .into_iter()
                .map(|e| (e.from, e.to))
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        print!(
            "{}",
            query::render_map_mermaid_with_violations(&m, &violations)
        );
    } else {
        print!("{}", query::render_map_markdown(&m));
    }
    EXIT_PASS
}

fn expand_stdin_items(items: &[String], stdin_format: &str, json_keys: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    for item in items {
        if item != "-" {
            out.push(item.clone());
            continue;
        }
        let mut buf = String::new();
        let _ = std::io::stdin().read_to_string(&mut buf);
        for line in buf.lines() {
            let t = line.trim();
            if t.is_empty() {
                continue;
            }
            if stdin_format == "json" {
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(t) {
                    for &k in json_keys {
                        if let Some(s) = val.get(k).and_then(|v| v.as_str()) {
                            if !s.is_empty() && !out.iter().any(|x| x == s) {
                                out.push(s.to_string());
                            }
                            break;
                        }
                    }
                }
            } else if !out.iter().any(|x| x == t) {
                out.push(t.to_string());
            }
        }
    }
    out
}

pub fn cmd_contract(a: ContractArgs, color_err: bool) -> u8 {
    let (loaded, gate) = match load_and_compile(&a.spec, a.root.as_deref(), color_err) {
        Ok(x) => x,
        Err(code) => return code,
    };
    let targets = expand_stdin_items(&a.files, &a.stdin_format, &["file", "path"]);
    let contracts: Vec<_> = targets
        .iter()
        .map(|f| contract::build(&gate, &loaded.spec_rel, &loaded.root, f))
        .collect();
    if a.json {
        if contracts.len() == 1 {
            println!(
                "{}",
                serde_json::to_string_pretty(&contracts[0]).expect("json")
            );
        } else {
            println!(
                "{}",
                serde_json::to_string_pretty(&contracts).expect("json")
            );
        }
    } else {
        for (i, c) in contracts.iter().enumerate() {
            if i > 0 {
                println!("\n---\n");
            }
            print!("{}", contract::render_markdown(c));
        }
    }
    EXIT_PASS
}

pub fn cmd_inspect(a: InspectArgs, color_err: bool) -> u8 {
    let (loaded, gate) = match load_and_compile(&a.spec, a.root.as_deref(), color_err) {
        Ok(x) => x,
        Err(code) => return code,
    };
    let ids = expand_stdin_items(
        &a.ids,
        &a.stdin_format,
        &["entity", "req", "id", "component"],
    );
    let mut found = Vec::new();
    let mut missing = Vec::new();
    for id in &ids {
        match query::inspect_entity(&gate, id, a.max_tokens, a.snippets, &loaded.root) {
            Some(p) => found.push(p),
            None => missing.push(id.clone()),
        }
    }
    if found.is_empty() {
        return fail(
            &format!("no matching entity found for: {}", missing.join(", ")),
            color_err,
        );
    }
    if a.json {
        if found.len() == 1 {
            println!("{}", serde_json::to_string_pretty(&found[0]).expect("json"));
        } else {
            println!("{}", serde_json::to_string_pretty(&found).expect("json"));
        }
    } else {
        for (i, p) in found.iter().enumerate() {
            if i > 0 {
                println!("\n---\n");
            }
            print!("{}", p.markdown);
        }
    }
    if missing.is_empty() {
        EXIT_PASS
    } else {
        eprintln!(
            "{} not found: {}",
            paint("warning:", Tone::Warn, color_err),
            missing.join(", ")
        );
        EXIT_FAIL
    }
}

pub fn cmd_history(a: HistoryArgs, color_err: bool) -> u8 {
    let (loaded, gate) = match load_and_compile(&a.spec, a.root.as_deref(), color_err) {
        Ok(x) => x,
        Err(code) => return code,
    };
    let ids = expand_stdin_items(
        &a.ids,
        &a.stdin_format,
        &["entity", "req", "id", "component"],
    );
    let mut items = Vec::new();
    let mut missing = Vec::new();
    for id in &ids {
        match query::build_history(&gate, &loaded.spec_rel, &loaded.root, id, a.commits) {
            Some(h) => items.push(h),
            None => missing.push(id.clone()),
        }
    }
    if items.is_empty() {
        return fail(
            &format!("no matching entity found for: {}", missing.join(", ")),
            color_err,
        );
    }
    if a.json {
        if items.len() == 1 {
            println!("{}", serde_json::to_string_pretty(&items[0]).expect("json"));
        } else {
            println!("{}", serde_json::to_string_pretty(&items).expect("json"));
        }
    } else {
        for (i, h) in items.iter().enumerate() {
            if i > 0 {
                println!("\n---\n");
            }
            print!("{}", query::render_history_markdown(h));
        }
    }
    if missing.is_empty() {
        EXIT_PASS
    } else {
        EXIT_FAIL
    }
}

pub fn cmd_diff(a: DiffArgs, color_err: bool) -> u8 {
    let loaded = match driver::load(&a.spec, a.root.as_deref()) {
        Ok(l) => l,
        Err(e) => return fail(&e, color_err),
    };
    let rep = match diff::run(&loaded.root, &loaded.spec_rel, &a.base, a.head.as_deref()) {
        Ok(r) => r,
        Err(e) => return fail(&e, color_err),
    };
    if a.json {
        println!("{}", serde_json::to_string_pretty(&rep).expect("json"));
    } else if a.pr_comment {
        print!("{}", diff::render_pr_comment(&rep));
    } else {
        print!("{}", diff::render_human(&rep));
    }
    if a.fail_on_breaking && rep.breaking_count > 0 {
        EXIT_FAIL
    } else {
        EXIT_PASS
    }
}

pub fn cmd_setup(a: SetupArgs, color_out: bool, color_err: bool) -> u8 {
    let root = a.root.unwrap_or_else(|| PathBuf::from("."));
    match ops::run_setup(
        &root,
        &ops::SetupOptions {
            spec: a.spec,
            force: a.force,
            install_skills: !a.no_skills,
            json: a.json,
        },
        color_out,
    ) {
        Ok(_) => EXIT_PASS,
        Err(e) => fail(&e, color_err),
    }
}

pub fn cmd_watch(a: WatchArgs, color_out: bool, color_err: bool) -> u8 {
    match ops::run_watch(&ops::WatchOptions {
        spec: &a.spec.spec,
        root_override: a.spec.root.as_deref(),
        base: a.base,
        interval_ms: a.interval_ms,
        ndjson: a.ndjson,
        static_only: a.static_only,
        max_events: a.max_events,
        color: color_out,
    }) {
        Ok(()) => EXIT_PASS,
        Err(e) => fail(&e, color_err),
    }
}

pub fn cmd_doctor(a: DoctorArgs, color_out: bool) -> u8 {
    let rep = ops::run_doctor(&a.spec.spec, a.spec.root.as_deref());
    if a.json {
        println!("{}", serde_json::to_string_pretty(&rep).expect("json"));
    } else {
        print!("{}", ops::render_doctor(&rep, color_out));
    }
    if rep.healthy {
        EXIT_PASS
    } else {
        EXIT_FAIL
    }
}

pub fn cmd_doc(a: DocArgs, color_err: bool) -> u8 {
    match a.topic {
        None => {
            if a.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(doc::TOPICS).expect("json")
                );
            } else {
                print!("{}", doc::render_index());
            }
            EXIT_PASS
        }
        Some(slug) => match doc::find(&slug) {
            Some(t) => {
                if a.json {
                    println!("{}", serde_json::to_string_pretty(t).expect("json"));
                } else {
                    println!("{}", t.body);
                }
                EXIT_PASS
            }
            None => fail(
                &format!("unknown doc topic `{slug}`; run `meta doc` to list topics"),
                color_err,
            ),
        },
    }
}

pub fn cmd_serve(a: ServeArgs, color_out: bool, color_err: bool) -> u8 {
    let cfg = ServeConfig {
        spec: a.spec.spec,
        root: a.spec.root,
        host: a.host,
        port: a.port,
        api_only: a.api_only,
    };
    match serve::run_server(cfg, color_out) {
        Ok(()) => EXIT_PASS,
        Err(e) => fail(&e, color_err),
    }
}

pub fn cmd_claude_session_start(spec: &Path) -> u8 {
    let Ok(loaded) = driver::load(spec, None) else {
        return EXIT_PASS;
    };
    let compiled = loaded.compile();
    let Some(gate) = compiled.gate else {
        return EXIT_PASS;
    };
    let map = query::build_map(&gate, &loaded.spec_rel, &loaded.root);
    let md = query::render_map_markdown(&map);
    let index_block = session_index_block(&gate, &loaded.root);
    let payload = serde_json::json!({
        "hookSpecificOutput": {
            "hookEventName": "SessionStart",
            "additionalContext": format!(
                "{md}{index_block}\nBefore editing any file, run `meta contract <file>` to inspect its forbidden imports, locked symbols, governing ADRs, and Cognition Index entry. After editing, refresh the entries of the files you changed (`meta index plan`, then `meta index set`)."
            )
        }
    });
    println!("{payload}");
    EXIT_PASS
}

/// Deliver the whole Cognition Index at session start (and after compaction)
/// when it fits the budget; otherwise point at the chunked reader.
fn session_index_block(gate: &meta_lang::ir::Gate, root: &Path) -> String {
    const BUDGET_TOKENS: usize = 8_000;
    let scope = meta_lang::intel::index::resolve_scope(Some(gate), None);
    let Ok(text) = std::fs::read_to_string(root.join(&scope.index)) else {
        return String::new();
    };
    let tokens = meta_lang::intel::estimate_tokens(&text);
    if tokens <= BUDGET_TOKENS {
        format!(
            "\n## Cognition Index (`{}`, ~{tokens} tokens, delivered in full)\n```text\n{}```\n",
            scope.index, text
        )
    } else {
        format!(
            "\nThe Cognition Index `{}` (~{tokens} tokens) is too large to inject. Read all of it before working: `meta index show --max-tokens 12000 --cursor 0` and continue with each printed cursor (or MCP `meta_index_overview`).\n",
            scope.index
        )
    }
}

pub fn cmd_claude_post_tool_use(spec: &Path, base: Option<String>) -> u8 {
    let mut stdin_buf = String::new();
    let _ = std::io::stdin().read_to_string(&mut stdin_buf);
    let payload: serde_json::Value =
        serde_json::from_str(&stdin_buf).unwrap_or(serde_json::Value::Null);
    let session_id = payload
        .get("session_id")
        .and_then(|v| v.as_str())
        .unwrap_or("default");

    let Ok(loaded) = driver::load(spec, None) else {
        return EXIT_PASS;
    };
    let compiled = loaded.compile();
    let Some(gate) = compiled.gate else {
        let diag =
            report::render_diagnostics(&compiled.diagnostics, &loaded.src, Format::Agent, false);
        let out = serde_json::json!({
            "decision": "block",
            "reason": format!("meta-lang spec error:\n{diag}")
        });
        println!("{out}");
        return EXIT_PASS;
    };

    let rep = meta_lang::engine::run(
        &gate,
        &meta_lang::engine::Options {
            root: loaded.root.clone(),
            spec_rel: loaded.spec_rel.clone(),
            base,
            only: Vec::new(),
            fail_fast: false,
            allow_ruler_changes: false,
            strict: false,
            only_new: true,
            skip_exec: true,
            save_failure: None,
        },
    );

    let mut cur_keys: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for req in &rep.requirements {
        let rid = req.id.as_deref().unwrap_or("");
        for ch in &req.checks {
            if ch.status == meta_lang::engine::Status::Fail {
                if ch.findings.is_empty() {
                    cur_keys.insert(format!("{rid}|{}|{}", ch.kind, ch.summary));
                } else {
                    for f in &ch.findings {
                        cur_keys.insert(format!(
                            "{rid}|{}|{}|{}",
                            ch.kind,
                            f.file.as_deref().unwrap_or(""),
                            f.message
                        ));
                    }
                }
            }
        }
    }

    let state_path = post_tool_state_path(&loaded.root, session_id);
    let prev_keys: std::collections::BTreeSet<String> = std::fs::read_to_string(&state_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();

    let newly_introduced: Vec<&String> = cur_keys.difference(&prev_keys).collect();
    let _ = std::fs::write(
        &state_path,
        serde_json::to_string(&cur_keys).unwrap_or_default(),
    );

    if !newly_introduced.is_empty() {
        let reason = report::render(
            &rep,
            Format::Agent,
            &report::RenderOptions {
                color: false,
                verbose: false,
            },
        );
        let out = serde_json::json!({
            "decision": "block",
            "reason": reason
        });
        println!("{out}");
    } else if !prev_keys.is_empty() && cur_keys.is_empty() {
        let out = serde_json::json!({
            "hookSpecificOutput": {
                "hookEventName": "PostToolUse",
                "additionalContext": "meta-lang: all newly introduced static & architecture violations are now resolved."
            }
        });
        println!("{out}");
    }
    EXIT_PASS
}

fn post_tool_state_path(root: &Path, session_id: &str) -> PathBuf {
    let key = format!("{}::{session_id}", root.to_string_lossy());
    let digest = meta_lang::lock::hash_bytes(key.as_bytes());
    std::env::temp_dir().join(format!("meta-post-tool-{}.json", &digest[..16]))
}

pub fn cmd_hook_install(
    target: &str,
    spec: &Path,
    root_override: Option<&Path>,
    color_out: bool,
    color_err: bool,
) -> u8 {
    let root = root_override.map(Path::to_path_buf).unwrap_or_else(|| {
        spec.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf()
    });
    let spec_rel = spec
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(DEFAULT_SPEC);
    match ops::install_hooks(&root, target, spec_rel) {
        Ok(actions) => {
            for a in actions {
                println!("{} {a}", paint("ok", Tone::Ok, color_out));
            }
            EXIT_PASS
        }
        Err(e) => fail(&e, color_err),
    }
}

pub fn cmd_hook_uninstall(
    target: &str,
    root_override: Option<&Path>,
    color_out: bool,
    color_err: bool,
) -> u8 {
    let root = root_override.unwrap_or_else(|| Path::new("."));
    match ops::uninstall_hooks(root, target) {
        Ok(actions) => {
            if actions.is_empty() {
                println!("no meta-lang hooks found to remove");
            } else {
                for a in actions {
                    println!("{} {a}", paint("ok", Tone::Ok, color_out));
                }
            }
            EXIT_PASS
        }
        Err(e) => fail(&e, color_err),
    }
}

pub fn cmd_hook_status(root_override: Option<&Path>, as_json: bool, color_out: bool) -> u8 {
    let root = root_override.unwrap_or_else(|| Path::new("."));
    let st = ops::hook_status(root);
    if as_json {
        println!("{}", serde_json::to_string_pretty(&st).expect("json"));
    } else {
        let rows = [
            ("claude SessionStart", st.claude_session_start),
            ("claude PreToolUse", st.claude_guard),
            ("claude PostToolUse", st.claude_post_tool_use),
            ("claude Stop", st.claude_stop),
            ("git pre-commit", st.git_pre_commit),
        ];
        println!("{}", paint("meta hook status", Tone::Accent, color_out));
        for (name, on) in rows {
            let mark = if on {
                paint("✓ installed", Tone::Ok, color_out)
            } else {
                paint("- missing", Tone::Dim, color_out)
            };
            println!("  {name:<22} {mark}");
        }
    }
    EXIT_PASS
}

fn load_and_compile(
    spec: &Path,
    root: Option<&Path>,
    color_err: bool,
) -> Result<(driver::Loaded, meta_lang::ir::Gate), u8> {
    let loaded = driver::load(spec, root).map_err(|e| fail(&e, color_err))?;
    let compiled = loaded.compile();
    if compiled.has_errors() {
        eprint!(
            "{}",
            report::render_diagnostics(
                &compiled.diagnostics,
                &loaded.src,
                Format::Human,
                color_err
            )
        );
        return Err(EXIT_ERROR);
    }
    let gate = compiled.gate.ok_or(EXIT_ERROR)?;
    Ok((loaded, gate))
}

/// Write a [`meta_lang::verify::TraceRecord`] to disk in either `meta` (`meta-trace/v1`)
/// or experimental `itf` (ADR-015) format, refusing to overwrite existing files unless `force`.
pub fn write_trace_file(
    path: &Path,
    record: &meta_lang::verify::TraceRecord,
    trace_format: &str,
    force: bool,
    color_err: bool,
) -> Result<(), u8> {
    if path.exists() && !force {
        return Err(fail(
            &format!(
                "refusing to overwrite existing trace file `{}` (pass `--force` to overwrite)",
                path.display()
            ),
            color_err,
        ));
    }
    let payload = match trace_format {
        "meta" => record.to_json_pretty(),
        "itf" => match meta_lang::emit::itf::trace_to_itf_json(record) {
            Ok(s) => s,
            Err(e) => return Err(fail(&e, color_err)),
        },
        other => {
            return Err(fail(
                &format!("unknown trace format `{other}` (expected `meta` or `itf`)"),
                color_err,
            ));
        }
    };
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                return Err(fail(
                    &format!("cannot create directory `{}`: {e}", parent.display()),
                    color_err,
                ));
            }
        }
    }
    if let Err(e) = std::fs::write(path, payload) {
        return Err(fail(
            &format!("cannot write trace file `{}`: {e}", path.display()),
            color_err,
        ));
    }
    let kind_note = if trace_format == "itf" {
        " (experimental ITF)"
    } else {
        ""
    };
    eprintln!(
        "{} trace{} ({} step(s)) -> {}",
        paint("wrote", Tone::Ok, color_err),
        kind_note,
        record.steps.len(),
        path.display()
    );
    Ok(())
}

/// Strictly replay a `meta-trace/v1` file against a spec (`meta trace --replay FILE`).
pub fn run_replay_cli(
    loaded: &driver::Loaded,
    model: &meta_lang::sema::SemanticModel,
    machine_filter: Option<&str>,
    replay_path: &Path,
    format: &str,
    color_out: bool,
    color_err: bool,
) -> u8 {
    let raw = match std::fs::read_to_string(replay_path) {
        Ok(t) => t,
        Err(e) => {
            return fail(
                &format!("cannot read trace file `{}`: {e}", replay_path.display()),
                color_err,
            )
        }
    };
    let record = match meta_lang::verify::parse_trace_record(&raw) {
        Ok(r) => r,
        Err(e) => return fail(&e, color_err),
    };
    if let Some(wanted_machine) = machine_filter {
        if record.machine != wanted_machine {
            return fail(
                &format!(
                    "trace file targets machine `{}`, which does not match `--machine {wanted_machine}`",
                    record.machine
                ),
                color_err,
            );
        }
    }
    let target = model
        .machines
        .iter()
        .find(|(_, m)| m.name.name == record.machine);
    let Some((req_id, mac)) = target else {
        return fail(
            &format!(
                "no `machine` named `{}` found in spec `{}`",
                record.machine, loaded.spec_rel
            ),
            color_err,
        );
    };
    let digest = loaded.spec_digest(model);
    let rep = match meta_lang::verify::replay_trace_record(
        &record,
        mac,
        req_id.as_deref(),
        model,
        &digest,
    ) {
        Ok(r) => r,
        Err(e) => return fail(&e.0, color_err),
    };

    if format == "json" {
        println!(
            "{}",
            serde_json::to_string_pretty(&rep).expect("serializes")
        );
    } else {
        let header_tone = if rep.exit_code() == 0 {
            Tone::Ok
        } else {
            Tone::Error
        };
        let status_label = match (rep.matched, &rep.outcome) {
            (true, meta_lang::verify::TraceOutcome::GoalReached { goal }) => {
                format!("REPLAY MATCHED (goal `{goal}` reached)")
            }
            (true, meta_lang::verify::TraceOutcome::Completed) => "REPLAY MATCHED".to_string(),
            (true, meta_lang::verify::TraceOutcome::Violation { code, .. }) => {
                format!("REPLAY REPRODUCED VIOLATION [{code}]")
            }
            (true, meta_lang::verify::TraceOutcome::EvalError { code, .. }) => {
                format!("REPLAY REPRODUCED EVAL ERROR [{code}]")
            }
            (false, _) => "REPLAY MISMATCH".to_string(),
        };
        println!(
            "{} machine `{}` ({} step(s))",
            paint(&status_label, header_tone, color_out),
            rep.machine,
            rep.steps_replayed
        );
        println!("  state 0 (init): {}", rep.init);
        for (i, st) in rep.steps.iter().enumerate() {
            println!(
                "  step  {}:        {}",
                i + 1,
                paint(&st.action, Tone::Accent, color_out)
            );
            println!("  state {}:        {}", i + 1, st.state);
            if !st.diff.is_empty() {
                println!(
                    "                  {}",
                    paint(&format!("Δ {}", st.diff.join(", ")), Tone::Dim, color_out)
                );
            }
        }
        if let Some(m) = &rep.mismatch {
            println!("  {} {m}", paint("mismatch:", Tone::Error, color_out));
        }
        match &rep.outcome {
            meta_lang::verify::TraceOutcome::Violation { code, message, .. } => {
                println!(
                    "  {} [{code}] {message}",
                    paint("outcome:", Tone::Error, color_out)
                );
            }
            meta_lang::verify::TraceOutcome::EvalError { code, message, .. } => {
                println!(
                    "  {} [{code}] {message}",
                    paint("error:", Tone::Error, color_out)
                );
            }
            _ => {}
        }
    }
    rep.exit_code()
}

/// Emit a `scenario` block draft to stdout from a saved `meta-trace/v1` trace file.
pub fn run_emit_scenario_cli(path: &Path, color_err: bool) -> u8 {
    let raw = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => return fail(&format!("cannot read `{}`: {e}", path.display()), color_err),
    };
    let record = match meta_lang::verify::parse_trace_record(&raw) {
        Ok(r) => r,
        Err(e) => return fail(&e, color_err),
    };
    let name = match &record.outcome {
        meta_lang::verify::TraceOutcome::GoalReached { goal } => format!("Reaches{goal}"),
        _ => format!("Replay{}", record.machine),
    };
    match meta_lang::verify::render_scenario_draft(&record, &name) {
        Ok(s) => {
            print!("{s}");
            EXIT_PASS
        }
        Err(e) => fail(&e, color_err),
    }
}

/// Offline-validate a recorded `meta-machine/v1` request/response log without
/// spawning any external process (`meta trace --validate-log FILE`).
pub fn run_validate_log_cli(
    model: &meta_lang::sema::SemanticModel,
    machine_filter: Option<&str>,
    log_path: &Path,
    format: &str,
    color_out: bool,
    color_err: bool,
) -> u8 {
    let raw = match std::fs::read_to_string(log_path) {
        Ok(t) => t,
        Err(e) => {
            return fail(
                &format!("cannot read log file `{}`: {e}", log_path.display()),
                color_err,
            )
        }
    };
    let hinted_machine = serde_json::from_str::<serde_json::Value>(&raw)
        .ok()
        .and_then(|v| {
            v.get("machine")
                .or_else(|| v.pointer("/request/machine"))
                .and_then(|s| s.as_str())
                .map(str::to_string)
        });
    let target_name = machine_filter.or(hinted_machine.as_deref());
    let mac = model
        .machines
        .iter()
        .map(|(_, m)| m)
        .find(|m| target_name.is_none_or(|n| m.name.name == n));
    let Some(mac) = mac else {
        return fail("no matching `machine` found in spec", color_err);
    };
    let rep = match meta_lang::engine::log_validate::validate_offline_log(&raw, mac, model) {
        Ok(r) => r,
        Err(e) => return fail(&e, color_err),
    };
    if format == "json" {
        println!(
            "{}",
            serde_json::to_string_pretty(&rep).expect("serializes")
        );
    } else if rep.conformed {
        println!(
            "{} machine `{}` conformed on {} logged step(s)",
            paint("PASS", Tone::Ok, color_out),
            rep.machine,
            rep.steps_checked
        );
        for line in &rep.steps {
            println!("  {line}");
        }
    } else {
        println!(
            "{} machine `{}` diverged from the spec at step {}",
            paint("FAIL", Tone::Error, color_out),
            rep.machine,
            rep.failed_step.unwrap_or(0)
        );
        if let Some(reason) = &rep.reason {
            println!("  {reason}");
        }
        for line in &rep.steps {
            println!("  {line}");
        }
    }
    if rep.conformed {
        EXIT_PASS
    } else {
        EXIT_FAIL
    }
}

/// Execute a named `scenario` declared on a machine (`meta trace --scenario NAME`).
pub fn run_scenario_cli(
    model: &meta_lang::sema::SemanticModel,
    machine_filter: Option<&str>,
    scenario_name: &str,
    format: &str,
    color_out: bool,
    color_err: bool,
) -> u8 {
    let candidates: Vec<_> = model
        .machines
        .iter()
        .map(|(_, m)| m)
        .filter(|m| machine_filter.is_none_or(|n| m.name.name == n))
        .collect();
    if candidates.is_empty() {
        return fail("no matching `machine` found in spec", color_err);
    }
    let mac = candidates
        .iter()
        .copied()
        .find(|m| m.scenarios.iter().any(|s| s.name.name == scenario_name))
        .unwrap_or(candidates[0]);
    let rep =
        match meta_lang::verify::machine::scenario::run_named_scenario(mac, model, scenario_name) {
            Ok(r) => r,
            Err(e) => return fail(&e, color_err),
        };
    if format == "json" {
        println!(
            "{}",
            serde_json::to_string_pretty(&rep).expect("serializes")
        );
    } else if rep.passed {
        println!(
            "{} scenario `{}` on machine `{}` ({} step(s))",
            paint("PASS", Tone::Ok, color_out),
            rep.scenario,
            rep.machine,
            rep.steps_executed
        );
        println!("  state 0 (init): {}", rep.init);
        for (i, st) in rep.trace.iter().enumerate() {
            println!(
                "  step  {}:        {}",
                i + 1,
                paint(&st.action, Tone::Accent, color_out)
            );
            println!("  state {}:        {}", i + 1, st.state);
        }
    } else {
        println!(
            "{} scenario `{}` on machine `{}`",
            paint("FAIL", Tone::Error, color_out),
            rep.scenario,
            rep.machine
        );
        if let Some(f) = &rep.failure {
            println!("  {f}");
        }
        if let Some(exp) = &rep.expected {
            println!("  expected:     {exp}");
        }
        if let Some(act) = &rep.actual_state {
            println!("  actual state: {act}");
        }
    }
    if rep.passed {
        EXIT_PASS
    } else {
        EXIT_FAIL
    }
}

/// Report an exporter's coverage: a summary on stderr when something was left
/// out, the JSON file when asked, and exit 2 when completeness was required
/// but not met (including when there was nothing to translate).
pub fn finish_coverage(
    cov: &meta_lang::emit::coverage::Coverage,
    out: Option<&Path>,
    require_complete: bool,
    color_err: bool,
) -> Option<u8> {
    if let Some(path) = out {
        let json = serde_json::to_string_pretty(cov).expect("coverage serializes") + "\n";
        if let Err(e) = std::fs::write(path, json) {
            return Some(fail(
                &format!("cannot write {}: {e}", path.display()),
                color_err,
            ));
        }
    }
    if cov.skipped > 0 || require_complete {
        let tone = if cov.complete { Tone::Ok } else { Tone::Warn };
        eprintln!("{} {}", paint("coverage:", tone, color_err), cov.summary());
    }
    if !require_complete || cov.complete {
        return None;
    }
    if cov.required == 0 {
        eprintln!(
            "{} `--require-complete`: the spec has no condition that {} expresses",
            paint("error:", Tone::Error, color_err),
            cov.target
        );
    }
    for item in cov.missing() {
        let owner = item
            .machine
            .as_deref()
            .map(|m| format!("{m}."))
            .unwrap_or_default();
        eprintln!(
            "{} {} `{owner}{}` not translated: {}",
            paint("error:", Tone::Error, color_err),
            item.kind,
            item.name,
            item.reason.as_deref().unwrap_or("unknown")
        );
    }
    Some(EXIT_ERROR)
}
