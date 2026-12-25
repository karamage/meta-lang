mod cli_ext;
mod cli_index;
mod cli_proof;

use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};

use meta_lang::driver::{self, DEFAULT_SPEC};
use meta_lang::emit::{self, Emit};
use meta_lang::engine::{self, Options};
use meta_lang::hook::{self, Guard};
use meta_lang::report::{self, Format, RenderOptions};
use meta_lang::style::{paint, Tone};
use meta_lang::{fmt, init, lock, lsp};

pub(crate) const EXIT_PASS: u8 = 0;
pub(crate) const EXIT_FAIL: u8 = 1;
pub(crate) const EXIT_ERROR: u8 = 2;

#[derive(Parser)]
#[command(
    name = "meta",
    version,
    about = "Formally verify specifications and compile them into deterministic Quality Gates.",
    long_about = "meta-lang is a formal specification language that verifies your spec first\n\
                  (refinement types, algebraic laws, exhaustive/conflict-free decision tables,\n\
                  concurrent state machines with full LTL + possibly + symmetry reduction,\n\
                  and exact Markov chain probability/latency SLAs) and compiles it directly\n\
                  into an executable Quality Gate for your codebase, CI, and AI coding agents.",
    after_help = "Exit codes: 0 = verified / gate passed, 1 = gate failed, 2 = spec or usage error.\n\
                  Docs: https://github.com/karamage/meta-lang"
)]
struct Cli {
    /// When to use colors: auto, always or never (auto honors NO_COLOR).
    #[arg(long, global = true, default_value = "auto", value_parser = ["auto", "always", "never"])]
    color: String,

    /// Shorthand for --color never.
    #[arg(long, global = true)]
    no_color: bool,

    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Formally verify types, laws, decision tables, and state machines without running commands.
    Verify(VerifyArgs),
    /// Run randomized Monte Carlo simulations of state machines to hunt bugs at scale.
    Sim(SimArgs),
    /// Replay a guided trace step-by-step and optionally fan out N steps ahead.
    Trace(TraceArgs),
    /// Mutation-test the spec: plant small bugs in it and list the ones no invariant, law or property catches.
    Mutate(cli_proof::MutateArgs),
    /// Check a recorded concurrent history (JSON Lines) for linearizability against a machine.
    Linearize(cli_proof::LinearizeArgs),
    /// Formally verify the spec, compile it, and execute the full Quality Gate.
    Check(CheckArgs),
    /// Compile the spec and emit derived artifacts (markdown, tla, smt2, html, workbench, scaffold-py|ts|go|rust, agent-prompt, json, plan, github-actions).
    Compile(CompileArgs),
    /// Scan a repository's module graph, cycles, one-way boundaries, hotspots & Git co-change (no spec needed).
    Scan(cli_ext::ScanArgs),
    /// Reconcile declared components/boundaries against live imports & Git co-change.
    Reconcile(cli_ext::ReconcileArgs),
    /// Print the system architecture map from the compiled spec (or --mermaid).
    Map(cli_ext::MapArgs),
    /// Print per-file edit obligations (forbidden imports, locked symbols, ADRs, verifiers) before editing.
    Contract(cli_ext::ContractArgs),
    /// Cognition Index: agent-authored, hash-bound, grounded one-line-per-file system knowledge.
    Index(cli_index::IndexArgs),
    /// Inspect any component, ADR, requirement, or formal model within a token budget.
    Inspect(cli_ext::InspectArgs),
    /// Show decision rationale, rejected alternatives, and Git provenance for an entity.
    History(cli_ext::HistoryArgs),
    /// Structured semantic diff of gate.meta & meta.lock across revisions (with --pr-comment).
    Diff(cli_ext::DiffArgs),
    /// Interactive brownfield onboarding: scan repo, bootstrap gate.meta, install Agent Skills & handoff prompt.
    Setup(cli_ext::SetupArgs),
    /// Continuously watch workspace changes and stream live gate transitions.
    Watch(cli_ext::WatchArgs),
    /// Run read-only repository & toolchain health diagnostics.
    Doctor(cli_ext::DoctorArgs),
    /// Read offline reference guides (overview, onboarding, components, decisions, models, index, workflow, rules).
    Doc(cli_ext::DocArgs),
    /// Launch the live local Workbench UI & read-only JSON API.
    Serve(cli_ext::ServeArgs),
    /// Start the built-in Language Server Protocol (JSON-RPC 2.0) server over stdio.
    Lsp,
    /// Start the Model Context Protocol server over stdio, or `meta mcp install <host>` to register it.
    Mcp(McpArgs),
    /// Pin the spec, protected files, locked symbols, and `@meta-label` sections in meta.lock.
    Lock(LockArgs),
    /// Format .meta files canonically.
    Fmt(FmtArgs),
    /// Create a starter gate.meta for this project.
    Init(InitArgs),
    /// Agent & Git hook integrations (Claude Code, git pre-commit).
    #[command(subcommand)]
    Hook(HookCmd),
}

#[derive(Args)]
struct McpArgs {
    /// Spec the tools operate on.
    #[arg(long, default_value = DEFAULT_SPEC, global = true)]
    spec: PathBuf,
    /// Repository root (default: the spec's directory).
    #[arg(long, global = true)]
    root: Option<PathBuf>,
    #[command(subcommand)]
    action: Option<McpAction>,
}

#[derive(Subcommand)]
enum McpAction {
    /// Register the server in project MCP config: claude-code (.mcp.json), cursor, vscode, codex, or all.
    Install {
        #[arg(value_parser = meta_lang::mcp::INSTALL_TARGETS)]
        target: String,
        /// Use this binary's absolute path instead of `meta` on PATH (not portable across machines).
        #[arg(long)]
        absolute: bool,
    },
    /// List the tools the server exposes.
    Tools,
}

#[derive(Args)]
pub struct SpecArgs {
    /// Path to the spec.
    #[arg(default_value = DEFAULT_SPEC)]
    pub spec: PathBuf,
    /// Directory globs are relative to (default: the spec's directory).
    #[arg(long)]
    pub root: Option<PathBuf>,
}

