//! Git integration: which files changed since the diff base, and which lines
//! were added. Everything is read through the `git` CLI so behaviour matches
//! what developers see locally.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use crate::engine::workspace::read_text;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
    Untracked,
}

impl ChangeKind {
    pub fn verb(self) -> &'static str {
        match self {
            ChangeKind::Added => "added",
            ChangeKind::Modified => "modified",
            ChangeKind::Deleted => "deleted",
            ChangeKind::Untracked => "created (untracked)",
        }
    }
}

#[derive(Debug, Default)]
pub struct GitState {
    /// The commit the working tree is compared against, for display.
    pub base_desc: String,
    pub changed: Vec<(String, ChangeKind)>,
    /// Added lines per file: `(one-based line, text)`.
    pub added: BTreeMap<String, Vec<(usize, String)>>,
}

fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["-c", "core.quotepath=off"])
        .args(args)
        .output()
        .map_err(|e| format!("could not run git: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn is_repo(root: &Path) -> bool {
    git(root, &["rev-parse", "--is-inside-work-tree"]).is_ok_and(|s| s.trim() == "true")
}

/// Resolve the commit to diff against. `None` means the repository has no
/// commits yet, so every file counts as new.
fn resolve_base(root: &Path, base: &str) -> Result<Option<String>, String> {
    let has_head = git(root, &["rev-parse", "--verify", "-q", "HEAD"]).is_ok();
    if base == "HEAD" {
        return Ok(has_head.then(|| "HEAD".to_string()));
    }
    let target = format!("{base}^{{commit}}");
    if git(root, &["rev-parse", "--verify", "-q", &target]).is_err() {
        return Err(format!(
            "diff base `{base}` does not exist (in CI, fetch it first, e.g. `git fetch origin main`)"
        ));
    }
    if has_head {
        if let Ok(mb) = git(root, &["merge-base", base, "HEAD"]) {
            return Ok(Some(mb.trim().to_string()));
        }
    }
    Ok(Some(base.to_string()))
}

pub fn collect(root: &Path, base: &str) -> Result<GitState, String> {
    if !is_repo(root) {
        return Err("not a git repository".into());
    }
    let resolved = resolve_base(root, base)?;
    let mut state = GitState {
        base_desc: match &resolved {
            Some(r) if r == "HEAD" || r == base => base.to_string(),
            Some(r) => format!("{base} (merge-base {})", &r[..r.len().min(10)]),
            None => "empty repository".into(),
        },
        ..GitState::default()
    };

    match &resolved {
        Some(rev) => {
            let names = git(
                root,
                &[
                    "diff",
                    "--name-status",
                    "--no-renames",
                    "--relative",
                    "-z",
                    rev,
                ],
            )?;
            let mut parts = names.split('\0').filter(|s| !s.is_empty());
            while let (Some(status), Some(path)) = (parts.next(), parts.next()) {
                let kind = match status.chars().next() {
                    Some('A') => ChangeKind::Added,
                    Some('D') => ChangeKind::Deleted,
                    _ => ChangeKind::Modified,
                };
                state.changed.push((path.to_string(), kind));
            }
            let diff = git(
                root,
                &[
                    "diff",
                    "--unified=0",
                    "--no-color",
                    "--no-renames",
                    "--no-ext-diff",
                    "--relative",
                    rev,
                ],
            )?;
            state.added = parse_added_lines(&diff);
        }
        None => {
            // No commits: everything in the index counts as added.
            let cached = git(root, &["ls-files", "-z"])?;
            for path in cached.split('\0').filter(|s| !s.is_empty()) {
                state.changed.push((path.to_string(), ChangeKind::Added));
                add_whole_file(root, path, &mut state);
            }
        }
    }

    let untracked = git(root, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    for path in untracked.split('\0').filter(|s| !s.is_empty()) {
        if state.changed.iter().any(|(p, _)| p == path) {
            continue;
        }
        state
            .changed
            .push((path.to_string(), ChangeKind::Untracked));
        add_whole_file(root, path, &mut state);
    }
    state.changed.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(state)
}

fn add_whole_file(root: &Path, path: &str, state: &mut GitState) {
    if let Some(text) = read_text(&root.join(path)) {
        let lines = text
            .lines()
            .enumerate()
            .map(|(i, l)| (i + 1, l.to_string()))
            .collect();
        state.added.insert(path.to_string(), lines);
    }
}

/// Parse `git diff --unified=0` output into added lines per file.
pub fn parse_added_lines(diff: &str) -> BTreeMap<String, Vec<(usize, String)>> {
    let mut out: BTreeMap<String, Vec<(usize, String)>> = BTreeMap::new();
    let mut current: Option<String> = None;
    let mut line_no = 0usize;
    for line in diff.lines() {
        if let Some(rest) = line.strip_prefix("+++ ") {
            current = if rest == "/dev/null" {
                None
            } else {
                let p = rest.trim_matches('"');
                Some(p.strip_prefix("b/").unwrap_or(p).to_string())
            };
            continue;
        }
        if line.starts_with("--- ") || line.starts_with("diff --git") || line.starts_with("index ")
        {
            continue;
        }
        if let Some(rest) = line.strip_prefix("@@ ") {
            // @@ -a,b +c,d @@
            line_no = rest
                .split_whitespace()
                .find_map(|t| t.strip_prefix('+'))
                .and_then(|t| t.split(',').next())
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
            continue;
        }
        if let (Some(file), Some(text)) = (&current, line.strip_prefix('+')) {
            out.entry(file.clone())
                .or_default()
                .push((line_no, text.to_string()));
            line_no += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_unified_zero_diffs() {
        let diff = "\
diff --git a/src/a.ts b/src/a.ts
index 1..2 100644
--- a/src/a.ts
+++ b/src/a.ts
@@ -3,0 +4,2 @@ fn x
+// added comment
+const y = 1
@@ -10 +12 @@
-old
+new
diff --git a/gone.txt b/gone.txt
--- a/gone.txt
+++ /dev/null
@@ -1 +0,0 @@
-bye
";
        let added = parse_added_lines(diff);
        assert_eq!(
            added["src/a.ts"],
            vec![
                (4, "// added comment".to_string()),
                (5, "const y = 1".to_string()),
                (12, "new".to_string())
            ]
        );
        assert!(!added.contains_key("gone.txt"));
    }
}
