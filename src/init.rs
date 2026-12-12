//! `meta init`: scaffold a starter gate for the current project, and wire the
//! gate into Claude Code hooks.

use std::path::Path;

use serde_json::{json, Value};

use crate::emit::REPO_URL;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Project {
    Rust,
    Node,
    Python,
    Go,
    Generic,
}

impl Project {
    pub fn name(self) -> &'static str {
        match self {
            Project::Rust => "Rust",
            Project::Node => "JavaScript/TypeScript",
            Project::Python => "Python",
            Project::Go => "Go",
            Project::Generic => "generic",
        }
    }
}

pub fn detect(dir: &Path) -> Project {
    if dir.join("Cargo.toml").exists() {
        Project::Rust
    } else if dir.join("package.json").exists() {
        Project::Node
    } else if dir.join("pyproject.toml").exists()
        || dir.join("requirements.txt").exists()
        || dir.join("setup.py").exists()
    {
        Project::Python
    } else if dir.join("go.mod").exists() {
        Project::Go
    } else {
        Project::Generic
    }
}

fn spec_name(dir: &Path) -> String {
    let raw = dir
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "project".into());
    let clean: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    if clean
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
    {
        clean
    } else {
        format!("\"{raw}\"")
    }
}

fn node_runner(dir: &Path) -> &'static str {
    if dir.join("pnpm-lock.yaml").exists() {
        "pnpm"
    } else if dir.join("yarn.lock").exists() {
        "yarn"
    } else if dir.join("bun.lockb").exists() || dir.join("bun.lock").exists() {
        "bun"
    } else {
        "npm"
    }
}

fn node_scripts(dir: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(dir.join("package.json")) else {
        return vec![];
    };
    let Ok(v) = serde_json::from_str::<Value>(&text) else {
        return vec![];
    };
    v.get("scripts")
        .and_then(Value::as_object)
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default()
}

pub fn template(dir: &Path, project: Project) -> String {
    let name = spec_name(dir);
    let header = format!(
        "// Quality gate for this repository, written in meta-lang.\n\
         // `meta check` compiles this spec and runs it; agents may not change it.\n\
         // Language reference: {REPO_URL}/blob/main/docs/language.md\n"
    );
    let body = match project {
        Project::Rust => r#"  // The ruler: files the implementing agent must never change.
  protect "tests/**"

  req BUILD "Formatted and lint-clean" {
    run "cargo fmt --all -- --check" timeout 2m
      hint "Run `cargo fmt --all`."
    run "cargo clippy --all-targets -- -D warnings" timeout 10m
  }

  req TEST "The test suite passes" {
    run "cargo test --quiet" timeout 15m
  }

  req HYGIENE "The change does not cheat" {
    added lines in "**/*.rs" must not contain ESCAPE_HATCHES
      hint "Fix the warning instead of silencing it."
    added lines in "**/*.rs" must not contain TEST_SKIPS
    added lines in "src/**" must not contain DEBUG_LEFTOVERS
    added lines in "**" must not contain SECRETS
  }
"#
        .to_string(),
        Project::Node => {
            let runner = node_runner(dir);
            let scripts = node_scripts(dir);
            let run = |s: &str| {
                if runner == "npm" && s != "test" {
                    format!("npm run {s}")
                } else {
                    format!("{runner} {s}")
                }
            };
            let mut build = String::new();
            for s in ["typecheck", "lint", "build"] {
                if scripts.iter().any(|k| k == s) {
                    build.push_str(&format!("    run \"{}\" timeout 5m\n", run(s)));
                }
            }
            if build.is_empty() {
                build.push_str("    run \"npx tsc --noEmit\" timeout 5m\n");
            }
            format!(
                r#"  // The ruler: files the implementing agent must never change.
  protect "tests/**", "tsconfig.json", "eslint.config.*"

  req BUILD "Type-checks and lints" {{
{build}  }}

  req TEST "The test suite passes" {{
    run "{test}" timeout 10m
  }}

  req HYGIENE "The change does not cheat" {{
    added lines in "**/*.{{ts,tsx,js,jsx,mjs,cjs}}" must not contain ESCAPE_HATCHES
      hint "Fix the type or lint error instead of silencing it."
    added lines in "**/*.{{ts,tsx,js,jsx,mjs,cjs}}" must not contain TEST_SKIPS
    added lines in "src/**" must not contain DEBUG_LEFTOVERS
    added lines in "**" must not contain SECRETS
  }}
"#,
                test = run("test")
            )
        }
        Project::Python => r#"  // The ruler: files the implementing agent must never change.
  protect "tests/**"

  req TEST "The test suite passes" {
    run "python -m pytest -q" timeout 10m
  }

  req HYGIENE "The change does not cheat" {
    added lines in "**/*.py" must not contain ESCAPE_HATCHES
      hint "Fix the type or lint error instead of silencing it."
    added lines in "**/*.py" must not contain TEST_SKIPS
    added lines in "**/*.py" must not contain DEBUG_LEFTOVERS
    added lines in "**" must not contain SECRETS
  }
"#
        .to_string(),
        Project::Go => r#"  // The ruler: files the implementing agent must never change.
  protect "**/*_acceptance_test.go"

  req BUILD "Formatted and vetted" {
    run "gofmt -l ." timeout 2m
      expect stdout is empty
      hint "Run `gofmt -w .`."
    run "go vet ./..." timeout 5m
  }

  req TEST "The test suite passes" {
    run "go test ./..." timeout 10m
  }

  req HYGIENE "The change does not cheat" {
    added lines in "**/*.go" must not contain ESCAPE_HATCHES
    added lines in "**/*.go" must not contain TEST_SKIPS
    added lines in "**" must not contain SECRETS
  }
"#
        .to_string(),
        Project::Generic => r#"  // The ruler: files the implementing agent must never change.
  // protect "tests/**"

  req README "The project explains itself" {
    file "README.md" exists
  }

  req HYGIENE "The change does not leak secrets" {
    added lines in "**" must not contain SECRETS
  }

  // Add requirements that encode *your* definition of done, e.g.:
  // req TEST "The test suite passes" {
  //   run "make test" timeout 10m
  // }
"#
        .to_string(),
    };
    let next = format!(
        "\n  // Next: write subtle business rules as a `decision` table or a `machine`,\n  \
         // prove them with `meta verify`, and hold the code to them with `bind`.\n  \
         // Example: {REPO_URL}/tree/main/examples/escrow\n"
    );
    format!("{header}spec {name} {{\n  tier standard\n\n{body}{next}}}\n")
}

