//! `files <glob> must have live links`: relative links in Markdown lead to a
//! file, a heading or a line that exists.
//!
//! Web links are not followed: a gate must not depend on somebody's server.

use std::collections::{BTreeSet, HashMap};
use std::sync::LazyLock;

use regex::Regex;

use super::workspace::{line_starts, position, snippet, Workspace};
use super::{count, Ctx, Finding, Outcome};
use crate::ir::FileSet;

/// `[text](target "title")` and `![alt](<target>)`; the text may hold an image.
static INLINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"\]\(\s*(?:<([^<>\n]*)>|((?:[^\s()<>]|\([^\s()]*\))+))(?:\s+(?:"[^"]*"|'[^']*'|\([^()]*\)))?\s*\)"#)
        .expect("valid regex")
});
/// `[id]: target`, but not a footnote.
static DEFINITION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^ {0,3}\[[^\]^\n][^\]\n]*\]:[ \t]*(?:<([^<>\n]*)>|(\S+))")
        .expect("valid regex")
});
static HTML: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)<(?:a|img|source|video)\b[^>]*?\s(?:href|src)\s*=\s*(?:"([^"]*)"|'([^']*)')"#)
        .expect("valid regex")
});
static HTML_ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)<[a-z][^>]*?\s(?:id|name)\s*=\s*["']([^"']+)["']"#).expect("valid regex")
});
static HEADING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^ {0,3}#{1,6}[ \t]+(.*?)(?:[ \t]+#+)?[ \t]*$").expect("valid regex")
});
static SETEXT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^ {0,3}(\S.*?)[ \t]*\n {0,3}(?:=+|-+)[ \t]*$").expect("valid regex")
});
static LINK_TEXT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"!?\[([^\]]*)\]\([^)]*\)").expect("valid regex"));
static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^<>]*>").expect("valid regex"));
static SCHEME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:[A-Za-z][A-Za-z0-9+.\-]*:|//)").expect("valid regex"));
static LINES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^L(\d+)(?:C\d+)?(?:-L?(\d+)(?:C\d+)?)?$").expect("valid regex"));

impl Ctx<'_> {
    pub(super) fn live_links(&self, set: &FileSet) -> Outcome {
        let files = self.select(set);
        if files.is_empty() {
            return self.vacuous(set);
        }
        let mut docs = Docs::new(self.ws);
        let mut findings = Vec::new();
        let mut checked = 0;
        for f in &files {
            let Some(text) = self.ws.read_text(f) else {
                continue;
            };
            let starts = line_starts(&text);
            for (at, target) in links(&text) {
                let Some(verdict) = docs.resolve(f, &target) else {
                    continue;
                };
                checked += 1;
                if let Err(why) = verdict {
                    let (line, col) = position(&text, &starts, at);
                    findings.push(
                        Finding::at(f, Some(line), Some(col), format!("`{target}`: {why}"))
                            .snippet(snippet(&text, &starts, line)),
                    );
                }
            }
        }
        if findings.is_empty() {
            Outcome::pass(format!(
                "{} in {} resolve",
                count(checked, "relative link"),
                count(files.len(), "file")
            ))
        } else {
            Outcome::fail(
                format!(
                    "{} of {} lead nowhere",
                    findings.len(),
                    count(checked, "relative link")
                ),
                findings,
            )
        }
    }
}

struct Docs<'a> {
    ws: &'a Workspace,
    dirs: BTreeSet<&'a str>,
    anchors: HashMap<String, BTreeSet<String>>,
}

impl<'a> Docs<'a> {
    fn new(ws: &'a Workspace) -> Self {
        let mut dirs = BTreeSet::from([""]);
        for f in &ws.files {
            dirs.extend(f.match_indices('/').map(|(i, _)| &f[..i]));
        }
        Docs {
            ws,
            dirs,
            anchors: HashMap::new(),
        }
    }

    /// `None` when the link leaves the repository, so nothing here can tell.
    fn resolve(&mut self, from: &str, target: &str) -> Option<Result<(), String>> {
        if target.is_empty() || SCHEME.is_match(target) {
            return None;
        }
        let (path, fragment) = match target.split_once('#') {
            Some((p, f)) => (p, Some(f)),
            None => (target, None),
        };
        let path = percent_decode(path.split('?').next().unwrap_or(path));
        let file = if path.is_empty() {
            from.to_string()
        } else {
            join(from, &path)?
        };
        if !self.is_listed(&file) {
            let folded = file.to_lowercase();
            let twin = self.ws.files.iter().map(String::as_str);
            let twin = twin
                .chain(self.dirs.iter().copied())
                .find(|f| f.to_lowercase() == folded);
            if let Some(twin) = twin {
                return Some(Err(format!(
                    "the name is `{twin}`; upper and lower case differ"
                )));
            }
            // Ignored by git, but there: generated pages, for example.
            if !self.ws.abs(&file).exists() {
                return Some(Err(format!("`{file}` does not exist")));
            }
        }
        let fragment = percent_decode(fragment.unwrap_or(""));
        Some(self.fragment(&file, &fragment))
    }

