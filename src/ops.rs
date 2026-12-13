//! High-leverage developer & agent operational workflows:
//! `meta setup`, `meta watch`, `meta doctor`, and `meta hook install/uninstall/status`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, UNIX_EPOCH};

use serde::Serialize;
use serde_json::Value;

use crate::driver;
use crate::engine::{self, Options, Status};
use crate::init;
use crate::intel::scan::{self, ScanOptions};
use crate::lock::{self, LOCK_FILE};
use crate::skills;
use crate::style::{paint, Tone};

const PRE_COMMIT_START: &str = "# >>> meta-pre-commit >>>";
const PRE_COMMIT_END: &str = "# <<< meta-pre-commit <<<";

// ============================================================================
// `meta setup`
// ============================================================================

pub struct SetupOptions {
    pub spec: PathBuf,
    pub force: bool,
    pub install_skills: bool,
    pub json: bool,
}

#[derive(Debug, Serialize)]
pub struct SetupSummary {
    pub root: String,
    pub spec: String,
    pub spec_created: bool,
    pub project_kind: String,
    pub source_files: usize,
    pub detected_groups: Vec<String>,
    pub detected_agents: Vec<String>,
    pub skills_installed: Vec<String>,
    pub handoff_prompt: String,
}

pub fn run_setup(root: &Path, opts: &SetupOptions, color: bool) -> Result<SetupSummary, String> {
    let scan_rep = scan::run(
        root,
        &ScanOptions {
            git_window: 100,
            limit: 10,
            section: None,
        },
    );
    let project = init::detect(root);
    let detected_agents = detect_agent_cues(root);

    let spec_path = if opts.spec.is_absolute() {
        opts.spec.clone()
    } else {
        root.join(&opts.spec)
    };
    let spec_created = if !spec_path.exists() || opts.force {
        let content = generate_smart_spec(root, project, &scan_rep);
        std::fs::write(&spec_path, content)
            .map_err(|e| format!("cannot write {}: {e}", spec_path.display()))?;
        true
    } else {
        false
    };

    let mut skills_installed = Vec::new();
    if opts.install_skills {
        for dir in [".claude/skills", ".agents/skills"] {
            let target = root.join(dir);
            if dir == ".claude/skills"
                || root.join(".agents").exists()
                || detected_agents
                    .iter()
                    .any(|a| a == "codex" || a == "gemini")
            {
                let written = skills::install_skills(&target, opts.force)?;
                for p in written {
                    skills_installed.push(p.display().to_string());
                }
            }
        }
    }

    let groups: Vec<String> = scan_rep
        .groups
        .iter()
        .take(8)
        .map(|g| g.group.clone())
        .collect();
    let spec_rel = opts.spec.display().to_string();
    let handoff_prompt = format!(
        "We just initialized meta-lang (`{spec_rel}`) in this repository ({} source files across {} groups).\n\
         Please follow the meet-in-the-middle reflexion loop (`meta doc onboarding`):\n\
         1. Run `meta scan` to inspect module boundaries, cycles, external deps, and Git co-change hotspots.\n\
         2. Refine the `component` and `adr` blocks in `{spec_rel}` with real `uses`, `forbids ... per <ADR>`, and `rejected_alternatives`.\n\
         3. Run `meta reconcile` to verify component ownership coverage and eliminate unintended divergences.\n\
         4. Add a formal `decision` table or `machine` for our highest-risk stateful or branching logic, and run `meta verify`.\n\
         5. Build the Cognition Index: add `files \"src/**\" must be indexed` (adjust the glob), then work through `meta index plan` and write one line per file with `meta index set` (read each file first; see the `meta-index` skill).\n\
         6. Run `meta check --allow-ruler-changes` until green, then hand back to me so I can review via `meta serve` and run `meta lock`.",
        scan_rep.source_files,
        scan_rep.groups.len()
    );

    let summary = SetupSummary {
        root: root.display().to_string(),
        spec: spec_rel.clone(),
        spec_created,
        project_kind: project.name().to_string(),
        source_files: scan_rep.source_files,
        detected_groups: groups,
        detected_agents,
        skills_installed,
        handoff_prompt: handoff_prompt.clone(),
    };

    if opts.json {
        println!("{}", serde_json::to_string_pretty(&summary).expect("json"));
    } else {
        println!(
            "{}  {} ({} source files, {} LOC, {} public symbols)",
            paint("meta setup", Tone::Accent, color),
            paint(project.name(), Tone::Strong, color),
            scan_rep.source_files,
            scan_rep.total_loc,
            scan_rep.public_symbols
        );
        if spec_created {
            println!("  {} wrote {spec_rel}", paint("+", Tone::Ok, color));
        } else {
            println!(
                "  {} kept existing {spec_rel}",
                paint("=", Tone::Dim, color)
            );
        }
        if !summary.skills_installed.is_empty() {
            println!(
                "  {} installed {} Agent Skill file(s)",
                paint("+", Tone::Ok, color),
                summary.skills_installed.len()
            );
        }
        if !summary.detected_groups.is_empty() {
            println!("  groups: {}", summary.detected_groups.join(", "));
        }
        println!(
            "\n{}\n{}\n",
            paint(
                "Paste this prompt to your coding agent:",
                Tone::Strong,
                color
            ),
            handoff_prompt
        );
        println!(
            "{}",
            paint(
                "Optional hooks: `meta hook install claude-code` or `meta hook install git-pre-commit`.\nInspect visually anytime with: `meta serve`",
                Tone::Dim,
                color
            )
        );
    }
    Ok(summary)
}

