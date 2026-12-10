//! Tokenizer for `.meta` files.
//!
//! The language is whitespace-insensitive except for two things: comments run to
//! the end of the line, and table rows (`| a | b |`) are delimited by lines. To
//! support the latter, every token remembers the line it starts on.

use crate::diag::{Diagnostic, Span};

#[derive(Clone, Debug, PartialEq)]
pub enum TokenKind {
    Ident(String),
    Str(String),
    Regex {
        pattern: String,
        flags: String,
    },
    Int(i64),
    /// A duration literal such as `30s`, normalized to milliseconds.
    Duration(u64),
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    LParen,
    RParen,
    Comma,
    Eq,
    Pipe,
    Eof,
}

impl TokenKind {
    pub fn describe(&self) -> String {
        match self {
            TokenKind::Ident(s) => format!("`{s}`"),
            TokenKind::Str(_) => "a string".into(),
            TokenKind::Regex { .. } => "a regex".into(),
            TokenKind::Int(_) => "a number".into(),
            TokenKind::Duration(_) => "a duration".into(),
            TokenKind::LBrace => "`{`".into(),
            TokenKind::RBrace => "`}`".into(),
            TokenKind::LBracket => "`[`".into(),
            TokenKind::RBracket => "`]`".into(),
            TokenKind::LParen => "`(`".into(),
            TokenKind::RParen => "`)`".into(),
            TokenKind::Comma => "`,`".into(),
            TokenKind::Eq => "`=`".into(),
            TokenKind::Pipe => "`|`".into(),
            TokenKind::Eof => "end of file".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
    /// Zero-based line on which the token starts.
    pub line: usize,
}

/// A `//` comment, kept so the formatter can preserve it.
#[derive(Clone, Debug, PartialEq)]
pub struct Comment {
    pub span: Span,
    pub line: usize,
    pub text: String,
}

pub struct Lexed {
    pub tokens: Vec<Token>,
    pub comments: Vec<Comment>,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn lex(src: &str) -> Lexed {
    let mut lx = Lexer {
        src,
        pos: 0,
        line: 0,
        tokens: Vec::new(),
        comments: Vec::new(),
        diags: Vec::new(),
    };
    lx.run();
    Lexed {
        tokens: lx.tokens,
        comments: lx.comments,
        diagnostics: lx.diags,
    }
}

struct Lexer<'a> {
    src: &'a str,
    pos: usize,
    line: usize,
    tokens: Vec<Token>,
    comments: Vec<Comment>,
    diags: Vec<Diagnostic>,
}

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn is_ident_continue(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

impl<'a> Lexer<'a> {
    fn peek(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }

    fn peek_at(&self, n: usize) -> Option<char> {
        self.src[self.pos..].chars().nth(n)
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        if c == '\n' {
            self.line += 1;
        }
        Some(c)
    }

    fn push(&mut self, kind: TokenKind, start: usize, line: usize) {
        self.tokens.push(Token {
            kind,
            span: Span::new(start, self.pos),
            line,
        });
    }

    fn run(&mut self) {
        while let Some(c) = self.peek() {
            let start = self.pos;
            let line = self.line;
            match c {
                c if c.is_whitespace() => {
                    self.bump();
                }
                '/' if self.peek_at(1) == Some('/') => {
                    while let Some(c) = self.peek() {
                        if c == '\n' {
                            break;
                        }
                        self.bump();
                    }
                    let text = self.src[start..self.pos].trim_end().to_string();
                    self.comments.push(Comment {
                        span: Span::new(start, self.pos),
                        line,
                        text,
                    });
                }
                '/' => self.regex(start, line),
                '"' => {
                    if self.src[self.pos..].starts_with("\"\"\"") {
                        self.triple_string(start, line)
                    } else {
                        self.string(start, line)
                    }
                }
                '{' | '}' | '[' | ']' | '(' | ')' | ',' | '=' | '|' => {
                    self.bump();
                    let kind = match c {
                        '{' => TokenKind::LBrace,
                        '}' => TokenKind::RBrace,
                        '[' => TokenKind::LBracket,
                        ']' => TokenKind::RBracket,
                        '(' => TokenKind::LParen,
                        ')' => TokenKind::RParen,
                        ',' => TokenKind::Comma,
                        '=' => TokenKind::Eq,
                        _ => TokenKind::Pipe,
                    };
                    self.push(kind, start, line);
                }
                c if c.is_ascii_digit()
                    || (c == '-' && self.peek_at(1).is_some_and(|d| d.is_ascii_digit())) =>
                {
                    self.number(start, line)
                }
                c if is_ident_start(c) => {
                    while self.peek().is_some_and(is_ident_continue) {
                        self.bump();
                    }
                    let text = self.src[start..self.pos].to_string();
                    self.push(TokenKind::Ident(text), start, line);
                }
                other => {
                    self.bump();
                    self.diags.push(
                        Diagnostic::error(
                            "E0001",
                            format!("unexpected character `{other}`"),
                            Span::new(start, self.pos),
                        )
                        .label("not valid here"),
                    );
                }
            }
        }
        let end = self.src.len();
        self.tokens.push(Token {
            kind: TokenKind::Eof,
            span: Span::new(end, end),
            line: self.line,
        });
    }

    fn number(&mut self, start: usize, line: usize) {
        if self.peek() == Some('-') {
            self.bump();
        }
        while self.peek().is_some_and(|c| c.is_ascii_digit() || c == '_') {
            self.bump();
        }
        let digits: String = self.src[start..self.pos]
            .chars()
            .filter(|c| *c != '_')
            .collect();
        let suffix_start = self.pos;
        while self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
            self.bump();
        }
        let suffix = &self.src[suffix_start..self.pos];
        let Ok(value) = digits.parse::<i64>() else {
            self.diags.push(Diagnostic::error(
                "E0002",
                "number literal is out of range",
                Span::new(start, self.pos),
            ));
            self.push(TokenKind::Int(0), start, line);
            return;
        };
        if suffix.is_empty() {
            self.push(TokenKind::Int(value), start, line);
            return;
        }
        let factor = match suffix {
            "ms" => 1,
            "s" => 1_000,
            "m" => 60_000,
            "h" => 3_600_000,
            _ => {
                self.diags.push(
                    Diagnostic::error(
                        "E0002",
                        format!("unknown duration unit `{suffix}`"),
                        Span::new(suffix_start, self.pos),
                    )
                    .help("durations use `ms`, `s`, `m` or `h`, e.g. `30s`"),
                );
                0
            }
        };
        if value < 0 {
            self.diags.push(Diagnostic::error(
                "E0002",
                "durations cannot be negative",
                Span::new(start, self.pos),
            ));
        }
        self.push(
            TokenKind::Duration((value.max(0) as u64).saturating_mul(factor)),
            start,
            line,
        );
    }

    fn string(&mut self, start: usize, line: usize) {
        self.bump(); // opening quote
        let mut value = String::new();
        loop {
            match self.peek() {
                None | Some('\n') => {
                    self.diags.push(
                        Diagnostic::error(
                            "E0003",
                            "unterminated string literal",
                            Span::new(start, self.pos),
                        )
                        .help("close the string with `\"`, or use `\"\"\"` for multi-line text"),
                    );
                    break;
                }
                Some('"') => {
                    self.bump();
                    break;
                }
                Some('\\') => {
                    let esc_start = self.pos;
                    self.bump();
                    match self.bump() {
                        Some('n') => value.push('\n'),
                        Some('t') => value.push('\t'),
                        Some('r') => value.push('\r'),
                        Some('0') => value.push('\0'),
                        Some('\\') => value.push('\\'),
                        Some('"') => value.push('"'),
                        Some(other) => {
                            self.diags.push(
                                Diagnostic::error(
                                    "E0004",
                                    format!("unknown escape sequence `\\{other}`"),
                                    Span::new(esc_start, self.pos),
                                )
                                .help("supported escapes: \\n \\t \\r \\0 \\\\ \\\""),
                            );
                            value.push(other);
                        }
                        None => {}
                    }
                }
                Some(c) => {
                    self.bump();
                    value.push(c);
                }
            }
        }
        self.push(TokenKind::Str(value), start, line);
    }

    fn triple_string(&mut self, start: usize, line: usize) {
        for _ in 0..3 {
            self.bump();
        }
        let body_start = self.pos;
        let body_end;
        loop {
            if self.src[self.pos..].starts_with("\"\"\"") {
                body_end = self.pos;
                for _ in 0..3 {
                    self.bump();
                }
                break;
            }
            if self.bump().is_none() {
                self.diags.push(Diagnostic::error(
                    "E0003",
                    "unterminated multi-line string (missing closing `\"\"\"`)",
                    Span::new(start, start + 3),
                ));
                body_end = self.pos;
                break;
            }
        }
        let value = dedent(&self.src[body_start..body_end]);
        self.push(TokenKind::Str(value), start, line);
    }

    fn regex(&mut self, start: usize, line: usize) {
        self.bump(); // opening slash
        let mut pattern = String::new();
        let mut in_class = false;
        let mut closed = false;
        while let Some(c) = self.peek() {
            match c {
                '\n' => break,
                '\\' => {
                    self.bump();
                    match self.bump() {
                        Some('/') => pattern.push('/'),
                        Some(n) => {
                            pattern.push('\\');
                            pattern.push(n);
                        }
                        None => break,
                    }
                }
                '[' => {
                    in_class = true;
                    pattern.push(c);
                    self.bump();
                }
                ']' => {
                    in_class = false;
                    pattern.push(c);
                    self.bump();
                }
                '/' if !in_class => {
                    self.bump();
                    closed = true;
                    break;
                }
                _ => {
                    pattern.push(c);
                    self.bump();
                }
            }
        }
        if !closed {
            self.diags.push(
                Diagnostic::error(
                    "E0005",
                    "unterminated regex literal",
                    Span::new(start, self.pos),
                )
                .help("regex literals look like `/pattern/flags`; escape a literal slash as `\\/`"),
            );
        }
        let flags_start = self.pos;
        while self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
            self.bump();
        }
        let flags = self.src[flags_start..self.pos].to_string();
        self.push(TokenKind::Regex { pattern, flags }, start, line);
    }
}

/// Strip a leading newline, the trailing whitespace-only line and the common
/// indentation of a `"""` block.
pub fn dedent(body: &str) -> String {
    let body = body
        .strip_prefix("\r\n")
        .or_else(|| body.strip_prefix('\n'))
        .unwrap_or(body);
    let mut lines: Vec<&str> = body.split('\n').collect();
    if lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    let indent = lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.len() - l.trim_start().len())
        .min()
        .unwrap_or(0);
    lines
        .iter()
        .map(|l| {
            let l = l.trim_end_matches('\r');
            if l.len() >= indent {
                &l[indent..]
            } else {
                l.trim_start()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<TokenKind> {
        let l = lex(src);
        assert!(l.diagnostics.is_empty(), "{:?}", l.diagnostics);
        l.tokens.into_iter().map(|t| t.kind).collect()
    }

    #[test]
    fn lexes_core_tokens() {
        let k = kinds(r#"req PAY-001 "t" { run "x" timeout 30s } // c"#);
        assert_eq!(
            k,
            vec![
                TokenKind::Ident("req".into()),
                TokenKind::Ident("PAY-001".into()),
                TokenKind::Str("t".into()),
                TokenKind::LBrace,
                TokenKind::Ident("run".into()),
                TokenKind::Str("x".into()),
                TokenKind::Ident("timeout".into()),
                TokenKind::Duration(30_000),
                TokenKind::RBrace,
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn regex_literals_handle_slashes_and_classes() {
        let k = kinds(r#"/a\/b[/]c/i"#);
        assert_eq!(
            k[0],
            TokenKind::Regex {
                pattern: "a/b[/]c".into(),
                flags: "i".into()
            }
        );
    }

    #[test]
    fn triple_strings_dedent() {
        let k = kinds("\"\"\"\n    hello\n      world\n    \"\"\"");
        assert_eq!(k[0], TokenKind::Str("hello\n  world".into()));
    }

    #[test]
    fn negative_numbers_and_durations() {
        assert_eq!(kinds("-5")[0], TokenKind::Int(-5));
        assert_eq!(kinds("250ms")[0], TokenKind::Duration(250));
        assert_eq!(kinds("2m")[0], TokenKind::Duration(120_000));
    }

    #[test]
    fn reports_unterminated_string() {
        let l = lex("\"abc\nx");
        assert_eq!(l.diagnostics[0].code, "E0003");
    }

    #[test]
    fn comments_are_collected() {
        let l = lex("a // one\n// two\nb");
        assert_eq!(l.comments.len(), 2);
        assert_eq!(l.comments[1].line, 1);
    }
}