#[derive(Args)]
struct VerifyArgs {
    #[command(flatten)]
    spec: SpecArgs,
    /// Output format: human, agent, json, github or sarif.
    #[arg(long, short, default_value = "human", value_parser = parse_format)]
    format: Format,
    /// Override `verify { depth N }` for every machine in this run.
    #[arg(long)]
    depth: Option<usize>,
    /// Override `verify { max_states N }` for every machine in this run.
    #[arg(long)]
    max_states: Option<usize>,
    /// Override `verify { threads N }` for every machine in this run.
    #[arg(long)]
    threads: Option<usize>,
    /// Override `verify { crashes true|false }` for every machine in this run.
    #[arg(long)]
    crashes: Option<bool>,
    /// Target machine when saving a trace with `--trace-out`.
    #[arg(long, short)]
    machine: Option<String>,
    /// Named `reachable` goal to extract a shortest witness trace for (`--trace-out`).
    #[arg(long)]
    goal: Option<String>,
    /// Write the extracted witness or counterexample trace to FILE.
    #[arg(long)]
    trace_out: Option<PathBuf>,
    /// Format for `--trace-out`: `meta` (`meta-trace/v1`, default) or `itf` (experimental ADR-015).
    #[arg(long, default_value = "meta", value_parser = ["meta", "itf"])]
    trace_format: String,
    /// Allow overwriting an existing `--trace-out` file.
    #[arg(long)]
    force: bool,
}

#[derive(Args)]
struct SimArgs {
    #[command(flatten)]
    spec: SpecArgs,
    /// Specific machine to simulate (default: all machines in the spec).
    #[arg(long, short)]
    machine: Option<String>,
    /// Number of independent random runs.
    #[arg(long, default_value_t = 200)]
    runs: usize,
    /// Maximum steps per run.
    #[arg(long, default_value_t = 50)]
    steps: usize,
    /// Deterministic PRNG seed.
    #[arg(long, default_value_t = 2026)]
    seed: u64,
    /// Observe a named `reachable` goal across runs without altering the PRNG stream.
    #[arg(long)]
    observe: Option<String>,
    /// Stop on the first run that satisfies `--observe` (exit 1 if never reached).
    #[arg(long)]
    stop_on_hit: bool,
    /// Save the first observed witness or violation trace to FILE.
    #[arg(long)]
    trace_out: Option<PathBuf>,
    /// Format for `--trace-out`: `meta` (`meta-trace/v1`, default) or `itf` (experimental ADR-015).
    #[arg(long, default_value = "meta", value_parser = ["meta", "itf"])]
    trace_format: String,
    /// Allow overwriting an existing `--trace-out` file.
    #[arg(long)]
    force: bool,
    /// Output format: human or json.
    #[arg(long, short, default_value = "human", value_parser = ["human", "json"])]
    format: String,
}

#[derive(Args)]
struct TraceArgs {
    #[command(flatten)]
    spec: SpecArgs,
    /// Specific machine to trace (default: first machine in the spec).
    #[arg(long, short)]
    machine: Option<String>,
    /// Comma- or newline-separated action labels to replay (e.g. "deposit(amount: 100), release()").
    #[arg(long, short, conflicts_with = "replay")]
    steps: Option<String>,
    /// Read trace steps from a file (one per line; `#` lines are comments).
    #[arg(long, short = 'F', conflicts_with = "replay")]
    file: Option<PathBuf>,
    /// Explore N additional steps after the trace finishes and list enabled continuations.
    #[arg(long, default_value_t = 0, conflicts_with = "replay")]
    extend: usize,
    /// Strictly replay a saved `meta-trace/v1` file and verify every step, state, and outcome.
    #[arg(long)]
    replay: Option<PathBuf>,
    /// Convert a saved `meta-trace/v1` file into a `scenario` block draft on stdout.
    #[arg(long)]
    emit_scenario: Option<PathBuf>,
    /// Offline-validate a recorded `meta-machine/v1` JSON log against the model without running any external process.
    #[arg(long, conflicts_with_all = ["steps", "file", "extend", "replay", "scenario"])]
    validate_log: Option<PathBuf>,
    /// Execute a named `scenario` declared inside the machine.
    #[arg(long, conflicts_with_all = ["steps", "file", "extend", "replay"])]
    scenario: Option<String>,
    /// Output format: human or json.
    #[arg(long, short, default_value = "human", value_parser = ["human", "json"])]
    format: String,
}

#[derive(Args)]
struct CheckArgs {
    #[command(flatten)]
    spec: SpecArgs,
    /// Output format: human, agent, json, github, sarif or ndjson.
    #[arg(long, short, default_value = "human", value_parser = parse_format)]
    format: Format,
    /// Git ref to diff against (overrides the spec's `base`).
    #[arg(long)]
    base: Option<String>,
    /// Only run these requirement ids (the integrity check always runs).
    #[arg(long, value_delimiter = ',')]
    only: Vec<String>,
    /// Stop at the first failing check.
    #[arg(long)]
    fail_fast: bool,
    /// Show passing checks too.
    #[arg(long, short)]
    verbose: bool,
    /// Downgrade changes to protected files to warnings (for humans editing the gate).
    #[arg(long)]
    allow_ruler_changes: bool,
    /// Fail on warnings and expired/unused waivers too (recommended in CI).
    #[arg(long)]
    strict: bool,
    /// Report only newly introduced static failures relative to `--base`.
    #[arg(long)]
    only_new: bool,
    /// Skip slow exec checks (`run`, `cases`, `forall`, conformance) for instant static feedback.
    #[arg(long)]
    static_only: bool,
    /// Save the shrunk `bind json` conformance failure log (`meta-conformance-log/v1`) to FILE.
    #[arg(long)]
    save_failure: Option<PathBuf>,
}