    fn is_listed(&self, path: &str) -> bool {
        self.dirs.contains(path)
            || self
                .ws
                .files
                .binary_search_by(|f| f.as_str().cmp(path))
                .is_ok()
    }

    fn fragment(&mut self, file: &str, fragment: &str) -> Result<(), String> {
        if fragment.is_empty() || fragment == "top" {
            return Ok(());
        }
        if let Some(m) = LINES.captures(fragment) {
            let last: usize = m
                .get(2)
                .or(m.get(1))
                .map_or("", |g| g.as_str())
                .parse()
                .unwrap_or(usize::MAX);
            let have = self.ws.read_text(file).map_or(0, |t| t.lines().count());
            return if last <= have {
                Ok(())
            } else {
                Err(format!("`{file}` has only {}", count(have, "line")))
            };
        }
        let markdown = file.ends_with(".md") || file.ends_with(".markdown");
        if !markdown {
            return Ok(());
        }
        let ws = self.ws;
        let known = self
            .anchors
            .entry(file.to_string())
            .or_insert_with(|| ws.read_text(file).map(|t| anchors(&t)).unwrap_or_default());
        if known.contains(&fragment.to_lowercase()) || known.contains(fragment) {
            return Ok(());
        }
        let near = crate::diag::suggest(fragment, known.iter().map(String::as_str));
        Err(match near {
            Some(n) => format!("`{file}` has no heading `#{fragment}`; did you mean `#{n}`?"),
            None => format!("`{file}` has no heading `#{fragment}`"),
        })
    }
}

/// `target` as seen from the file `from`; `None` above the repository root.
fn join(from: &str, target: &str) -> Option<String> {
    let mut parts: Vec<&str> = if target.starts_with('/') {
        Vec::new()
    } else {
        let mut dir: Vec<&str> = from.split('/').collect();
        dir.pop();
        dir
    };
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            p => parts.push(p),
        }
    }
    Some(parts.join("/"))
}

/// Byte offset and target of every link outside code and comments.
fn links(text: &str) -> Vec<(usize, String)> {
    let prose = blank_code(text);
    let mut out: Vec<(usize, String)> = [&*INLINE, &*DEFINITION, &*HTML]
        .into_iter()
        .flat_map(|re| re.captures_iter(&prose))
        .filter_map(|c| c.get(1).or(c.get(2)))
        .map(|m| (m.start(), m.as_str().trim().to_string()))
        .collect();
    out.sort();
    out
}

/// The anchors GitHub gives to headings, and explicit HTML ids.
fn anchors(text: &str) -> BTreeSet<String> {
    let no_fences = blank(text, false);
    let mut titles: Vec<(usize, &str)> = [&*HEADING, &*SETEXT]
        .into_iter()
        .flat_map(|re| re.captures_iter(&no_fences))
        .filter_map(|c| c.get(1))
        .map(|m| (m.start(), m.as_str()))
        .collect();
    titles.sort_unstable();
    let mut out: BTreeSet<String> = HTML_ID
        .captures_iter(&no_fences)
        .map(|c| c[1].to_string())
        .collect();
    let mut used: HashMap<String, usize> = HashMap::new();
    for (_, title) in titles {
        let base = slug(title);
        let n = used.entry(base.clone()).or_insert(0);
        out.insert(if *n == 0 { base } else { format!("{base}-{n}") });
        *n += 1;
    }
    out
}

fn slug(title: &str) -> String {
    let text = LINK_TEXT.replace_all(title, "$1");
    // `Option<T>` in backticks is text, `<kbd>` outside of them is a tag.
    let text: String = text
        .split('`')
        .enumerate()
        .map(|(i, part)| match i % 2 {
            0 => TAG.replace_all(part, "").into_owned(),
            _ => part.to_string(),
        })
        .collect();
    text.trim()
        .to_lowercase()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            '-' | '_' => Some(c),
            c if c.is_alphanumeric() => Some(c),
            _ => None,
        })
        .collect()
}

fn blank_code(text: &str) -> String {
    blank(text, true)
}

/// Overwrite fenced blocks, HTML comments and (optionally) code spans with
/// spaces, so that offsets and line numbers stay the same.
fn blank(text: &str, spans: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut fence: Option<(char, usize)> = None;
    for line in text.split_inclusive('\n') {
        // Fences may sit in lists and quotes.
        let body = line.trim_start_matches([' ', '\t', '>']).trim_end();
        let mark = body.chars().next().filter(|c| matches!(c, '`' | '~'));
        let run = mark.map_or(0, |m| body.chars().take_while(|c| *c == m).count());
        match fence {
            Some((m, n)) => {
                if mark == Some(m) && run >= n && body.len() == run {
                    fence = None;
                }
                push_blank(&mut out, line);
            }
            None if run >= 3 && !(mark == Some('`') && body[run..].contains('`')) => {
                fence = mark.map(|m| (m, run));
                push_blank(&mut out, line);
            }
            None => out.push_str(line),
        }
    }
    out = blank_between(&out, "<!--", "-->");
    if spans {
        out = blank_spans(&out);
    }
    out
}