fn generate_smart_spec(root: &Path, project: init::Project, scan_rep: &scan::ScanReport) -> String {
    let mut base = init::template(root, project);
    // If we found clean module groups (e.g. src/a, src/b), inject starter components
    let candidates: Vec<&scan::GroupSummary> = scan_rep
        .groups
        .iter()
        .filter(|g| g.group != "." && !g.group.starts_with('.'))
        .take(6)
        .collect();
    if candidates.len() >= 2 {
        if let Some(pos) = base.rfind('}') {
            let mut extra = String::from("\n  // Auto-discovered module groups from `meta scan`.\n  // Add `forbids <comp> per <ADR>` to lock in architectural boundaries.\n");
            let mut leaf_counts: BTreeMap<String, usize> = BTreeMap::new();
            for g in &candidates {
                let leaf = sanitize_component_id(g.group.rsplit('/').next().unwrap_or(&g.group));
                *leaf_counts.entry(leaf).or_default() += 1;
            }
            let mut used_ids = std::collections::BTreeSet::new();
            for g in &candidates {
                let leaf = sanitize_component_id(g.group.rsplit('/').next().unwrap_or(&g.group));
                let mut cid = if leaf_counts.get(&leaf).copied().unwrap_or(0) > 1 {
                    sanitize_component_id(&g.group)
                } else {
                    leaf
                };
                if cid.is_empty() {
                    continue;
                }
                let base_cid = cid.clone();
                let mut n = 2usize;
                while !used_ids.insert(cid.clone()) {
                    cid = format!("{base_cid}_{n}");
                    n += 1;
                }
                extra.push_str(&format!(
                    "  component {cid} {{\n    owns \"{}/**\"\n  }}\n",
                    g.group
                ));
            }
            base.insert_str(pos, &extra);
        }
    }
    base
}

fn sanitize_component_id(raw: &str) -> String {
    let mut s: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    while s.contains("__") {
        s = s.replace("__", "_");
    }
    let s = s.trim_matches('_').to_string();
    if s.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        format!("c_{s}")
    } else {
        s
    }
}

fn detect_agent_cues(root: &Path) -> Vec<String> {
    let mut cues = Vec::new();
    if root.join(".claude").exists() || root.join("CLAUDE.md").exists() {
        cues.push("claude-code".into());
    }
    if root.join(".cursor").exists() || root.join(".cursorrules").exists() {
        cues.push("cursor".into());
    }
    if root.join("GEMINI.md").exists() || root.join(".gemini").exists() {
        cues.push("gemini".into());
    }
    if root.join("AGENTS.md").exists() || root.join(".codex").exists() {
        cues.push("codex".into());
    }
    if root.join("opencode.json").exists() || root.join(".opencode").exists() {
        cues.push("opencode".into());
    }
    if root.join(".github/copilot-instructions.md").exists() {
        cues.push("copilot".into());
    }
    cues
}

