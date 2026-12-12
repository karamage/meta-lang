//! Codebase intelligence, reflexion-model reconciliation, per-file edit
//! contracts, system maps, token-budgeted inspection, provenance history, and
//! semantic contract diffs.

pub mod contract;
pub mod diff;
pub mod index;
pub mod query;
pub mod reconcile;
pub mod scan;

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::process::Command;

use serde::Serialize;

pub const DEFAULT_GIT_WINDOW: usize = 300;
const MAX_COCHANGE_COMMIT_FILES: usize = 50;
const MIN_COCHANGE_SHARED: usize = 3;

#[derive(Debug, Clone, Serialize)]
pub struct Hotspot {
    pub file: String,
    pub commits: usize,
    pub loc: usize,
    pub score: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct CoChange {
    pub a: String,
    pub b: String,
    pub shared_commits: usize,
    pub jaccard: f64,
    pub has_import: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct GitActivity {
    pub commits_scanned: usize,
    pub file_commits: BTreeMap<String, usize>,
    pub pair_commits: Vec<(String, String, usize, f64)>,
}

/// Inspect up to `window` recent first-parent Git commits to compute file churn
/// and co-change Jaccard similarity (skipping bulk commits touching >50 files).
pub fn git_activity(root: &Path, window: usize) -> GitActivity {
    if window == 0 {
        return GitActivity::default();
    }
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "-c",
            "core.quotepath=off",
            "log",
            "--first-parent",
            "--no-merges",
            "--name-only",
            "--format=COMMIT:%H",
            "-n",
            &window.to_string(),
        ])
        .output();
    let Ok(out) = out else {
        return GitActivity::default();
    };
    if !out.status.success() {
        return GitActivity::default();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut commits: Vec<Vec<String>> = Vec::new();
    let mut current: Option<Vec<String>> = None;
    for line in text.lines() {
        if line.starts_with("COMMIT:") {
            if let Some(files) = current.take() {
                commits.push(files);
            }
            current = Some(Vec::new());
        } else {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                if let Some(files) = current.as_mut() {
                    if !files.iter().any(|f| f == trimmed) {
                        files.push(trimmed.to_string());
                    }
                }
            }
        }
    }
    if let Some(files) = current {
        commits.push(files);
    }

    let mut file_commits: BTreeMap<String, usize> = BTreeMap::new();
    let mut pairs: HashMap<(String, String), usize> = HashMap::new();
    for files in &commits {
        for f in files {
            *file_commits.entry(f.clone()).or_insert(0) += 1;
        }
        if files.len() > MAX_COCHANGE_COMMIT_FILES || files.len() < 2 {
            continue;
        }
        let mut sorted = files.clone();
        sorted.sort();
        for i in 0..sorted.len() {
            for j in (i + 1)..sorted.len() {
                *pairs
                    .entry((sorted[i].clone(), sorted[j].clone()))
                    .or_insert(0) += 1;
            }
        }
    }

    let mut pair_commits: Vec<(String, String, usize, f64)> = pairs
        .into_iter()
        .filter(|(_, shared)| *shared >= MIN_COCHANGE_SHARED)
        .map(|((a, b), shared)| {
            let ca = file_commits.get(&a).copied().unwrap_or(shared);
            let cb = file_commits.get(&b).copied().unwrap_or(shared);
            let denom = (ca + cb).saturating_sub(shared).max(1);
            let jaccard = shared as f64 / denom as f64;
            (a, b, shared, (jaccard * 1000.0).round() / 1000.0)
        })
        .collect();
    pair_commits.sort_by(|x, y| {
        y.2.cmp(&x.2)
            .then_with(|| y.3.total_cmp(&x.3))
            .then_with(|| x.0.cmp(&y.0))
    });

    GitActivity {
        commits_scanned: commits.len(),
        file_commits,
        pair_commits,
    }
}

/// True if a workspace path is likely a test, benchmark, example, or doc file
/// rather than production source.
pub fn is_non_production(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.starts_with("tests/")
        || lower.starts_with("test/")
        || lower.starts_with("benches/")
        || lower.starts_with("bench/")
        || lower.starts_with("examples/")
        || lower.starts_with("docs/")
        || lower.contains("/tests/")
        || lower.contains("/__tests__/")
        || lower.ends_with("_test.go")
        || lower.ends_with("_test.rs")
        || lower.ends_with(".test.ts")
        || lower.ends_with(".test.tsx")
        || lower.ends_with(".test.js")
        || lower.ends_with(".spec.ts")
        || lower.ends_with(".spec.tsx")
        || lower.ends_with(".spec.js")
        || path
            .rsplit('/')
            .next()
            .is_some_and(|f| f.starts_with("test_"))
}

pub fn is_source_file(path: &str) -> bool {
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
            | "java"
            | "kt"
            | "kts"
            | "scala"
    )
}

/// Estimate LLM tokens deterministically (`ceil(chars / 4)`).
pub fn estimate_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}
