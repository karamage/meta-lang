//! GitHub Actions workflow commands, so failures show up inline on the PR.

use crate::engine::{Report, Status};

pub fn escape_data(s: &str) -> String {
    s.replace('%', "%25")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

pub fn escape_property(s: &str) -> String {
    escape_data(s).replace(':', "%3A").replace(',', "%2C")
}

pub fn render(report: &Report) -> String {
    let mut out = String::new();
    for req in &report.requirements {
        for check in &req.checks {
            let level = match check.status {
                Status::Fail => "error",
                Status::Warn => "warning",
                _ => continue,
            };
            let title = format!("{}: {}", req.display_name(), check.label);
            let mut annotated = false;
            for f in &check.findings {
                let Some(file) = &f.file else { continue };
                let mut props = format!("file={}", escape_property(file));
                if let Some(l) = f.line {
                    props.push_str(&format!(",line={l}"));
                }
                if let Some(c) = f.column {
                    props.push_str(&format!(",col={c}"));
                }
                props.push_str(&format!(",title={}", escape_property(&title)));
                out.push_str(&format!(
                    "::{level} {props}::{}\n",
                    escape_data(&format!("{}\n{}", f.message, check.hint))
                ));
                annotated = true;
            }
            if !annotated {
                out.push_str(&format!(
                    "::{level} file={},line={},title={}::{}\n",
                    escape_property(&report.spec),
                    check.line,
                    escape_property(&title),
                    escape_data(&format!("{}\n{}", check.summary, check.hint))
                ));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes() {
        assert_eq!(escape_data("a%b\nc"), "a%25b%0Ac");
        assert_eq!(escape_property("a:b,c"), "a%3Ab%2Cc");
    }
}
