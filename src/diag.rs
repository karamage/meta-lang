//! Source spans, diagnostics and a rustc-style diagnostic renderer.

use serde::Serialize;

use crate::style::{paint, Tone};

/// A byte range into a source file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Self {
        Span { start, end }
    }

    /// The smallest span covering both `self` and `other`.
    pub fn to(self, other: Span) -> Span {
        Span::new(self.start.min(other.start), self.end.max(other.end))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

/// A compiler diagnostic attached to a span of the spec source.
#[derive(Clone, Debug, Serialize)]
pub struct Diagnostic {
    pub severity: Severity,
    pub code: &'static str,
    pub message: String,
    #[serde(skip)]
    pub span: Span,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl Diagnostic {
    pub fn error(code: &'static str, message: impl Into<String>, span: Span) -> Self {
        Diagnostic {
            severity: Severity::Error,
            code,
            message: message.into(),
            span,
            label: None,
            help: None,
            notes: Vec::new(),
        }
    }

    pub fn warning(code: &'static str, message: impl Into<String>, span: Span) -> Self {
        Diagnostic {
            severity: Severity::Warning,
            ..Diagnostic::error(code, message, span)
        }
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    pub fn note(mut self, note: impl Into<String>) -> Self {
        self.notes.push(note.into());
        self
    }

    pub fn is_error(&self) -> bool {
        self.severity == Severity::Error
    }
}

/// A named source text with a line index.
#[derive(Clone, Debug)]
pub struct Source {
    pub name: String,
    pub text: String,
    line_starts: Vec<usize>,
}

impl Source {
    pub fn new(name: impl Into<String>, text: impl Into<String>) -> Self {
        let text = text.into();
        let mut line_starts = vec![0];
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                line_starts.push(i + 1);
            }
        }
        Source {
            name: name.into(),
            text,
            line_starts,
        }
    }

    /// Zero-based line index containing `offset`.
    pub fn line_index(&self, offset: usize) -> usize {
        match self.line_starts.binary_search(&offset) {
            Ok(i) => i,
            Err(i) => i - 1,
        }
    }

    /// One-based `(line, column)` of `offset`; the column counts characters.
    pub fn line_col(&self, offset: usize) -> (usize, usize) {
        let offset = offset.min(self.text.len());
        let line = self.line_index(offset);
        let start = self.line_starts[line];
        let col = self.text[start..offset].chars().count() + 1;
        (line + 1, col)
    }

    /// Text of the zero-based line, without its newline.
    pub fn line_text(&self, line: usize) -> &str {
        let start = self.line_starts[line];
        let end = self
            .line_starts
            .get(line + 1)
            .map(|e| e - 1)
            .unwrap_or(self.text.len());
        self.text[start..end].trim_end_matches('\r')
    }

    pub fn slice(&self, span: Span) -> &str {
        &self.text[span.start.min(self.text.len())..span.end.min(self.text.len())]
    }

    pub fn location(&self, span: Span) -> String {
        let (l, c) = self.line_col(span.start);
        format!("{}:{}:{}", self.name, l, c)
    }
}

/// Render a diagnostic in the familiar rustc layout.
pub fn render(diag: &Diagnostic, src: &Source, color: bool) -> String {
    let (tone, word) = match diag.severity {
        Severity::Error => (Tone::Error, "error"),
        Severity::Warning => (Tone::Warn, "warning"),
    };
    let (line, col) = src.line_col(diag.span.start);
    let gutter = line.to_string().len();
    let pad = " ".repeat(gutter);
    let bar = paint("|", Tone::Accent, color);

    let mut out = String::new();
    out.push_str(&paint(&format!("{word}[{}]", diag.code), tone, color));
    out.push_str(&paint(&format!(": {}", diag.message), Tone::Strong, color));
    out.push('\n');
    out.push_str(&format!(
        "{pad}{} {}:{line}:{col}\n",
        paint("-->", Tone::Accent, color),
        src.name
    ));
    out.push_str(&format!("{pad} {bar}\n"));

    let text = src.line_text(line - 1);
    out.push_str(&format!(
        "{} {bar} {text}\n",
        paint(&format!("{line:>gutter$}"), Tone::Accent, color)
    ));

    // Underline: clamp multi-line spans to the end of the first line.
    let width = {
        let first_line_end = src.line_starts[line - 1] + text.len();
        let end = diag.span.end.min(first_line_end).max(diag.span.start);
        src.text[diag.span.start..end].chars().count().max(1)
    };
    let mut underline = format!("{}{}", " ".repeat(col - 1), "^".repeat(width));
    if let Some(label) = &diag.label {
        underline.push(' ');
        underline.push_str(label);
    }
    out.push_str(&format!("{pad} {bar} {}\n", paint(&underline, tone, color)));
    if !diag.notes.is_empty() || diag.help.is_some() {
        out.push_str(&format!("{pad} {bar}\n"));
    }

    for note in &diag.notes {
        out.push_str(&format!(
            "{pad} {} note: {note}\n",
            paint("=", Tone::Accent, color)
        ));
    }
    if let Some(help) = &diag.help {
        out.push_str(&format!(
            "{pad} {} {}: {help}\n",
            paint("=", Tone::Accent, color),
            paint("help", Tone::Strong, color)
        ));
    }
    out
}

/// Optimal-string-alignment distance (Levenshtein plus adjacent
/// transpositions), used for "did you mean" suggestions.
pub fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

/// The closest candidate within a small edit distance, if any.
pub fn suggest<'a>(word: &str, candidates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let limit = (word.chars().count() / 3).max(1) + 1;
    candidates
        .into_iter()
        .map(|c| (edit_distance(&word.to_lowercase(), &c.to_lowercase()), c))
        .filter(|(d, _)| *d <= limit)
        .min_by_key(|(d, _)| *d)
        .map(|(_, c)| c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_col_counts_characters() {
        let src = Source::new("t", "ab\nこんにちは x\n");
        let off = src.text.find('x').unwrap();
        assert_eq!(src.line_col(off), (2, 7));
        assert_eq!(src.line_text(1), "こんにちは x");
    }

    #[test]
    fn suggestions() {
        assert_eq!(
            suggest("critcal", ["prototype", "standard", "critical"]),
            Some("critical")
        );
        assert_eq!(
            suggest("zzzzzz", ["prototype", "standard", "critical"]),
            None
        );
    }

    #[test]
    fn renders_caret_under_span() {
        let src = Source::new("gate.meta", "spec x {\n  tier critcal\n}\n");
        let start = src.text.find("critcal").unwrap();
        let d = Diagnostic::error("E0301", "unknown tier", Span::new(start, start + 7))
            .label("here")
            .help("did you mean `critical`?");
        let out = render(&d, &src, false);
        assert!(out.contains("error[E0301]: unknown tier"), "{out}");
        assert!(out.contains("--> gate.meta:2:8"), "{out}");
        assert!(out.contains("       ^^^^^^^ here"), "{out}");
        assert!(out.contains("= help: did you mean `critical`?"), "{out}");
    }
}