/// Merge meta's hooks into a Claude Code settings file, preserving
/// everything else. Returns true if the file changed.
pub fn install_claude_hooks(settings_path: &Path, spec_rel: &str) -> Result<bool, String> {
    let mut root: Value = if settings_path.exists() {
        let text = std::fs::read_to_string(settings_path).map_err(|e| e.to_string())?;
        if text.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(&text)
                .map_err(|e| format!("{} is not valid JSON: {e}", settings_path.display()))?
        }
    } else {
        json!({})
    };
    let obj = root
        .as_object_mut()
        .ok_or_else(|| format!("{} must contain a JSON object", settings_path.display()))?;
    let hooks = obj.entry("hooks").or_insert_with(|| json!({}));
    let hooks = hooks
        .as_object_mut()
        .ok_or_else(|| "`hooks` must be an object".to_string())?;

    let spec_arg = format!("\"$CLAUDE_PROJECT_DIR/{spec_rel}\"");
    let wanted = [
        (
            "SessionStart",
            json!({
                "hooks": [{ "type": "command", "command": format!("meta hook claude-session-start --spec {spec_arg}") }]
            }),
            "meta hook claude-session-start",
        ),
        (
            "PreToolUse",
            json!({
                "matcher": "Edit|MultiEdit|Write|NotebookEdit|Bash",
                "hooks": [{ "type": "command", "command": format!("meta hook claude-guard --spec {spec_arg}") }]
            }),
            "meta hook claude-guard",
        ),
        (
            "PostToolUse",
            json!({
                "matcher": "Edit|MultiEdit|Write",
                "hooks": [{ "type": "command", "command": format!("meta hook claude-post-tool-use --spec {spec_arg}") }]
            }),
            "meta hook claude-post-tool-use",
        ),
        (
            "Stop",
            json!({
                "hooks": [{ "type": "command", "command": format!("meta hook claude-stop --spec {spec_arg}"), "timeout": 1800 }]
            }),
            "meta hook claude-stop",
        ),
    ];
    let mut changed = false;
    for (event, entry, marker) in wanted {
        let list = hooks.entry(event).or_insert_with(|| json!([]));
        let arr = list
            .as_array_mut()
            .ok_or_else(|| format!("`hooks.{event}` must be an array"))?;
        let present = arr.iter().any(|e| e.to_string().contains(marker));
        if !present {
            arr.push(entry);
            changed = true;
        }
    }
    if changed {
        if let Some(parent) = settings_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let text = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())? + "\n";
        std::fs::write(settings_path, text).map_err(|e| e.to_string())?;
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compile::compile;
    use crate::diag::Source;

    #[test]
    fn every_template_compiles() {
        let dir = std::env::temp_dir();
        for p in [
            Project::Rust,
            Project::Node,
            Project::Python,
            Project::Go,
            Project::Generic,
        ] {
            let t = template(&dir, p);
            let c = compile(&Source::new("gate.meta", t.clone()));
            assert!(
                !c.has_errors(),
                "{p:?} template does not compile:\n{t}\n{:#?}",
                c.diagnostics
            );
            let formatted = crate::fmt::format(&t).unwrap();
            assert_eq!(formatted, t, "{p:?} template is not fmt-clean");
        }
    }

    #[test]
    fn merges_hooks_idempotently() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".claude/settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"model":"opus","hooks":{"Stop":[{"hooks":[{"type":"command","command":"echo hi"}]}]}}"#).unwrap();
        assert!(install_claude_hooks(&path, "gate.meta").unwrap());
        assert!(!install_claude_hooks(&path, "gate.meta").unwrap());
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(v["model"], "opus");
        assert_eq!(v["hooks"]["Stop"].as_array().unwrap().len(), 2);
        assert_eq!(v["hooks"]["PreToolUse"].as_array().unwrap().len(), 1);
    }
}
