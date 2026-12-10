//! Tokenizer for `.meta` formal specification & Quality Gate files.
//!
//! Whitespace is insignificant except that `//` comments run to end-of-line and
//! table rows (`| ... |`) record line numbers so each row stays line-delimited.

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
    Colon,
    Dot,
    DotDot,
    DotDotEq,
    Eq,
    EqEq,
    Bang,
    BangEq,
    Lt,
    Le,
    Gt,
    Ge,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Arrow,
    FatArrow,
    IffArrow,
    AndAnd,
    Pipe,
    PipePipe,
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
            TokenKind::Colon => "`:`".into(),
            TokenKind::Dot => "`.`".into(),
            TokenKind::DotDot => "`..`".into(),
            TokenKind::DotDotEq => "`..=`".into(),
            TokenKind::Eq => "`=`".into(),
            TokenKind::EqEq => "`==`".into(),
            TokenKind::Bang => "`!`".into(),
            TokenKind::BangEq => "`!=`".into(),
            TokenKind::Lt => "`<`".into(),
            TokenKind::Le => "`<=`".into(),
            TokenKind::Gt => "`>`".into(),
            TokenKind::Ge => "`>=`".into(),
            TokenKind::Plus => "`+`".into(),
            TokenKind::Minus => "`-`".into(),
            TokenKind::Star => "`*`".into(),
            TokenKind::Slash => "`/`".into(),
            TokenKind::Percent => "`%`".into(),
            TokenKind::Arrow => "`->`".into(),
            TokenKind::FatArrow => "`=>`".into(),
            TokenKind::IffArrow => "`<=>`".into(),
            TokenKind::AndAnd => "`&&`".into(),
            TokenKind::Pipe => "`|`".into(),
            TokenKind::PipePipe => "`||`".into(),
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

/// A `//` comment, kept so `meta fmt` can preserve it.
#[derive(Clone, Debug, PartialEq, Eq)]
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
    c.is_ascii_alphanumeric() || c == '_'
}

impl<'a> Lexer<'a> {
    fn peek(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }

    fn peek_at(&self, n: usize) -> Option<char> {
        self.src[self.pos..].chars().nth(n)
    }

    fn starts_with(&self, s: &str) -> bool {
        self.src[self.pos..].starts_with(s)
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        if c == '\n' {
            self.line += 1;
        }
        Some(c)
    }

    fn bump_n(&mut self, n: usize) {
        for _ in 0..n {
            self.bump();
        }
    }

    fn push(&mut self, kind: TokenKind, start: usize, line: usize) {
        self.tokens.push(Token {
            kind,
            span: Span::new(start, self.pos),
            line,
        });
    }