// ============================================================================
// `meta doctor`
// ============================================================================

#[derive(Debug, Clone, Serialize)]
pub struct DoctorItem {
    pub name: &'static str,
    pub status: &'static str, // "ok" | "warn" | "fail"
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DoctorReport {
    pub healthy: bool,
    pub checks: Vec<DoctorItem>,
}

pub fn run_doctor(spec: &Path, root_override: Option<&Path>) -> DoctorReport {
    let mut checks = Vec::new();

    let loaded = driver::load(spec, root_override);
    let root = match &loaded {
        Ok(l) => l.root.clone(),
        Err(_) => root_override
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from(".")),
    };

    // 1. Git repository
    let git_out = Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .output();
    match git_out {
        Ok(o) if o.status.success() => checks.push(DoctorItem {
            name: "git",
            status: "ok",
            detail: format!("branch {}", String::from_utf8_lossy(&o.stdout).trim()),
        }),
        _ => checks.push(DoctorItem {
            name: "git",
            status: "warn",
            detail: "not inside a git repository (diff-based checks disabled)".into(),
        }),
    }

    // 2. Spec compilation & formal verification
    let mut compiled_gate = None;
    let mut spec_rel = String::new();
    match loaded {
        Ok(l) => {
            spec_rel = l.spec_rel.clone();
            let comp = l.compile();
            if comp.has_errors() {
                let n = comp.diagnostics.iter().filter(|d| d.is_error()).count();
                checks.push(DoctorItem {
                    name: "spec",
                    status: "fail",
                    detail: format!("{} failed to compile ({n} error(s))", l.spec_rel),
                });
            } else if let Some(g) = comp.gate {
                checks.push(DoctorItem {
                    name: "spec",
                    status: "ok",
                    detail: format!(
                        "{} verified (tier {}, {} checks, {} components, {} ADRs)",
                        l.spec_rel,
                        g.tier.name(),
                        g.check_count(),
                        g.components.len(),
                        g.adrs.len()
                    ),
                });
                compiled_gate = Some(g);
            }
        }
        Err(e) => checks.push(DoctorItem {
            name: "spec",
            status: "fail",
            detail: e,
        }),
    }

    // 3. meta.lock sync
    let lock_path = root.join(LOCK_FILE);
    if let Some(gate) = &compiled_gate {
        if !lock_path.exists() {
            checks.push(DoctorItem {
                name: "lock",
                status: "warn",
                detail: "meta.lock missing; run `meta lock` to pin protected files and symbols"
                    .into(),
            });
        } else if let Ok(text) = std::fs::read_to_string(&lock_path) {
            match lock::parse(&text) {
                Ok(locked) => {
                    let ws = engine::workspace::Workspace::scan(&root, "HEAD");
                    let pinned = lock::pinned_files(gate, &spec_rel, &ws.files);
                    let mut current = lock::compute(&root, &pinned).unwrap_or_default();
                    current.extend(engine::arch::compute_anchor_locks(gate, &ws));
                    let drift = lock::diff(&locked, &current);
                    if drift.is_empty() {
                        checks.push(DoctorItem {
                            name: "lock",
                            status: "ok",
                            detail: format!("{} pinned item(s) match meta.lock", current.len()),
                        });
                    } else {
                        checks.push(DoctorItem {
                            name: "lock",
                            status: "fail",
                            detail: format!("{} item(s) drifted from meta.lock", drift.len()),
                        });
                    }
                }
                Err(e) => checks.push(DoctorItem {
                    name: "lock",
                    status: "fail",
                    detail: format!("meta.lock parse error: {e}"),
                }),
            }
        }
    }

    // 4. Expired waivers check
    if let Some(gate) = &compiled_gate {
        let today = engine::arch::today_iso();
        let expired: Vec<&str> = gate
            .waivers
            .iter()
            .filter(|w| w.expires.as_deref().is_some_and(|e| e < today.as_str()))
            .map(|w| w.target.as_str())
            .collect();
        if !expired.is_empty() {
            checks.push(DoctorItem {
                name: "waivers",
                status: "fail",
                detail: format!(
                    "{} expired waiver(s): {}",
                    expired.len(),
                    expired.join(", ")
                ),
            });
        }
    }