#[derive(Args)]
struct CompileArgs {
    #[command(flatten)]
    spec: SpecArgs,
    /// What to emit: plan, json, markdown, tla, smt2, dot, html, workbench, scaffold-py|ts|go|rust, agent-prompt or github-actions.
    #[arg(long, short, default_value = "plan")]
    emit: String,
    /// Write the output to a file instead of stdout.
    #[arg(long, short)]
    output: Option<PathBuf>,
    /// Format for compiler diagnostics: human, json or sarif.
    #[arg(long, default_value = "human", value_parser = parse_format)]
    message_format: Format,
    /// tla / smt2: write what was translated, skipped and out of scope as JSON to FILE.
    #[arg(long, value_name = "FILE")]
    coverage_out: Option<PathBuf>,
    /// tla / smt2: exit 2 unless every required condition was translated.
    #[arg(long)]
    require_complete: bool,
}

#[derive(Args)]
struct LockArgs {
    #[command(flatten)]
    spec: SpecArgs,
    /// Verify meta.lock instead of writing it; exit 1 on drift.
    #[arg(long)]
    check: bool,
}

#[derive(Args)]
struct FmtArgs {
    /// Files to format (default: gate.meta).
    files: Vec<PathBuf>,
    /// Report files that are not formatted instead of rewriting them.
    #[arg(long)]
    check: bool,
}

#[derive(Args)]
struct InitArgs {
    /// Where to write the spec.
    #[arg(default_value = DEFAULT_SPEC)]
    spec: PathBuf,
    /// Also install Claude Code hooks into .claude/settings.json.
    #[arg(long)]
    claude: bool,
    /// Install AI coding assistant Agent Skills (meta-spec, meta-verify, meta-debug, meta-bind, meta-arch, meta-index).
    #[arg(long)]
    skills: bool,
    /// Target directory for --skills (default: .claude/skills).
    #[arg(long, default_value = ".claude/skills")]
    skills_dir: PathBuf,
    /// Overwrite an existing spec or existing skill files.
    #[arg(long)]
    force: bool,
}

#[derive(Subcommand)]
enum HookCmd {
    /// Stop hook: keep the agent working until the gate passes.
    ClaudeStop {
        #[arg(long, default_value = DEFAULT_SPEC)]
        spec: PathBuf,
        /// Let the agent stop after this many consecutive failed attempts (0 = never).
        #[arg(long, default_value_t = 0)]
        max_blocks: u32,
    },
    /// PreToolUse hook: refuse edits to protected files.
    ClaudeGuard {
        #[arg(long, default_value = DEFAULT_SPEC)]
        spec: PathBuf,
    },
    /// PostToolUse hook: run fast static & architecture checks after every edit (`--only-new`).
    ClaudePostToolUse {
        #[arg(long, default_value = DEFAULT_SPEC)]
        spec: PathBuf,
        /// Base Git ref for `--only-new` filtering.
        #[arg(long)]
        base: Option<String>,
    },
    /// SessionStart hook: inject `meta map` system orientation into the agent context.
    ClaudeSessionStart {
        #[arg(long, default_value = DEFAULT_SPEC)]
        spec: PathBuf,
    },
    /// Install Claude Code and/or Git pre-commit hooks (`claude-code`, `git-pre-commit`, `all`).
    Install {
        #[arg(value_parser = ["claude-code", "git-pre-commit", "all"])]
        target: String,
        #[arg(long, default_value = DEFAULT_SPEC)]
        spec: PathBuf,
        #[arg(long)]
        root: Option<PathBuf>,
    },
    /// Uninstall meta-lang hooks (`claude-code`, `git-pre-commit`, `all`).
    Uninstall {
        #[arg(value_parser = ["claude-code", "git-pre-commit", "all"])]
        target: String,
        #[arg(long)]
        root: Option<PathBuf>,
    },
    /// Show installation status of Claude Code and Git hooks.
    Status {
        #[arg(long)]
        root: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
}

fn parse_format(s: &str) -> Result<Format, String> {
    Format::parse(s).ok_or_else(|| format!("expected one of: {}", Format::NAMES.join(", ")))
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let decide = |tty: bool| match (cli.no_color, cli.color.as_str()) {
        (true, _) | (_, "never") => false,
        (_, "always") => true,
        _ => std::env::var_os("NO_COLOR").is_none() && tty,
    };
    let color_out = decide(std::io::stdout().is_terminal());
    let color_err = decide(std::io::stderr().is_terminal());
    let code = match cli.command {
        Cmd::Verify(a) => cmd_verify(a, color_out, color_err),
        Cmd::Sim(a) => cmd_sim(a, color_out, color_err),
        Cmd::Trace(a) => cmd_trace(a, color_out, color_err),
        Cmd::Mutate(a) => cli_proof::cmd_mutate(a, color_out, color_err),
        Cmd::Linearize(a) => cli_proof::cmd_linearize(a, color_out, color_err),
        Cmd::Check(a) => cmd_check(a, color_out, color_err),
        Cmd::Compile(a) => cmd_compile(a, color_err),
        Cmd::Scan(a) => cli_ext::cmd_scan(a, color_out),
        Cmd::Reconcile(a) => cli_ext::cmd_reconcile(a, color_out, color_err),
        Cmd::Map(a) => cli_ext::cmd_map(a, color_err),
        Cmd::Contract(a) => cli_ext::cmd_contract(a, color_err),
        Cmd::Index(a) => cli_index::cmd_index(a, color_out, color_err),
        Cmd::Inspect(a) => cli_ext::cmd_inspect(a, color_err),
        Cmd::History(a) => cli_ext::cmd_history(a, color_err),
        Cmd::Diff(a) => cli_ext::cmd_diff(a, color_err),
        Cmd::Setup(a) => cli_ext::cmd_setup(a, color_out, color_err),
        Cmd::Watch(a) => cli_ext::cmd_watch(a, color_out, color_err),
        Cmd::Doctor(a) => cli_ext::cmd_doctor(a, color_out),
        Cmd::Doc(a) => cli_ext::cmd_doc(a, color_err),
        Cmd::Serve(a) => cli_ext::cmd_serve(a, color_out, color_err),
        Cmd::Lsp => match lsp::serve_stdio() {
            Ok(()) => EXIT_PASS,
            Err(e) => fail(&format!("lsp error: {e}"), color_err),
        },
        Cmd::Mcp(a) => cmd_mcp(a, color_out, color_err),
        Cmd::Lock(a) => cmd_lock(a, color_err),
        Cmd::Fmt(a) => cmd_fmt(a, color_err),
        Cmd::Init(a) => cmd_init(a, color_out),
        Cmd::Hook(HookCmd::ClaudeStop { spec, max_blocks }) => cmd_claude_stop(&spec, max_blocks),
        Cmd::Hook(HookCmd::ClaudeGuard { spec }) => cmd_claude_guard(&spec),
        Cmd::Hook(HookCmd::ClaudePostToolUse { spec, base }) => {
            cli_ext::cmd_claude_post_tool_use(&spec, base)
        }
        Cmd::Hook(HookCmd::ClaudeSessionStart { spec }) => cli_ext::cmd_claude_session_start(&spec),
        Cmd::Hook(HookCmd::Install { target, spec, root }) => {
            cli_ext::cmd_hook_install(&target, &spec, root.as_deref(), color_out, color_err)
        }
        Cmd::Hook(HookCmd::Uninstall { target, root }) => {
            cli_ext::cmd_hook_uninstall(&target, root.as_deref(), color_out, color_err)
        }
        Cmd::Hook(HookCmd::Status { root, json }) => {
            cli_ext::cmd_hook_status(root.as_deref(), json, color_out)
        }
    };
    ExitCode::from(code)
}

fn cmd_mcp(a: McpArgs, color_out: bool, color_err: bool) -> u8 {
    use meta_lang::mcp;
    match a.action {
        None => match mcp::Server::new(&a.spec, a.root.as_deref()).serve_stdio() {
            Ok(()) => EXIT_PASS,
            Err(e) => fail(&format!("mcp error: {e}"), color_err),
        },
        Some(McpAction::Tools) => {
            for t in mcp::tools() {
                println!(
                    "{:<22} {}",
                    t["name"].as_str().unwrap_or(""),
                    t["description"].as_str().unwrap_or("")
                );
            }
            EXIT_PASS
        }
        Some(McpAction::Install { target, absolute }) => {
            let root = a.root.clone().unwrap_or_else(|| {
                a.spec
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| PathBuf::from("."))
            });
            let command = if absolute {
                std::env::current_exe()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|_| "meta".into())
            } else {
                "meta".to_string()
            };
            let spec_rel = a
                .spec
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(DEFAULT_SPEC)
                .to_string();
            match mcp::install(&root, &target, &command, &spec_rel) {
                Ok(lines) => {
                    for l in lines {
                        println!("{} {l}", paint("ok", Tone::Ok, color_out));
                    }
                    println!(
                        "Restart the agent (or reload MCP servers) so it picks up `meta-lang`."
                    );
                    EXIT_PASS
                }
                Err(e) => fail(&e, color_err),
            }
        }
    }
}