    /// True when a `/` at the current position begins a `/pattern/flags` regex
    /// literal rather than infix arithmetic division.
    ///
    /// Because arithmetic has no unary `/` prefix operator, `/` can only be
    /// division immediately after a value-ending token (numbers, strings,
    /// closing delimiters, or non-pattern identifiers).
    fn can_start_regex(&self) -> bool {
        let Some(prev) = self.tokens.last() else {
            return true;
        };
        match &prev.kind {
            TokenKind::Int(_)
            | TokenKind::Duration(_)
            | TokenKind::Str(_)
            | TokenKind::Regex { .. }
            | TokenKind::RParen
            | TokenKind::RBracket
            | TokenKind::RBrace => false,
            TokenKind::Ident(s) => matches!(
                s.as_str(),
                "contain"
                    | "contains"
                    | "matches"
                    | "file"
                    | "files"
                    | "protect"
                    | "trace"
                    | "in"
                    | "except"
            ),
            _ => true,
        }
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
                '/' if self.can_start_regex() => self.regex(start, line),
                '/' => {
                    self.bump();
                    self.push(TokenKind::Slash, start, line);
                }
                '"' => {
                    if self.starts_with("\"\"\"") {
                        self.triple_string(start, line);
                    } else {
                        self.string(start, line);
                    }
                }
                '.' if self.starts_with("..=") => {
                    self.bump_n(3);
                    self.push(TokenKind::DotDotEq, start, line);
                }
                '.' if self.starts_with("..") => {
                    self.bump_n(2);
                    self.push(TokenKind::DotDot, start, line);
                }
                '.' => {
                    self.bump();
                    self.push(TokenKind::Dot, start, line);
                }
                '<' if self.starts_with("<=>") => {
                    self.bump_n(3);
                    self.push(TokenKind::IffArrow, start, line);
                }
                '<' if self.starts_with("<=") => {
                    self.bump_n(2);
                    self.push(TokenKind::Le, start, line);
                }
                '<' => {
                    self.bump();
                    self.push(TokenKind::Lt, start, line);
                }
                '>' if self.starts_with(">=") => {
                    self.bump_n(2);
                    self.push(TokenKind::Ge, start, line);
                }
                '>' => {
                    self.bump();
                    self.push(TokenKind::Gt, start, line);
                }
                '=' if self.starts_with("==") => {
                    self.bump_n(2);
                    self.push(TokenKind::EqEq, start, line);
                }
                '=' if self.starts_with("=>") => {
                    self.bump_n(2);
                    self.push(TokenKind::FatArrow, start, line);
                }
                '=' => {
                    self.bump();
                    self.push(TokenKind::Eq, start, line);
                }
                '!' if self.starts_with("!=") => {
                    self.bump_n(2);
                    self.push(TokenKind::BangEq, start, line);
                }
                '!' => {
                    self.bump();
                    self.push(TokenKind::Bang, start, line);
                }
                '-' if self.starts_with("->") => {
                    self.bump_n(2);
                    self.push(TokenKind::Arrow, start, line);
                }
                '-' => {
                    self.bump();
                    self.push(TokenKind::Minus, start, line);
                }
                '&' if self.starts_with("&&") => {
                    self.bump_n(2);
                    self.push(TokenKind::AndAnd, start, line);
                }
                '|' if self.starts_with("||") => {
                    self.bump_n(2);
                    self.push(TokenKind::PipePipe, start, line);
                }
                '|' => {
                    self.bump();
                    self.push(TokenKind::Pipe, start, line);
                }
                '+' => {
                    self.bump();
                    self.push(TokenKind::Plus, start, line);
                }
                '*' => {
                    self.bump();
                    self.push(TokenKind::Star, start, line);
                }
                '%' => {
                    self.bump();
                    self.push(TokenKind::Percent, start, line);
                }
                ':' => {
                    self.bump();
                    self.push(TokenKind::Colon, start, line);
                }
                '{' | '}' | '[' | ']' | '(' | ')' | ',' => {
                    self.bump();
                    let kind = match c {
                        '{' => TokenKind::LBrace,
                        '}' => TokenKind::RBrace,
                        '[' => TokenKind::LBracket,
                        ']' => TokenKind::RBracket,
                        '(' => TokenKind::LParen,
                        ')' => TokenKind::RParen,
                        _ => TokenKind::Comma,
                    };
                    self.push(kind, start, line);
                }
                c if c.is_ascii_digit() => self.number(start, line),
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
        self.push(
            TokenKind::Duration((value as u64).saturating_mul(factor)),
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
        self.bump_n(3);
        let body_start = self.pos;
        let body_end;
        loop {
            if self.starts_with("\"\"\"") {
                body_end = self.pos;
                self.bump_n(3);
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
    let mut lines: Vec<&str> = body.split('\n').map(|l| l.trim_end_matches('\r')).collect();
    if lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    let indent = lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.len() - l.trim_start_matches([' ', '\t']).len())
        .min()
        .unwrap_or(0);
    lines
        .into_iter()
        .map(|l| if l.len() >= indent { &l[indent..] } else { "" })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<TokenKind> {
        let lx = lex(src);
        assert!(lx.diagnostics.is_empty(), "{:?}", lx.diagnostics);
        lx.tokens.into_iter().map(|t| t.kind).collect()
    }

    #[test]
    fn distinguishes_division_from_regex() {
        assert_eq!(
            kinds("cents / 20"),
            vec![
                TokenKind::Ident("cents".into()),
                TokenKind::Slash,
                TokenKind::Int(20),
                TokenKind::Eof,
            ]
        );
        assert_eq!(
            kinds("(a + b) / 2"),
            vec![
                TokenKind::LParen,
                TokenKind::Ident("a".into()),
                TokenKind::Plus,
                TokenKind::Ident("b".into()),
                TokenKind::RParen,
                TokenKind::Slash,
                TokenKind::Int(2),
                TokenKind::Eof,
            ]
        );
        assert_eq!(
            kinds("must not contain /parseFloat|toFixed/i"),
            vec![
                TokenKind::Ident("must".into()),
                TokenKind::Ident("not".into()),
                TokenKind::Ident("contain".into()),
                TokenKind::Regex {
                    pattern: "parseFloat|toFixed".into(),
                    flags: "i".into(),
                },
                TokenKind::Eof,
            ]
        );
        assert_eq!(
            kinds("| /usage:/ | x / 2 |"),
            vec![
                TokenKind::Pipe,
                TokenKind::Regex {
                    pattern: "usage:".into(),
                    flags: "".into(),
                },
                TokenKind::Pipe,
                TokenKind::Ident("x".into()),
                TokenKind::Slash,
                TokenKind::Int(2),
                TokenKind::Pipe,
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn lexes_formal_operators_and_ranges() {
        assert_eq!(
            kinds("0..=5000 -> => <=> == != <= >= && ||"),
            vec![
                TokenKind::Int(0),
                TokenKind::DotDotEq,
                TokenKind::Int(5000),
                TokenKind::Arrow,
                TokenKind::FatArrow,
                TokenKind::IffArrow,
                TokenKind::EqEq,
                TokenKind::BangEq,
                TokenKind::Le,
                TokenKind::Ge,
                TokenKind::AndAnd,
                TokenKind::PipePipe,
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn lexes_subtraction_without_spaces() {
        assert_eq!(
            kinds("n-1"),
            vec![
                TokenKind::Ident("n".into()),
                TokenKind::Minus,
                TokenKind::Int(1),
                TokenKind::Eof,
            ]
        );
    }
}