    // 5. Claude Code hooks
    let claude_settings = root.join(".claude/settings.json");
    let claude_text = std::fs::read_to_string(&claude_settings).unwrap_or_default();
    let has_claude_hooks = claude_text.contains("meta hook");
    let has_post_tool = claude_text.contains("claude-post-tool-use");
    checks.push(DoctorItem {
        name: "claude-hooks",
        status: if has_claude_hooks { "ok" } else { "warn" },
        detail: if has_claude_hooks && has_post_tool {
            ".claude/settings.json wired to SessionStart, PreToolUse, PostToolUse & Stop".into()
        } else if has_claude_hooks {
            ".claude/settings.json wired to `meta hook` (run `meta hook install claude-code` to add PostToolUse)".into()
        } else {
            "not installed (run `meta hook install claude-code`)".into()
        },
    });

    // 5. Agent skills
    let has_skills = root.join(".claude/skills/meta-spec/SKILL.md").exists()
        || root.join(".agents/skills/meta-spec/SKILL.md").exists();
    checks.push(DoctorItem {
        name: "skills",
        status: if has_skills { "ok" } else { "warn" },
        detail: if has_skills {
            "Agent Skills installed".into()
        } else {
            "not installed (run `meta init --skills` or `meta setup`)".into()
        },
    });

    // 6. Git pre-commit hook
    let pre_commit = root.join(".git/hooks/pre-commit");
    let has_pre_commit = std::fs::read_to_string(&pre_commit)
        .ok()
        .is_some_and(|t| t.contains(PRE_COMMIT_START));
    checks.push(DoctorItem {
        name: "git-pre-commit",
        status: if has_pre_commit { "ok" } else { "warn" },
        detail: if has_pre_commit {
            ".git/hooks/pre-commit wired to `meta check`".into()
        } else {
            "not installed (run `meta hook install git-pre-commit`)".into()
        },
    });

    // 7. Cognition Index
    let scope = crate::intel::index::resolve_scope(compiled_gate.as_ref(), None);
    if !scope.implicit || root.join(&scope.index).exists() {
        let ws = engine::workspace::Workspace::scan(&root, "HEAD");
        let a = crate::intel::index::audit(&ws, &scope);
        let (status, detail) = if !a.exists {
            (
                "warn",
                format!(
                    "`{}` missing; run `meta index init` then `meta index plan`",
                    scope.index
                ),
            )
        } else if a.is_clean() {
            (
                "ok",
                format!(
                    "`{}` aligned: {} fresh entries, {:.1}x compression",
                    scope.index,
                    a.fresh.len(),
                    a.coverage.compression()
                ),
            )
        } else {
            (
                "warn",
                format!(
                    "`{}` drift: {} stale, {} missing, {} invalid, {} orphan (run `meta index plan`)",
                    scope.index,
                    a.stale.len(),
                    a.missing.len(),
                    a.invalid.len(),
                    a.orphan.len()
                ),
            )
        };
        checks.push(DoctorItem {
            name: "cognition-index",
            status,
            detail,
        });
    } else {
        checks.push(DoctorItem {
            name: "cognition-index",
            status: "warn",
            detail: "not set up (add `files \"src/**\" must be indexed`, then `meta index plan`)"
                .into(),
        });
    }

    // 8. MCP registration
    let mcp_files = [
        ".mcp.json",
        ".cursor/mcp.json",
        ".vscode/mcp.json",
        ".codex/config.toml",
    ];
    let registered: Vec<&str> = mcp_files
        .iter()
        .copied()
        .filter(|f| {
            std::fs::read_to_string(root.join(f))
                .ok()
                .is_some_and(|t| t.contains(crate::mcp::SERVER_NAME))
        })
        .collect();
    checks.push(DoctorItem {
        name: "mcp",
        status: if registered.is_empty() { "warn" } else { "ok" },
        detail: if registered.is_empty() {
            "MCP server not registered (run `meta mcp install claude-code`)".into()
        } else {
            format!(
                "`{}` registered in {}",
                crate::mcp::SERVER_NAME,
                registered.join(", ")
            )
        },
    });

