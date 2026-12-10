//! Minimal terminal styling. Every caller passes `color` explicitly so output
//! stays byte-for-byte deterministic when color is off.

use anstyle::{AnsiColor, Color, Style};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Error,
    Warn,
    Ok,
    Accent,
    Strong,
    Dim,
}

fn style(tone: Tone) -> Style {
    let fg = |c: AnsiColor| Style::new().fg_color(Some(Color::Ansi(c)));
    match tone {
        Tone::Error => fg(AnsiColor::Red).bold(),
        Tone::Warn => fg(AnsiColor::Yellow).bold(),
        Tone::Ok => fg(AnsiColor::Green).bold(),
        Tone::Accent => fg(AnsiColor::Blue).bold(),
        Tone::Strong => Style::new().bold(),
        Tone::Dim => Style::new().dimmed(),
    }
}

pub fn paint(text: &str, tone: Tone, color: bool) -> String {
    if !color || text.is_empty() {
        return text.to_string();
    }
    let s = style(tone);
    format!("{}{text}{}", s.render(), s.render_reset())
}

/// English plural suffix: `""` for one, `"s"` otherwise.
pub fn plural(n: usize) -> &'static str {
    if n == 1 {
        ""
    } else {
        "s"
    }
}
