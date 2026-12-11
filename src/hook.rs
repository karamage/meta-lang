//! Claude Code hook integrations.
//!
//! * `claude-guard` (PreToolUse): refuses edits to protected files *before*
//!   they happen. Exit code 2 blocks the tool call and feeds the reason back
//!   to the agent.
//! * `claude-stop` (Stop): runs the gate when the agent wants to finish. If
//!   the gate fails, exit code 2 keeps the agent working, with the agent
//!   report as its next instruction.

use std::path::{Path, PathBuf};

use regex::Regex;
use serde_json::Value;

use crate::compile::globset_of;
use crate::ir::Gate;
use crate::lock::LOCK_FILE;

/// Outcome of a hook: the exit code and what to print on stderr.
pub struct HookResult {
    pub code: i32,
    pub stderr: String,
}

impl HookResult {
    pub fn allow() -> Self {
        HookResult {
            code: 0,
            stderr: String::new(),
        }
    }

    pub fn block(msg: String) -> Self {
        HookResult {
            code: 2,
            stderr: msg,
        }
    }
}

/// Paths named by a PreToolUse payload, plus the Bash command if any.
pub fn tool_targets(payload: &Value) -> (Vec<String>, Option<String>) {
    let input = &payload["tool_input"];
    let mut paths = Vec::new();
    for key in ["file_path", "notebook_path", "path"] {
        if let Some(p) = input.get(key).and_then(Value::as_str) {
            paths.push(p.to_string());
        }
    }
    let command = input
        .get("command")
        .and_then(Value::as_str)
        .map(str::to_string);
    (paths, command)
}

/// Make `path` relative to `root`, resolving symlinks where possible. Returns
/// `None` for paths outside the root.
pub fn relativize(root: &Path, path: &str, cwd: &Path) -> Option<String> {
    let p = PathBuf::from(path);
    let abs = if p.is_absolute() { p } else { cwd.join(p) };
    // New files (and new directories) do not exist yet: resolve the deepest
    // existing ancestor and re-attach the rest.
    let mut existing = abs.as_path();
    let mut rest = Vec::new();
    let base = loop {
        if let Ok(c) = existing.canonicalize() {
            break c;
        }
        rest.push(existing.file_name()?.to_os_string());
        existing = existing.parent()?;
    };
    let mut resolved = base;
    for part in rest.iter().rev() {
        if part == ".." {
            resolved.pop();
        } else if part != "." {
            resolved.push(part);
        }
    }
    let root = root.canonicalize().ok()?;
    let rel = resolved.strip_prefix(&root).ok()?;
    Some(crate::engine::workspace::to_slash(rel))
}

pub struct Guard<'a> {
    pub gate: &'a Gate,
    pub spec_rel: &'a str,
}

impl Guard<'_> {
    pub fn is_protected(&self, rel: &str) -> bool {
        rel == self.spec_rel || rel == LOCK_FILE || self.gate.protect.matches(rel)
    }

    fn rule_for(&self, rel: &str) -> String {
        if rel == self.spec_rel {
            "it is the quality gate spec".into()
        } else if rel == LOCK_FILE {
            "it pins the quality gate's integrity hashes".into()
        } else {
            let globs = &self.gate.protect.include;
            let hit = globs
                .iter()
                .find(|g| globset_of([g.as_str()]).is_match(rel))
                .cloned()
                .unwrap_or_default();
            format!("it matches `protect \"{hit}\"` in {}", self.spec_rel)
        }
    }

    fn message(&self, what: &str) -> String {
        format!(
            "BLOCKED by meta-lang quality gate: {what}.\n\
             Protected files define how your work is judged; changing them would make the gate meaningless.\n\
             Fix the implementation instead. If the gate itself is wrong, stop and tell the human maintainer.\n"
        )
    }

    /// Decide on a PreToolUse payload.
    pub fn check(&self, root: &Path, payload: &Value) -> HookResult {
        // @meta-label ruler-guard
        let cwd = payload
            .get("cwd")
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .unwrap_or_else(|| root.to_path_buf());
        let (paths, command) = tool_targets(payload);
        for p in &paths {
            if let Some(rel) = relativize(root, p, &cwd) {
                if self.is_protected(&rel) {
                    return HookResult::block(
                        self.message(&format!("`{rel}` is protected ({})", self.rule_for(&rel))),
                    );
                }
            }
        }
        if let Some(cmd) = command {
            if let Some(why) = self.dangerous_command(&cmd) {
                return HookResult::block(self.message(&why));
            }
        }
        HookResult::allow()
    }

    /// Best-effort detection of shell commands that would rewrite the ruler.
    fn dangerous_command(&self, cmd: &str) -> Option<String> {
        let meta_bypass =
            Regex::new(r"\bmeta\s+lock\b|--allow-ruler-changes").expect("static regex");
        if meta_bypass.is_match(cmd) {
            return Some(
                "re-locking or bypassing the gate is reserved for the human maintainer".into(),
            );
        }
        let writes = Regex::new(
            r"(?:^|[^<>&0-9])>>?|\btee\b|\brm\b|\bmv\b|\bcp\b|\bsed\s+(?:-[a-zA-Z]*\s+)*-[a-zA-Z]*i|\bperl\s+-[a-zA-Z]*i|\btruncate\b|\bunlink\b|\bdd\b|\bpatch\b|\bln\b|\bchmod\b|\bgit\s+(?:checkout|restore|rm|mv|reset|stash|apply|am)\b",
        )
        .expect("static regex");
        if !writes.is_match(cmd) {
            return None;
        }
        let mut needles: Vec<String> = vec![self.spec_rel.to_string(), LOCK_FILE.to_string()];
        for g in &self.gate.protect.include {
            let prefix: String = g
                .chars()
                .take_while(|c| !matches!(c, '*' | '?' | '[' | '{'))
                .collect();
            let prefix = prefix.trim_end_matches('/');
            if prefix.len() >= 3 {
                needles.push(prefix.to_string());
            }
        }
        needles
            .into_iter()
            .find(|n| cmd.contains(n.as_str()))
            .map(|n| format!("this command appears to modify the protected path `{n}`"))
    }
}