pub(crate) fn fail(msg: &str, color: bool) -> u8 {
    eprintln!("{} {msg}", paint("error:", Tone::Error, color));
    EXIT_ERROR
}

fn cmd_verify(a: VerifyArgs, color_out: bool, color_err: bool) -> u8 {
    if let Some(path) = &a.trace_out {
        if path.exists() && !a.force {
            return fail(
                &format!(
                    "refusing to overwrite existing trace file `{}` (pass `--force` to overwrite)",
                    path.display()
                ),
                color_err,
            );
        }
    }
    if (a.goal.is_some() || a.machine.is_some()) && a.trace_out.is_none() {
        return fail(
            "`--goal` and `--machine` on `meta verify` require `--trace-out FILE`",
            color_err,
        );
    }
    let loaded = match driver::load(&a.spec.spec, a.spec.root.as_deref()) {
        Ok(l) => l,
        Err(e) => return fail(&e, color_err),
    };
    let overrides = meta_lang::verify::VerifyOverrides {
        depth: a.depth,
        max_states: a.max_states,
        threads: a.threads,
        crashes: a.crashes,
        ..Default::default()
    };
    let trace_req = a
        .trace_out
        .as_ref()
        .map(|_| meta_lang::verify::TraceRequest {
            machine: a.machine.clone(),
            goal: a.goal.clone(),
        });
    let res = loaded.compile_with_trace(&overrides, trace_req.as_ref());
    let compiled = res.compiled;
    let spec_digest = loaded.spec_digest_from_includes(&res.included_files);

    // Save captured trace even when verification fails (e.g. safety counterexamples).
    let mut trace_write_err: Option<u8> = None;
    if let Some(out_path) = &a.trace_out {
        match res.trace {
            Some(meta_lang::verify::TraceCapture::Captured(rec)) => {
                let stamped = rec.with_spec_digest(spec_digest.clone());
                if let Err(code) = cli_ext::write_trace_file(
                    out_path,
                    &stamped,
                    &a.trace_format,
                    a.force,
                    color_err,
                ) {
                    trace_write_err = Some(code);
                }
            }
            Some(meta_lang::verify::TraceCapture::Unavailable(reason)) => {
                if !compiled.has_errors() {
                    trace_write_err = Some(fail(&reason, color_err));
                } else {
                    eprintln!("{} {reason}", paint("note:", Tone::Warn, color_err));
                }
            }
            None => {
                if !compiled.has_errors() {
                    trace_write_err = Some(fail("no trace available to write", color_err));
                }
            }
        }
    }

    if compiled.has_errors() {
        let text =
            report::render_diagnostics(&compiled.diagnostics, &loaded.src, a.format, color_out);
        print!("{text}");
        return EXIT_ERROR;
    }
    if !compiled.diagnostics.is_empty() && a.format == Format::Human {
        eprint!(
            "{}",
            report::render_diagnostics(
                &compiled.diagnostics,
                &loaded.src,
                Format::Human,
                color_err
            )
        );
    }
    let gate = compiled.gate.expect("verified without errors");
    let run = report::evidence::VerifyRun {
        digest: &spec_digest,
        includes: res.included_files.keys().cloned().collect(),
        overrides: &overrides,
        warnings: &compiled.diagnostics,
        src: &loaded.src,
    };
    print!(
        "{}",
        report::render_verify(&gate, &loaded.spec_rel, a.format, color_out, &run)
    );
    if let Some(code) = trace_write_err {
        return code;
    }
    EXIT_PASS
}

