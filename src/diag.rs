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
    pub span: Span,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secondary: Option<(Span, String)>,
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
            secondary: None,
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

    pub fn secondary(mut self, span: Span, label: impl Into<String>) -> Self {
        self.secondary = Some((span, label.into()));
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

    pub fn line_count(&self) -> usize {
        self.line_starts.len()
    }

    /// Zero-based line index containing `offset`.
    pub fn line_index(&self, offset: usize) -> usize {
        let offset = offset.min(self.text.len());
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

    /// Byte offset from zero-based `(line, char_col)` (used by LSP).
    pub fn offset_of(&self, line: usize, char_col: usize) -> usize {
        let Some(&start) = self.line_starts.get(line) else {
            return self.text.len();
        };
        let text = self.line_text(line);
        let byte_in_line = text
            .char_indices()
            .nth(char_col)
            .map(|(idx, _)| idx)
            .unwrap_or(text.len());
        start + byte_in_line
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

struct SpanMarker<'a> {
    span: Span,
    label: Option<&'a str>,
    ch: char,
    tone: Tone,
}

fn render_span_line(
    out: &mut String,
    src: &Source,
    marker: SpanMarker<'_>,
    gutter: usize,
    color: bool,
) {
    let SpanMarker {
        span,
        label,
        ch,
        tone,
    } = marker;
    let (line, col) = src.line_col(span.start);
    let pad = " ".repeat(gutter);
    let bar = paint("|", Tone::Accent, color);
    let text = src.line_text(line - 1);
    out.push_str(&format!(
        "{} {bar} {text}\n",
        paint(&format!("{line:>gutter$}"), Tone::Accent, color)
    ));
    let width = {
        let first_line_end = src.line_starts[line - 1] + text.len();
        let start = span.start.min(src.text.len());
        let end = span.end.min(first_line_end).max(start);
        src.text[start..end].chars().count().max(1)
    };
    let mut underline = format!("{}{}", " ".repeat(col - 1), ch.to_string().repeat(width));
    if let Some(l) = label {
        if !l.is_empty() {
            underline.push(' ');
            underline.push_str(l);
        }
    }
    out.push_str(&format!("{pad} {bar} {}\n", paint(&underline, tone, color)));
}

/// Render a diagnostic in the familiar rustc layout.
pub fn render(diag: &Diagnostic, src: &Source, color: bool) -> String {
    let (tone, word) = match diag.severity {
        Severity::Error => (Tone::Error, "error"),
        Severity::Warning => (Tone::Warn, "warning"),
    };
    let (line, col) = src.line_col(diag.span.start);
    let max_line = diag
        .secondary
        .as_ref()
        .map(|(s, _)| src.line_col(s.start).0.max(line))
        .unwrap_or(line);
    let gutter = max_line.to_string().len();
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

    if let Some((sec_span, sec_label)) = &diag.secondary {
        let sec_line = src.line_col(sec_span.start).0;
        if sec_line < line {
            render_span_line(
                &mut out,
                src,
                SpanMarker {
                    span: *sec_span,
                    label: Some(sec_label.as_str()),
                    ch: '-',
                    tone: Tone::Accent,
                },
                gutter,
                color,
            );
            if sec_line + 1 < line {
                out.push_str(&format!("{} {bar}\n", paint("...", Tone::Accent, color)));
            }
        }
    }

    render_span_line(
        &mut out,
        src,
        SpanMarker {
            span: diag.span,
            label: diag.label.as_deref(),
            ch: '^',
            tone,
        },
        gutter,
        color,
    );

    if let Some((sec_span, sec_label)) = &diag.secondary {
        let sec_line = src.line_col(sec_span.start).0;
        if sec_line > line {
            if line + 1 < sec_line {
                out.push_str(&format!("{} {bar}\n", paint("...", Tone::Accent, color)));
            }
            render_span_line(
                &mut out,
                src,
                SpanMarker {
                    span: *sec_span,
                    label: Some(sec_label.as_str()),
                    ch: '-',
                    tone: Tone::Accent,
                },
                gutter,
                color,
            );
        }
    }

    if !diag.notes.is_empty() || diag.help.is_some() {
        out.push_str(&format!("{pad} {bar}\n"));
    }

    let eq = paint("=", Tone::Accent, color);
    for note in &diag.notes {
        let mut lines = note.lines();
        if let Some(first) = lines.next() {
            out.push_str(&format!("{pad} {eq} note: {first}\n"));
            for rest in lines {
                out.push_str(&format!("{pad}         {rest}\n"));
            }
        }
    }
    if let Some(help) = &diag.help {
        let mut lines = help.lines();
        if let Some(first) = lines.next() {
            out.push_str(&format!(
                "{pad} {eq} {}: {first}\n",
                paint("help", Tone::Strong, color)
            ));
            for rest in lines {
                out.push_str(&format!("{pad}         {rest}\n"));
            }
        }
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
        assert_eq!(src.offset_of(1, 6), off);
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
    fn renders_caret_and_secondary_span() {
        let src = Source::new("gate.meta", "spec x {\n  let a = 1\n  let a = 2\n}\n");
        let first = src.text.find("let a = 1").unwrap();
        let second = src.text.find("let a = 2").unwrap();
        let d = Diagnostic::error("E0201", "duplicate binding", Span::new(second, second + 9))
            .label("redefined here")
            .secondary(Span::new(first, first + 9), "first defined here")
            .note("trace:\n  step 1\n  step 2")
            .help("rename one binding");
        let out = render(&d, &src, false);
        assert!(out.contains("error[E0201]: duplicate binding"), "{out}");
        assert!(out.contains("--------- first defined here"), "{out}");
        assert!(out.contains("^^^^^^^^^ redefined here"), "{out}");
        assert!(out.contains("         step 1"), "{out}");
    }
}