/// State file counting consecutive Stop-hook blocks, so a gate that can never
/// pass does not trap the agent forever.
pub fn counter_path(root: &Path) -> PathBuf {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in root.to_string_lossy().bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    std::env::temp_dir().join(format!("meta-stop-hook-{h:016x}"))
}

pub fn bump_counter(root: &Path) -> u32 {
    let path = counter_path(root);
    let n = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .unwrap_or(0)
        + 1;
    let _ = std::fs::write(&path, n.to_string());
    n
}

pub fn reset_counter(root: &Path) {
    let _ = std::fs::remove_file(counter_path(root));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compile::compile;
    use crate::diag::Source;
    use serde_json::json;

    fn gate() -> Gate {
        compile(&Source::new(
            "gate.meta",
            r#"spec t { protect "tests/acceptance/**", "tsconfig.json" file "a" exists }"#,
        ))
        .gate
        .unwrap()
    }

    #[test]
    fn blocks_protected_edits_and_allows_others() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("tests/acceptance")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        let g = gate();
        let guard = Guard {
            gate: &g,
            spec_rel: "gate.meta",
        };
        let edit = |p: &str| json!({"tool_name": "Edit", "cwd": root, "tool_input": {"file_path": root.join(p)}});
        assert_eq!(
            guard
                .check(root, &edit("tests/acceptance/login.test.ts"))
                .code,
            2
        );
        assert_eq!(guard.check(root, &edit("gate.meta")).code, 2);
        assert_eq!(guard.check(root, &edit("meta.lock")).code, 2);
        assert_eq!(guard.check(root, &edit("tsconfig.json")).code, 2);
        assert_eq!(guard.check(root, &edit("src/app.ts")).code, 0);
        // Relative paths are resolved against the payload's cwd.
        let rel = json!({"tool_name": "Write", "cwd": root, "tool_input": {"file_path": "tests/acceptance/new.ts"}});
        assert_eq!(guard.check(root, &rel).code, 2);
        // Files in directories that do not exist yet are still resolved.
        assert_eq!(
            guard
                .check(root, &edit("tests/acceptance/new/deep/x.ts"))
                .code,
            2
        );
    }

    #[test]
    fn blocks_dangerous_shell_commands() {
        let dir = tempfile::tempdir().unwrap();
        let g = gate();
        let guard = Guard {
            gate: &g,
            spec_rel: "gate.meta",
        };
        let bash = |c: &str| json!({"tool_name": "Bash", "tool_input": {"command": c}});
        let root = dir.path();
        for c in [
            "sed -i 's/x/y/' tests/acceptance/a.ts",
            "echo '' > gate.meta",
            "rm -rf tests/acceptance",
            "git checkout HEAD~1 -- tsconfig.json",
            "meta lock",
            "meta check --allow-ruler-changes",
        ] {
            assert_eq!(guard.check(root, &bash(c)).code, 2, "should block: {c}");
        }
        for c in [
            "cat tests/acceptance/a.ts",
            "npm test",
            "grep -r foo src > /tmp/out",
            "meta check",
        ] {
            assert_eq!(guard.check(root, &bash(c)).code, 0, "should allow: {c}");
        }
    }
}