fn cmd_sim(a: SimArgs, color_out: bool, color_err: bool) -> u8 {
    if let Some(path) = &a.trace_out {
        if path.exists() && !a.force {
            return fail(
                &format!(
                    "refusing to overwrite existing trace file `{}` (pass `--force` to overwrite)",
                    path.display()
                ),
                color_err,
            );
        }
    }
    if a.stop_on_hit && a.observe.is_none() {
        return fail("`--stop-on-hit` requires `--observe NAME`", color_err);
    }
    let loaded = match driver::load(&a.spec.spec, a.spec.root.as_deref()) {
        Ok(l) => l,
        Err(e) => return fail(&e, color_err),
    };
    let model = match loaded.analyze() {
        Ok(m) => m,
        Err(diags) => {
            eprint!(
                "{}",
                report::render_diagnostics(&diags, &loaded.src, Format::Human, color_err)
            );
            return EXIT_ERROR;
        }
    };
    let machines: Vec<_> = model
        .machines
        .iter()
        .filter(|(_, m)| a.machine.as_deref().is_none_or(|n| m.name.name == n))
        .collect();
    if machines.is_empty() {
        return fail("no matching `machine` found in spec", color_err);
    }
    if a.observe.is_some() && machines.len() > 1 {
        return fail(
            "`--observe` applies to one machine; pass `--machine NAME` to select it",
            color_err,
        );
    }
    let mut reports = Vec::new();
    let mut failed = false;
    let mut eval_errored = false;
    let mut saved_trace: Option<meta_lang::verify::TraceRecord> = None;

    for (req_id, mac) in machines {
        let opts = meta_lang::verify::machine::sim::SimOptions {
            runs: a.runs.max(1),
            steps: a.steps.max(1),
            seed: a.seed,
            observe: a.observe.clone(),
            stop_on_hit: a.stop_on_hit,
            capture_trace: a.trace_out.is_some(),
            req_id: req_id.clone(),
        };
        match meta_lang::verify::machine::sim::simulate_machine(mac, &model, &opts) {
            Ok(mut rep) => {
                if rep.has_eval_error() {
                    eval_errored = true;
                } else if rep.violation.is_some() || rep.missed_stop_on_hit() {
                    failed = true;
                }
                if saved_trace.is_none() {
                    if let Some(tr) = rep.captured_trace.take() {
                        saved_trace = Some(*tr);
                    }
                }
                reports.push(rep);
            }
            Err(e) => return fail(&e, color_err),
        }
    }

    if let Some(out_path) = &a.trace_out {
        match saved_trace {
            Some(rec) => {
                let stamped = rec.with_spec_digest(loaded.spec_digest(&model));
                if let Err(code) = cli_ext::write_trace_file(
                    out_path,
                    &stamped,
                    &a.trace_format,
                    a.force,
                    color_err,
                ) {
                    return code;
                }
            }
            None => {
                eprintln!(
                    "{} no observation hit or violation occurred; `{}` was not written",
                    paint("note:", Tone::Warn, color_err),
                    out_path.display()
                );
            }
        }
    }

    if a.format == "json" {
        println!(
            "{}",
            serde_json::to_string_pretty(&reports).expect("serializes")
        );
    } else {
        for r in &reports {
            if let Some(v) = &r.violation {
                let tag = if v.eval_error { "ERROR" } else { "FAIL" };
                println!(
                    "{} machine `{}` failed during simulation (run {}, step {}, seed {})",
                    paint(tag, Tone::Error, color_out),
                    r.machine,
                    v.run,
                    v.step,
                    r.seed
                );
                println!("  [{}] {}", v.code, v.message);
                println!("  state 0 (init): {}", v.init);
                for (i, st) in v.trace.iter().enumerate() {
                    println!("  step  {}:        {}", i + 1, st.action);
                    println!("  state {}:        {}", i + 1, st.state);
                }
            } else {
                let status = if r.missed_stop_on_hit() {
                    paint("MISS", Tone::Error, color_out)
                } else {
                    paint("PASS", Tone::Ok, color_out)
                };
                println!(
                    "{status} machine `{}`: {} runs, {} steps, {} unique states, {} terminal (seed {})",
                    r.machine,
                    r.runs,
                    r.total_steps,
                    r.unique_states,
                    r.terminals_reached,
                    r.seed
                );
                if let Some(obs) = &r.observation {
                    let hit_detail = match (obs.first_hit_run, obs.first_hit_step) {
                        (Some(run), Some(step)) => {
                            format!(" (first hit: run {run}, step {step})")
                        }
                        _ => String::new(),
                    };
                    println!(
                        "  observe `{}`: {}/{} runs reached{hit_detail}",
                        obs.goal, obs.observed_runs, obs.runs_executed
                    );
                }
                let hits: Vec<String> = r
                    .action_hits
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect();
                println!("  coverage: {}", hits.join(", "));
                let unhit: Vec<&str> = r
                    .action_hits
                    .iter()
                    .filter(|(_, v)| **v == 0)
                    .map(|(k, _)| k.as_str())
                    .collect();
                if !unhit.is_empty() {
                    println!(
                        "  {} never fired: {}",
                        paint("note:", Tone::Warn, color_out),
                        unhit.join(", ")
                    );
                }
                if r.inputs_sampled {
                    println!(
                        "  {} action inputs are fixed samples ({})",
                        paint("note:", Tone::Warn, color_out),
                        r.sampled_actions.join(", ")
                    );
                }
                if !r.cost_means.is_empty() {
                    let cs: Vec<String> = r
                        .cost_means
                        .iter()
                        .map(|(k, v)| format!("{k}={v:.2}"))
                        .collect();
                    println!("  empirical mean cost: {}", cs.join(", "));
                }
            }
        }
    }
    if eval_errored {
        EXIT_ERROR
    } else if failed {
        EXIT_FAIL
    } else {
        EXIT_PASS
    }
}

