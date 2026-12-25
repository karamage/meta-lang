//! Checks on the text of whole files: patterns, match counts and sizes.

use super::workspace::{line_starts, position, snippet};
use super::{count, Ctx, Finding, Outcome};
use crate::ir::{FileSet, Pattern};

impl Ctx<'_> {
    pub(super) fn contains(&self, set: &FileSet, pattern: &Pattern) -> Outcome {
        let files = self.select(set);
        if files.is_empty() {
            return self.vacuous(set);
        }
        let mut findings = Vec::new();
        for f in &files {
            if let Some(text) = self.ws.read_text(f) {
                if !pattern.regex.is_match(&text) {
                    findings.push(Finding::at(
                        f,
                        None,
                        None,
                        format!("does not contain {}", pattern.source),
                    ));
                }
            }
        }
        if findings.is_empty() {
            Outcome::pass(format!(
                "all {} contain {}",
                count(files.len(), "file"),
                pattern.source
            ))
        } else {
            Outcome::fail(
                format!(
                    "{} of {} do not contain {}",
                    findings.len(),
                    count(files.len(), "file"),
                    pattern.source
                ),
                findings,
            )
        }
    }

    pub(super) fn not_contains(&self, set: &FileSet, pattern: &Pattern) -> Outcome {
        let files = self.select(set);
        if files.is_empty() {
            return self.vacuous(set);
        }
        let (findings, hit_files) = self.matches(&files, pattern);
        if findings.is_empty() {
            Outcome::pass(format!("no matches in {}", count(files.len(), "file")))
        } else {
            Outcome::fail(
                format!(
                    "{} in {}",
                    count(findings.len(), "forbidden match"),
                    count(hit_files, "file")
                ),
                findings,
            )
        }
    }

    /// Existing uses are tolerated, but their number may only go down.
    pub(super) fn max_matches(&self, set: &FileSet, pattern: &Pattern, max: usize) -> Outcome {
        let files = self.select(set);
        if files.is_empty() {
            return self.vacuous(set);
        }
        let (findings, _) = self.matches(&files, pattern);
        let n = findings.len();
        if n > max {
            return Outcome::fail(
                format!("{} (limit {max}): {} too many", count(n, "match"), n - max),
                findings,
            );
        }
        Outcome::pass(match n {
            _ if n == max => format!("{} (limit {max})", count(n, "match")),
            0 => format!("no matches left (limit {max}): write `must not contain` to keep it so"),
            _ => format!(
                "{} (limit {max}): lower the limit to {n} to keep the gain",
                count(n, "match")
            ),
        })
    }

    /// Every match of `pattern`, and the number of files with at least one.
    fn matches(&self, files: &[&str], pattern: &Pattern) -> (Vec<Finding>, usize) {
        let mut findings = Vec::new();
        let mut hit_files = 0;
        for f in files {
            let Some(text) = self.ws.read_text(f) else {
                continue;
            };
            let before = findings.len();
            let mut starts: Option<Vec<usize>> = None;
            for m in pattern.regex.find_iter(&text) {
                let starts = starts.get_or_insert_with(|| line_starts(&text));
                let (line, col) = position(&text, starts, m.start());
                findings.push(
                    Finding::at(
                        f,
                        Some(line),
                        Some(col),
                        format!("matches {}", pattern.source),
                    )
                    .snippet(snippet(&text, starts, line)),
                );
            }
            hit_files += usize::from(findings.len() > before);
        }
        (findings, hit_files)
    }

    pub(super) fn max_lines(&self, set: &FileSet, max: usize) -> Outcome {
        self.max_size(set, max, "lines", |f| {
            self.ws.read_text(f).map(|text| text.lines().count())
        })
    }

    pub(super) fn max_bytes(&self, set: &FileSet, max: usize) -> Outcome {
        self.max_size(set, max, "bytes", |f| {
            let meta = std::fs::metadata(self.ws.abs(f)).ok()?;
            usize::try_from(meta.len()).ok()
        })
    }

    fn max_size(
        &self,
        set: &FileSet,
        max: usize,
        unit: &str,
        size: impl Fn(&str) -> Option<usize>,
    ) -> Outcome {
        let files = self.select(set);
        if files.is_empty() {
            return self.vacuous(set);
        }
        let findings: Vec<Finding> = files
            .iter()
            .filter_map(|f| size(f).filter(|n| *n > max).map(|n| (f, n)))
            .map(|(f, n)| Finding::at(f, None, None, format!("has {n} {unit} (limit {max})")))
            .collect();
        if findings.is_empty() {
            Outcome::pass(format!(
                "all {} are within {max} {unit}",
                count(files.len(), "file")
            ))
        } else {
            Outcome::fail(
                format!("{} over {max} {unit}", count(findings.len(), "file")),
                findings,
            )
        }
    }
}