    // 9. `meta` on PATH (cross-platform, no external `which`)
    let on_path = binary_on_path("meta");
    checks.push(DoctorItem {
        name: "path",
        status: if on_path { "ok" } else { "warn" },
        detail: if on_path {
            "`meta` binary found on PATH".into()
        } else {
            "`meta` not found on PATH (hooks invoke `meta` directly)".into()
        },
    });

    let healthy = !checks.iter().any(|c| c.status == "fail");
    DoctorReport { healthy, checks }
}

pub fn render_doctor(r: &DoctorReport, color: bool) -> String {
    let mut out = format!("{}\n\n", paint("meta doctor", Tone::Accent, color));
    for c in &r.checks {
        let icon = match c.status {
            "ok" => paint("✓", Tone::Ok, color),
            "warn" => paint("!", Tone::Warn, color),
            _ => paint("✗", Tone::Error, color),
        };
        out.push_str(&format!("  {icon} {:<16} {}\n", c.name, c.detail));
    }
    out.push('\n');
    if r.healthy {
        out.push_str(&format!("  {}\n", paint("READY", Tone::Ok, color)));
    } else {
        out.push_str(&format!(
            "  {}\n",
            paint("ISSUES FOUND", Tone::Error, color)
        ));
    }
    out
}

// ============================================================================
// `meta watch`
// ============================================================================

#[derive(Debug, Serialize)]
pub struct WatchEvent {
    pub event: &'static str, // "initial" | "change"
    pub passed: bool,
    pub fail_count: usize,
    pub added_failures: Vec<String>,
    pub resolved_failures: Vec<String>,
}

pub struct WatchOptions<'a> {
    pub spec: &'a Path,
    pub root_override: Option<&'a Path>,
    pub base: Option<String>,
    pub interval_ms: u64,
    pub ndjson: bool,
    pub static_only: bool,
    pub max_events: Option<usize>,
    pub color: bool,
}

pub fn run_watch(opts: &WatchOptions<'_>) -> Result<(), String> {
    let mut last_stamp = (String::new(), BTreeMap::new());
    let mut prev_failures: Vec<String> = Vec::new();
    let mut emitted = 0usize;

    loop {
        let loaded = driver::load(opts.spec, opts.root_override)?;
        let stamp = workspace_stamp(&loaded.root);
        if emitted == 0 || stamp != last_stamp {
            last_stamp = stamp;
            let event_kind = if emitted == 0 { "initial" } else { "change" };
            let compiled = loaded.compile();
            let cur_failures: Vec<String> = if let Some(gate) = compiled.gate {
                let rep = engine::run(
                    &gate,
                    &Options {
                        root: loaded.root.clone(),
                        spec_rel: loaded.spec_rel.clone(),
                        base: opts.base.clone(),
                        only: Vec::new(),
                        fail_fast: false,
                        allow_ruler_changes: false,
                        strict: false,
                        only_new: false,
                        skip_exec: opts.static_only,
                        save_failure: None,
                    },
                );
                rep.requirements
                    .iter()
                    .flat_map(|r| {
                        let rid = r.id.clone().unwrap_or_else(|| "-".into());
                        r.checks
                            .iter()
                            .filter(|c| c.status == Status::Fail)
                            .map(move |c| format!("{rid}: {} — {}", c.label, c.summary))
                    })
                    .collect()
            } else {
                compiled
                    .diagnostics
                    .iter()
                    .filter(|d| d.is_error())
                    .map(|d| format!("spec {}: {}", d.code, d.message))
                    .collect()
            };

            let added: Vec<String> = cur_failures
                .iter()
                .filter(|f| !prev_failures.contains(f))
                .cloned()
                .collect();
            let resolved: Vec<String> = prev_failures
                .iter()
                .filter(|f| !cur_failures.contains(f))
                .cloned()
                .collect();

            let ev = WatchEvent {
                event: event_kind,
                passed: cur_failures.is_empty(),
                fail_count: cur_failures.len(),
                added_failures: added,
                resolved_failures: resolved,
            };
            if opts.ndjson {
                println!("{}", serde_json::to_string(&ev).expect("json"));
            } else {
                let badge = if ev.passed {
                    paint("CLEAN", Tone::Ok, opts.color)
                } else {
                    paint(
                        &format!("BLOCKED ({})", ev.fail_count),
                        Tone::Error,
                        opts.color,
                    )
                };
                println!("[{}] {badge}", ev.event);
                for f in &ev.added_failures {
                    println!("  {} {f}", paint("+", Tone::Error, opts.color));
                }
                for f in &ev.resolved_failures {
                    println!("  {} resolved: {f}", paint("✓", Tone::Ok, opts.color));
                }
            }

            prev_failures = cur_failures;
            emitted += 1;
            if opts.max_events.is_some_and(|m| emitted >= m) {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(opts.interval_ms.max(50)));
    }
    Ok(())
}

fn workspace_stamp(root: &Path) -> (String, BTreeMap<String, (u64, u128)>) {
    let head = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    let ws = engine::workspace::Workspace::scan(root, "HEAD");
    let mut map = BTreeMap::new();
    for rel in &ws.files {
        if let Ok(md) = std::fs::metadata(ws.abs(rel)) {
            let mtime = md
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            map.insert(rel.clone(), (md.len(), mtime));
        }
    }
    (head, map)
}

fn binary_on_path(bin: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&paths).any(|dir| {
        let found = dir.join(bin).is_file();
        #[cfg(windows)]
        let found = found || dir.join(format!("{bin}.exe")).is_file();
        found
    })
}