fn parse_trace_steps(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
            continue;
        }
        // Split on `;` or top-level `,` outside parentheses/brackets.
        let mut cur = String::new();
        let mut depth = 0usize;
        for ch in trimmed.chars() {
            match ch {
                '(' | '[' | '{' => {
                    depth += 1;
                    cur.push(ch);
                }
                ')' | ']' | '}' => {
                    depth = depth.saturating_sub(1);
                    cur.push(ch);
                }
                ';' | ',' if depth == 0 => {
                    let s = cur.trim();
                    if !s.is_empty() {
                        out.push(s.to_string());
                    }
                    cur.clear();
                }
                _ => cur.push(ch),
            }
        }
        let s = cur.trim();
        if !s.is_empty() {
            out.push(s.to_string());
        }
    }
    out
}

fn cmd_trace(a: TraceArgs, color_out: bool, color_err: bool) -> u8 {
    if let Some(draft_path) = &a.emit_scenario {
        return cli_ext::run_emit_scenario_cli(draft_path, color_err);
    }
    let loaded = match driver::load(&a.spec.spec, a.spec.root.as_deref()) {
        Ok(l) => l,
        Err(e) => return fail(&e, color_err),
    };
    let model = match loaded.analyze() {
        Ok(m) => m,
        Err(diags) => {
            eprint!(
                "{}",
                report::render_diagnostics(&diags, &loaded.src, Format::Human, color_err)
            );
            return EXIT_ERROR;
        }
    };
    if let Some(replay_path) = &a.replay {
        return cli_ext::run_replay_cli(
            &loaded,
            &model,
            a.machine.as_deref(),
            replay_path,
            &a.format,
            color_out,
            color_err,
        );
    }
    if let Some(scenario_name) = &a.scenario {
        return cli_ext::run_scenario_cli(
            &model,
            a.machine.as_deref(),
            scenario_name,
            &a.format,
            color_out,
            color_err,
        );
    }
    if let Some(log_path) = &a.validate_log {
        return cli_ext::run_validate_log_cli(
            &model,
            a.machine.as_deref(),
            log_path,
            &a.format,
            color_out,
            color_err,
        );
    }
    let mac = model
        .machines
        .iter()
        .map(|(_, m)| m)
        .find(|m| a.machine.as_deref().is_none_or(|n| m.name.name == n));
    let Some(mac) = mac else {
        return fail("no matching `machine` found in spec", color_err);
    };
    let raw_steps = match (&a.steps, &a.file) {
        (Some(s), _) => s.clone(),
        (None, Some(path)) => match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) => return fail(&format!("cannot read {}: {e}", path.display()), color_err),
        },
        (None, None) => String::new(),
    };
    let wanted = parse_trace_steps(&raw_steps);
    let extend = if wanted.is_empty() && a.extend == 0 {
        1
    } else {
        a.extend
    };
    let rep = match meta_lang::verify::machine::sim::run_guided_trace(mac, &model, &wanted, extend)
    {
        Ok(r) => r,
        Err(e) => return fail(&e, color_err),
    };
    if a.format == "json" {
        println!(
            "{}",
            serde_json::to_string_pretty(&rep).expect("serializes")
        );
    } else {
        println!(
            "{} machine `{}`",
            paint("trace", Tone::Strong, color_out),
            rep.machine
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
        if let Some(b) = &rep.blocked_at {
            println!(
                "{} step {} `{}` is not enabled in the current state",
                paint("BLOCKED", Tone::Warn, color_out),
                b.index,
                b.requested
            );
            if b.available.is_empty() {
                println!("  available transitions: (none)");
            } else {
                println!("  available transitions:");
                for av in &b.available {
                    println!("    - {av}");
                }
            }
        }
        if let Some(v) = &rep.violation {
            let tag = if v.eval_error { "ERROR" } else { "VIOLATION" };
            println!(
                "{} [{}] (step {}) {}",
                paint(tag, Tone::Error, color_out),
                v.code,
                v.step,
                v.message
            );
        }
        if !rep.extensions.is_empty() {
            println!(
                "\n{} ({} reachable continuation{} within {extend} step(s)):",
                paint("next", Tone::Ok, color_out),
                rep.extensions.len(),
                if rep.extensions.len() == 1 { "" } else { "s" }
            );
            for ext in &rep.extensions {
                let term = if ext.terminal { " [terminal]" } else { "" };
                println!("  -> {}  =>  {}{term}", ext.path.join(" -> "), ext.state);
            }
        }
    }
    if rep.has_eval_error() {
        EXIT_ERROR
    } else if rep.violation.is_some() || rep.blocked_at.is_some() {
        EXIT_FAIL
    } else {
        EXIT_PASS
    }
}

fn cmd_check(a: CheckArgs, color_out: bool, color_err: bool) -> u8 {
    let loaded = match driver::load(&a.spec.spec, a.spec.root.as_deref()) {
        Ok(l) => l,
        Err(e) => return fail(&e, color_err),
    };
    let compiled = loaded.compile();
    if compiled.has_errors() {
        let text =
            report::render_diagnostics(&compiled.diagnostics, &loaded.src, a.format, color_out);
        print!("{text}");
        return EXIT_ERROR;
    }
    if !compiled.diagnostics.is_empty() && a.format == Format::Human {
        eprint!(
            "{}",
            report::render_diagnostics(
                &compiled.diagnostics,
                &loaded.src,
                Format::Human,
                color_err
            )
        );
    }
    let gate = compiled.gate.expect("compiled without errors");
    let known: Vec<&str> = gate
        .requirements
        .iter()
        .filter_map(|r| r.id.as_deref())
        .collect();
    for id in &a.only {
        if !known.contains(&id.as_str()) {
            let mut msg = format!(
                "--only: no requirement with id `{id}` in {}",
                loaded.spec_rel
            );
            if let Some(s) = meta_lang::diag::suggest(id, known.iter().copied()) {
                msg.push_str(&format!("\nhint: did you mean `{s}`?"));
            }
            return fail(&msg, color_err);
        }
    }
    let opts = Options {
        root: loaded.root.clone(),
        spec_rel: loaded.spec_rel.clone(),
        base: a.base,
        only: a.only,
        fail_fast: a.fail_fast,
        allow_ruler_changes: a.allow_ruler_changes,
        strict: a.strict,
        only_new: a.only_new,
        skip_exec: a.static_only,
        save_failure: a.save_failure,
    };
    let rep = engine::run(&gate, &opts);
    let text = report::render(
        &rep,
        a.format,
        &RenderOptions {
            color: color_out,
            verbose: a.verbose,
        },
    );
    print!("{text}");
    if a.format == Format::Github {
        if let Some(path) = std::env::var_os("GITHUB_STEP_SUMMARY") {
            let summary = format!(
                "### meta-lang: {} {}\n\n```\n{}```\n",
                rep.gate,
                if rep.passed {
                    "passed ✅"
                } else {
                    "failed ❌"
                },
                report::render(
                    &rep,
                    Format::Agent,
                    &RenderOptions {
                        color: false,
                        verbose: false
                    }
                )
            );
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .append(true)
                .create(true)
                .open(path)
            {
                let _ = f.write_all(summary.as_bytes());
            }
        }
    }
    if rep.passed {
        EXIT_PASS
    } else {
        EXIT_FAIL
    }
}