fn push_blank(out: &mut String, s: &str) {
    out.extend(s.bytes().map(|b| if b == b'\n' { '\n' } else { ' ' }));
}

fn blank_between(text: &str, open: &str, close: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find(open) {
        let end = rest[i..]
            .find(close)
            .map_or(rest.len(), |j| i + j + close.len());
        out.push_str(&rest[..i]);
        push_blank(&mut out, &rest[i..end]);
        rest = &rest[end..];
    }
    out + rest
}

/// A code span closes with as many backticks as it opened with, within its paragraph.
fn blank_spans(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('`') {
        let ticks = rest[i..].bytes().take_while(|b| *b == b'`').count();
        let body = &rest[i + ticks..];
        let limit = body.find("\n\n").unwrap_or(body.len());
        let mut at = 0;
        let mut close = None;
        while let Some(j) = body[at..limit].find('`').map(|j| at + j) {
            let n = body[j..].bytes().take_while(|b| *b == b'`').count();
            if n == ticks {
                close = Some(j);
                break;
            }
            at = (j + n).min(limit);
        }
        out.push_str(&rest[..i]);
        let end = match close {
            Some(j) => i + ticks + j + ticks,
            None => i + ticks,
        };
        push_blank(&mut out, &rest[i..end]);
        rest = &rest[end..];
    }
    out + rest
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: Option<&u8>| b.and_then(|b| (*b as char).to_digit(16));
        match (bytes[i], hex(bytes.get(i + 1)), hex(bytes.get(i + 2))) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (b, ..) => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verdicts(files: &[(&str, &str)], from: &str) -> Vec<(String, Option<String>)> {
        let dir = tempfile::tempdir().expect("tempdir");
        for (path, text) in files {
            let p = dir.path().join(path);
            std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
            std::fs::write(p, text).expect("write");
        }
        let ws = Workspace::scan(dir.path(), "HEAD");
        let text = ws.read_text(from).expect("readable");
        let mut docs = Docs::new(&ws);
        links(&text)
            .into_iter()
            .filter_map(|(_, t)| docs.resolve(from, &t).map(|v| (t, v.err())))
            .collect()
    }

    #[test]
    fn finds_every_kind_of_link_and_skips_code_and_the_web() {
        let found: Vec<String> = links(
            "[a](a.md) ![b](<b c.png> \"t\") [![x](x.svg)](y.md)\n\
             [ref]: r.md\n[^1]: not/a/link\n<img alt=\"i\" src=\"i.png\">\n\
             `[no](no.md)` ``[no](`no.md)``\n```md\n[no](no.md)\n```\n\
             <!-- [no](no.md) -->\n[p](w_(x).md)\n",
        )
        .into_iter()
        .map(|(_, t)| t)
        .collect();
        assert_eq!(
            found,
            ["a.md", "b c.png", "x.svg", "y.md", "r.md", "i.png", "w_(x).md"]
        );
        let web = "[a](https://x.y/z) [b](mailto:a@b.c) [c](//x.y) [d](../../issues)";
        assert_eq!(verdicts(&[("README.md", web)], "README.md"), []);
    }

    #[test]
    fn dead_files_headings_lines_and_wrong_case_are_reported() {
        let doc = "[1](../src/a.rs#L2) [2](../src/a.rs#L1-L9) [3](Guide.md) [4](/src) \
                   [5](gone.md) [6](guide.md#set-up) [7](guide.md#setup) [8](#here) [9](#elsewhere)\n\n\
                   ## Here\n";
        let got = verdicts(
            &[
                ("src/a.rs", "one\ntwo\n"),
                ("docs/guide.md", "# Set up\n"),
                ("docs/index.md", doc),
            ],
            "docs/index.md",
        );
        let errs: Vec<(usize, &str)> = got
            .iter()
            .enumerate()
            .filter_map(|(i, (_, e))| e.as_deref().map(|e| (i + 1, e)))
            .collect();
        assert_eq!(
            errs,
            [
                (2, "`src/a.rs` has only 2 lines"),
                (
                    3,
                    "the name is `docs/guide.md`; upper and lower case differ"
                ),
                (5, "`docs/gone.md` does not exist"),
                (
                    7,
                    "`docs/guide.md` has no heading `#setup`; did you mean `#set-up`?"
                ),
                (9, "`docs/index.md` has no heading `#elsewhere`"),
            ]
        );
    }

    #[test]
    fn anchors_follow_github() {
        let text = "# Meta: *what* & why?\n## `Option<T>` in 5 min\n## Same\n## Same\n\
                    ## 日本語の見出し ##\n### See [the docs](x.md)\nTitle\n=====\n\
                    <a id=\"custom\"></a>\n```\n# not a heading\n```\n";
        let got = anchors(text);
        let want = [
            "custom",
            "meta-what--why",
            "optiont-in-5-min",
            "same",
            "same-1",
            "see-the-docs",
            "title",
            "日本語の見出し",
        ];
        assert_eq!(got.iter().map(String::as_str).collect::<Vec<_>>(), want);
    }
}