/// Resolve the repo-local Git hooks directory, refusing to touch a shared
/// `core.hooksPath` pointing outside `root`.
fn resolve_git_hooks_dir(root: &Path) -> Result<PathBuf, String> {
    if !root.join(".git").exists() {
        return Err("not a git repository; cannot manage git-pre-commit hook".into());
    }
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["config", "--get", "core.hooksPath"])
        .output();
    if let Ok(o) = out {
        if o.status.success() {
            let configured = String::from_utf8_lossy(&o.stdout).trim().to_string();
            if !configured.is_empty() {
                let p = PathBuf::from(&configured);
                let resolved = if p.is_absolute() { p } else { root.join(&p) };
                let canon_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
                let canon_dir = resolved.canonicalize().unwrap_or_else(|_| resolved.clone());
                if !canon_dir.starts_with(&canon_root) {
                    return Err(format!(
                        "refusing to modify external core.hooksPath `{configured}` outside repository root"
                    ));
                }
                return Ok(resolved);
            }
        }
    }
    Ok(root.join(".git/hooks"))
}

#[derive(Debug, Serialize)]
pub struct HookStatusReport {
    pub claude_session_start: bool,
    pub claude_guard: bool,
    pub claude_post_tool_use: bool,
    pub claude_stop: bool,
    pub git_pre_commit: bool,
}

pub fn hook_status(root: &Path) -> HookStatusReport {
    let settings = std::fs::read_to_string(root.join(".claude/settings.json")).unwrap_or_default();
    let pre_commit = resolve_git_hooks_dir(root)
        .ok()
        .and_then(|d| std::fs::read_to_string(d.join("pre-commit")).ok())
        .is_some_and(|t| t.contains(PRE_COMMIT_START));
    HookStatusReport {
        claude_session_start: settings.contains("claude-session-start"),
        claude_guard: settings.contains("claude-guard"),
        claude_post_tool_use: settings.contains("claude-post-tool-use"),
        claude_stop: settings.contains("claude-stop"),
        git_pre_commit: pre_commit,
    }
}

// ============================================================================
// `meta hook install / uninstall / status`
// ============================================================================