fn cmd_compile(a: CompileArgs, color_err: bool) -> u8 {
    let loaded = match driver::load(&a.spec.spec, a.spec.root.as_deref()) {
        Ok(l) => l,
        Err(e) => return fail(&e, color_err),
    };
    let compiled = loaded.compile();
    let diag_format = match a.message_format {
        Format::Json => Format::Json,
        Format::Sarif => Format::Sarif,
        _ => Format::Human,
    };
    if !compiled.diagnostics.is_empty() {
        eprint!(
            "{}",
            report::render_diagnostics(&compiled.diagnostics, &loaded.src, diag_format, color_err)
        );
    }
    let Some(gate) = compiled.gate else {
        return EXIT_ERROR;
    };
    let mut coverage_exit = None;
    let out = if a.emit == "workbench" {
        meta_lang::serve::export_static_workbench(&loaded, &gate)
    } else {
        let Some(what) = Emit::parse(&a.emit) else {
            return fail(
                &format!(
                    "unknown emit target `{}` (expected one of: {}, workbench)",
                    a.emit,
                    Emit::NAMES.join(", ")
                ),
                color_err,
            );
        };
        let emitted = emit::emit_with_coverage(&gate, &loaded.spec_rel, what);
        let wants = a.coverage_out.is_some() || a.require_complete;
        if wants && emitted.coverage.is_none() {
            return fail(
                "`--coverage-out` and `--require-complete` apply to `--emit tla` and `--emit smt2`",
                color_err,
            );
        }
        if let Some(cov) = &emitted.coverage {
            if let Some(code) = cli_ext::finish_coverage(
                cov,
                a.coverage_out.as_deref(),
                a.require_complete,
                color_err,
            ) {
                coverage_exit = Some(code);
            }
        }
        emitted.text
    };
    match a.output {
        Some(path) => {
            if let Err(e) = std::fs::write(&path, out) {
                return fail(&format!("cannot write {}: {e}", path.display()), color_err);
            }
            eprintln!("{} {}", paint("wrote", Tone::Ok, color_err), path.display());
        }
        None => print!("{out}"),
    }
    coverage_exit.unwrap_or(EXIT_PASS)
}

fn cmd_lock(a: LockArgs, color: bool) -> u8 {
    let loaded = match driver::load(&a.spec.spec, a.spec.root.as_deref()) {
        Ok(l) => l,
        Err(e) => return fail(&e, color),
    };
    let compiled = loaded.compile();
    if compiled.has_errors() {
        eprint!(
            "{}",
            report::render_diagnostics(&compiled.diagnostics, &loaded.src, Format::Human, color)
        );
        return EXIT_ERROR;
    }
    let gate = compiled.gate.expect("compiled");
    let ws = engine::workspace::Workspace::scan(&loaded.root, "HEAD");
    let pinned = lock::pinned_files(&gate, &loaded.spec_rel, &ws.files);
    let mut entries = match lock::compute(&loaded.root, &pinned) {
        Ok(e) => e,
        Err(e) => return fail(&format!("cannot hash files: {e}"), color),
    };
    entries.extend(engine::arch::compute_anchor_locks(&gate, &ws));
    let lock_path = loaded.root.join(lock::LOCK_FILE);
    if a.check {
        let Ok(text) = std::fs::read_to_string(&lock_path) else {
            return fail("meta.lock does not exist; run `meta lock`", color);
        };
        let locked = match lock::parse(&text) {
            Ok(l) => l,
            Err(e) => return fail(&format!("meta.lock: {e}"), color),
        };
        let drift = lock::diff(&locked, &entries);
        if drift.is_empty() {
            println!(
                "{} {} items match meta.lock",
                paint("ok", Tone::Ok, color),
                entries.len()
            );
            return EXIT_PASS;
        }
        for d in drift {
            println!("{} {}", paint("drift", Tone::Error, color), d.describe());
        }
        return EXIT_FAIL;
    }
    let prev = std::fs::read_to_string(&lock_path)
        .ok()
        .and_then(|t| lock::parse(&t).ok());
    if let Err(e) = std::fs::write(&lock_path, lock::render(&gate, &entries)) {
        return fail(&format!("cannot write meta.lock: {e}"), color);
    }
    println!(
        "{} meta.lock ({} items)",
        paint("locked", Tone::Ok, color),
        entries.len()
    );
    if let Some(old) = prev {
        let delta = lock::format_delta(&old, &entries);
        if delta.is_empty() {
            println!("  (no changes)");
        } else {
            for line in delta {
                println!("  {line}");
            }
        }
    } else {
        for path in entries.keys() {
            println!("  {path}");
        }
    }
    println!(
        "{}",
        paint(
            "commit meta.lock together with the spec; agents must not regenerate it",
            Tone::Dim,
            color
        )
    );
    EXIT_PASS
}