pub fn install_hooks(root: &Path, target: &str, spec_rel: &str) -> Result<Vec<String>, String> {
    let mut actions = Vec::new();
    if matches!(target, "claude-code" | "all") {
        let settings = root.join(".claude/settings.json");
        init::install_claude_hooks(&settings, spec_rel)?;
        actions.push(format!(
            "installed Claude Code hooks (SessionStart, PreToolUse, PostToolUse, Stop) in {}",
            settings.display()
        ));
        let skill_dir = root.join(".claude/skills");
        let written = skills::install_skills(&skill_dir, false)?;
        if !written.is_empty() {
            actions.push(format!(
                "installed {} Agent Skill(s) in {}",
                written.len(),
                skill_dir.display()
            ));
        }
    }
    if matches!(target, "git-pre-commit" | "all") {
        let hooks_dir = resolve_git_hooks_dir(root)?;
        let hook_path = hooks_dir.join("pre-commit");
        std::fs::create_dir_all(&hooks_dir).map_err(|e| format!("cannot create hooks dir: {e}"))?;
        let existing = std::fs::read_to_string(&hook_path).unwrap_or_else(|_| "#!/bin/sh\n".into());
        // Staged-index snapshot execution: checks out the exact staged Git index
        // into an isolated temp dir (with EOL/smudge filters disabled) so unstaged
        // worktree edits cannot hide staged violations or cause false failures.
        let block = format!(
            "{PRE_COMMIT_START}\n\
             _meta_snap=$(mktemp -d \"${{TMPDIR:-/tmp}}/meta-pre-commit.XXXXXX\")\n\
             trap 'rm -rf \"$_meta_snap\"' EXIT\n\
             git -c core.autocrlf=false checkout-index -a -f --prefix=\"$_meta_snap/\" || exit 1\n\
             if [ -f \"$_meta_snap/{spec_rel}\" ]; then\n\
               _meta_allow=\"\"\n\
               if [ \"$(git config --bool --get meta.architect 2>/dev/null)\" = \"true\" ]; then\n\
                 _meta_allow=\"--allow-ruler-changes --strict\"\n\
               fi\n\
               meta check $_meta_allow --root \"$_meta_snap\" \"$_meta_snap/{spec_rel}\" || exit 1\n\
             fi\n\
             {PRE_COMMIT_END}\n"
        );
        let updated = if existing.contains(PRE_COMMIT_START) {
            replace_managed_block(&existing, &block)
        } else {
            let sep = if existing.ends_with('\n') { "" } else { "\n" };
            format!("{existing}{sep}{block}")
        };
        std::fs::write(&hook_path, updated)
            .map_err(|e| format!("cannot write {}: {e}", hook_path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&hook_path, std::fs::Permissions::from_mode(0o755));
        }
        actions.push(format!(
            "installed staged-snapshot git pre-commit hook in {}",
            hook_path.display()
        ));
    }
    Ok(actions)
}

pub fn uninstall_hooks(root: &Path, target: &str) -> Result<Vec<String>, String> {
    let mut actions = Vec::new();
    if matches!(target, "git-pre-commit" | "all") {
        let hooks_dir = resolve_git_hooks_dir(root)?;
        let hook_path = hooks_dir.join("pre-commit");
        if let Ok(existing) = std::fs::read_to_string(&hook_path) {
            if existing.contains(PRE_COMMIT_START) {
                let updated = replace_managed_block(&existing, "");
                std::fs::write(&hook_path, updated)
                    .map_err(|e| format!("cannot update {}: {e}", hook_path.display()))?;
                actions.push(format!("removed meta block from {}", hook_path.display()));
            }
        }
    }
    if matches!(target, "claude-code" | "all") {
        let settings = root.join(".claude/settings.json");
        if let Ok(text) = std::fs::read_to_string(&settings) {
            if let Ok(mut root_val) = serde_json::from_str::<Value>(&text) {
                if let Some(hooks) = root_val.get_mut("hooks").and_then(Value::as_object_mut) {
                    for event in ["SessionStart", "PreToolUse", "PostToolUse", "Stop"] {
                        if let Some(arr) = hooks.get_mut(event).and_then(Value::as_array_mut) {
                            arr.retain(|entry| !entry.to_string().contains("meta hook"));
                        }
                    }
                }
                let out = serde_json::to_string_pretty(&root_val).expect("json") + "\n";
                std::fs::write(&settings, out)
                    .map_err(|e| format!("cannot update {}: {e}", settings.display()))?;
                actions.push(format!("removed meta hooks from {}", settings.display()));
            }
        }
    }
    Ok(actions)
}

fn replace_managed_block(existing: &str, replacement: &str) -> String {
    let Some(start) = existing.find(PRE_COMMIT_START) else {
        return existing.to_string();
    };
    let Some(end_rel) = existing[start..].find(PRE_COMMIT_END) else {
        return existing.to_string();
    };
    let end = start + end_rel + PRE_COMMIT_END.len();
    let end = if existing[end..].starts_with('\n') {
        end + 1
    } else {
        end
    };
    format!("{}{replacement}{}", &existing[..start], &existing[end..])
}