fn cmd_fmt(a: FmtArgs, color: bool) -> u8 {
    let files = if a.files.is_empty() {
        vec![PathBuf::from(DEFAULT_SPEC)]
    } else {
        a.files
    };
    let mut status = EXIT_PASS;
    for path in files {
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                status = fail(&format!("cannot read {}: {e}", path.display()), color);
                continue;
            }
        };
        match fmt::format(&text) {
            Ok(formatted) if formatted == text => {}
            Ok(formatted) => {
                if a.check {
                    println!(
                        "{} {}",
                        paint("would reformat", Tone::Warn, color),
                        path.display()
                    );
                    if status == EXIT_PASS {
                        status = EXIT_FAIL;
                    }
                } else if let Err(e) = std::fs::write(&path, formatted) {
                    status = fail(&format!("cannot write {}: {e}", path.display()), color);
                } else {
                    println!("{} {}", paint("formatted", Tone::Ok, color), path.display());
                }
            }
            Err(diags) => {
                let src = meta_lang::diag::Source::new(path.display().to_string(), text);
                eprint!(
                    "{}",
                    report::render_diagnostics(&diags, &src, Format::Human, color)
                );
                status = EXIT_ERROR;
            }
        }
    }
    status
}

fn cmd_init(a: InitArgs, color: bool) -> u8 {
    let dir = a
        .spec
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let dir_abs = dir.canonicalize().unwrap_or(dir.clone());
    let spec_rel = a
        .spec
        .file_name()
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_else(|| DEFAULT_SPEC.into());
    let project = init::detect(&dir_abs);
    if a.spec.exists() && !a.force {
        if !a.claude && !a.skills {
            return fail(
                &format!(
                    "{} already exists (use --force to overwrite)",
                    a.spec.display()
                ),
                color,
            );
        }
    } else if !a.skills || a.force || !a.spec.exists() {
        if let Err(e) = std::fs::write(&a.spec, init::template(&dir_abs, project)) {
            return fail(&format!("cannot write {}: {e}", a.spec.display()), color);
        }
        println!(
            "{} {} ({} project detected)",
            paint("created", Tone::Ok, color),
            a.spec.display(),
            project.name()
        );
    }
    if a.claude {
        let settings = dir.join(".claude").join("settings.json");
        match init::install_claude_hooks(&settings, &spec_rel) {
            Ok(true) => println!(
                "{} {} (PreToolUse guard + Stop gate)",
                paint("updated", Tone::Ok, color),
                settings.display()
            ),
            Ok(false) => println!(
                "{} {} already has meta hooks",
                paint("ok", Tone::Ok, color),
                settings.display()
            ),
            Err(e) => return fail(&e, color),
        }
    }
    if a.skills {
        let skills_root = if a.skills_dir.is_absolute() {
            a.skills_dir.clone()
        } else {
            dir.join(&a.skills_dir)
        };
        match meta_lang::skills::install_skills(&skills_root, a.force) {
            Ok(written) if written.is_empty() => println!(
                "{} {} already up to date ({} skills)",
                paint("ok", Tone::Ok, color),
                skills_root.display(),
                meta_lang::skills::SKILLS.len()
            ),
            Ok(written) => {
                println!(
                    "{} {} Agent Skills into {}",
                    paint("installed", Tone::Ok, color),
                    written.len(),
                    skills_root.display()
                );
                for p in written {
                    println!("  {}", p.display());
                }
            }
            Err(e) => return fail(&e, color),
        }
    }
    let spec = a.spec.display();
    println!("\nnext steps:");
    println!("  1. edit {spec}: model your domain types, decisions, state machines, and rules");
    println!(
        "  2. meta verify {spec}                 formally verify the spec itself in milliseconds"
    );
    println!(
        "  3. meta check --allow-ruler-changes   run the compiled quality gate while iterating"
    );
    println!("  4. meta lock && git add {spec} meta.lock && git commit -m \"Add quality gate\"");
    if !a.claude {
        println!("  5. meta init --claude                 wire PreToolUse guard + Stop gate into Claude Code");
    }
    EXIT_PASS
}

fn read_stdin_json() -> serde_json::Value {
    let mut s = String::new();
    let _ = std::io::stdin().read_to_string(&mut s);
    serde_json::from_str(&s).unwrap_or(serde_json::Value::Null)
}

fn cmd_claude_stop(spec: &Path, max_blocks: u32) -> u8 {
    let _payload = read_stdin_json();
    let loaded = match driver::load(spec, None) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("meta: {e}");
            return EXIT_PASS;
        }
    };
    let compiled = loaded.compile();
    if compiled.has_errors() {
        eprint!(
            "{}",
            report::render_diagnostics(&compiled.diagnostics, &loaded.src, Format::Agent, false)
        );
        return 2;
    }
    let gate = compiled.gate.expect("compiled");
    let rep = engine::run(
        &gate,
        &Options {
            root: loaded.root.clone(),
            spec_rel: loaded.spec_rel.clone(),
            base: None,
            only: vec![],
            fail_fast: false,
            allow_ruler_changes: false,
            strict: false,
            only_new: false,
            skip_exec: false,
            save_failure: None,
        },
    );
    if rep.passed {
        hook::reset_counter(&loaded.root);
        return EXIT_PASS;
    }
    let n = hook::bump_counter(&loaded.root);
    if max_blocks > 0 && n > max_blocks {
        hook::reset_counter(&loaded.root);
        eprintln!("meta: gate still failing after {max_blocks} attempts; allowing stop so a human can take over");
        return EXIT_PASS;
    }
    eprint!(
        "{}",
        report::render(
            &rep,
            Format::Agent,
            &RenderOptions {
                color: false,
                verbose: false
            }
        )
    );
    2
}

fn cmd_claude_guard(spec: &Path) -> u8 {
    let payload = read_stdin_json();
    let Ok(loaded) = driver::load(spec, None) else {
        return EXIT_PASS;
    };
    let compiled = loaded.compile();
    let Some(gate) = compiled.gate else {
        let guard_spec = |p: &str| p.ends_with(&loaded.spec_rel);
        let (paths, _) = hook::tool_targets(&payload);
        if paths.iter().any(|p| guard_spec(p)) {
            eprintln!(
                "BLOCKED by meta-lang quality gate: `{}` is the gate spec and is protected.",
                loaded.spec_rel
            );
            return 2;
        }
        return EXIT_PASS;
    };
    let guard = Guard {
        gate: &gate,
        spec_rel: &loaded.spec_rel,
    };
    let result = guard.check(&loaded.root, &payload);
    if !result.stderr.is_empty() {
        eprint!("{}", result.stderr);
    }
    result.code as u8
}
