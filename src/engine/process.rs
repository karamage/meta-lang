//! Running shell commands with a hard timeout and bounded output capture.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// Bytes kept per stream. Output beyond this is dropped from the middle.
const CAPTURE_LIMIT: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct Output {
    /// Exit code, or `None` if the process was killed by a signal.
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    pub spawn_error: Option<String>,
    pub duration: Duration,
}

impl Output {
    pub fn describe_exit(&self) -> String {
        if let Some(e) = &self.spawn_error {
            return format!("failed to start: {e}");
        }
        if self.timed_out {
            return format!("timed out after {}", fmt_duration(self.duration));
        }
        match (self.code, self.signal) {
            (Some(c), _) => format!("exit code {c}"),
            (None, Some(s)) => format!("terminated by signal {s}"),
            _ => "terminated".into(),
        }
    }
}

pub fn fmt_duration(d: Duration) -> String {
    let ms = d.as_millis();
    if ms >= 60_000 && ms.is_multiple_of(60_000) {
        format!("{}m", ms / 60_000)
    } else if (1000..60_000).contains(&ms) && ms.is_multiple_of(1000) {
        format!("{}s", ms / 1000)
    } else if ms < 1000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else {
        format!("{}m{:02}s", ms / 60_000, (ms % 60_000) / 1000)
    }
}

pub struct Invocation<'a> {
    pub cmd: &'a str,
    pub cwd: &'a Path,
    pub env: &'a [(String, String)],
    pub stdin: Option<&'a str>,
    pub timeout: Duration,
}

pub fn run(inv: &Invocation) -> Output {
    let start = Instant::now();
    let mut command = shell(inv.cmd);
    command
        .current_dir(inv.cwd)
        .env("META_GATE", "1")
        .stdin(if inv.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in inv.env {
        command.env(k, v);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }

    let mut child = match command.spawn() {
        Ok(c) => c,
        Err(e) => {
            return Output {
                code: None,
                signal: None,
                stdout: String::new(),
                stderr: String::new(),
                timed_out: false,
                spawn_error: Some(e.to_string()),
                duration: start.elapsed(),
            }
        }
    };

    let stdin_thread = inv.stdin.map(|data| {
        let mut pipe = child.stdin.take().expect("stdin was piped");
        let data = data.to_string();
        thread::spawn(move || {
            let _ = pipe.write_all(data.as_bytes());
        })
    });
    let out_thread = capture(child.stdout.take().expect("stdout was piped"));
    let err_thread = capture(child.stderr.take().expect("stderr was piped"));

    let mut timed_out = false;
    let mut sleep = Duration::from_millis(1);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {}
            Err(_) => break None,
        }
        if start.elapsed() >= inv.timeout {
            timed_out = true;
            kill_tree(&mut child);
            break child.wait().ok();
        }
        thread::sleep(sleep);
        sleep = (sleep * 2).min(Duration::from_millis(25));
    };
    // The direct child is gone; make sure no stragglers keep the pipes open.
    kill_tree(&mut child);

    if let Some(t) = stdin_thread {
        let _ = t.join();
    }
    let stdout = out_thread.join().unwrap_or_default();
    let stderr = err_thread.join().unwrap_or_default();

    let (code, signal) = match status {
        Some(s) => (s.code(), signal_of(&s)),
        None => (None, None),
    };
    Output {
        code: if timed_out { None } else { code },
        signal,
        stdout,
        stderr,
        timed_out,
        spawn_error: None,
        duration: start.elapsed(),
    }
}

#[cfg(unix)]
fn signal_of(s: &std::process::ExitStatus) -> Option<i32> {
    use std::os::unix::process::ExitStatusExt;
    s.signal()
}

#[cfg(not(unix))]
fn signal_of(_: &std::process::ExitStatus) -> Option<i32> {
    None
}

/// Commands always run through a POSIX shell so that quoting of generated
/// values behaves the same everywhere. Override with `META_SHELL`.
fn shell(cmd: &str) -> Command {
    let sh = std::env::var("META_SHELL").unwrap_or_else(|_| "sh".into());
    let mut c = Command::new(sh);
    c.args(["-c", cmd]);
    c
}

#[cfg(unix)]
fn kill_tree(child: &mut Child) {
    // The child leads its own process group, so this reaches grandchildren too.
    let pid = child.id() as i32;
    unsafe {
        libc::kill(-pid, libc::SIGKILL);
    }
}

#[cfg(not(unix))]
fn kill_tree(child: &mut Child) {
    let _ = child.kill();
}

fn capture<R: Read + Send + 'static>(mut r: R) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 8192];
        let mut dropped = 0usize;
        loop {
            match r.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    buf.extend_from_slice(&chunk[..n]);
                    if buf.len() > CAPTURE_LIMIT {
                        // Keep the head and the tail; the tail usually has the error.
                        let keep_head = CAPTURE_LIMIT / 4;
                        let excess = buf.len() - CAPTURE_LIMIT;
                        buf.drain(keep_head..keep_head + excess);
                        dropped += excess;
                    }
                }
            }
        }
        let mut s = String::from_utf8_lossy(&buf).into_owned();
        if dropped > 0 {
            s.insert_str(
                (CAPTURE_LIMIT / 4).min(s.len()),
                &format!("\n… [{dropped} bytes of output omitted] …\n"),
            );
        }
        s
    })
}

/// Strip ANSI escape sequences so captured output is stable and readable.
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            } else {
                chars.next();
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// The last `n` non-empty-trailing lines of `s`.
pub fn tail(s: &str, n: usize) -> (String, usize) {
    let clean = strip_ansi(s);
    let lines: Vec<&str> = clean.trim_end().lines().collect();
    let skipped = lines.len().saturating_sub(n);
    (lines[skipped..].join("\n"), skipped)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn run_sh(cmd: &str, timeout_ms: u64, stdin: Option<&str>) -> Output {
        run(&Invocation {
            cmd,
            cwd: Path::new("."),
            env: &[("GREETING".into(), "hi".into())],
            stdin,
            timeout: Duration::from_millis(timeout_ms),
        })
    }

    #[test]
    fn captures_output_and_exit_code() {
        let o = run_sh("echo $GREETING; echo oops >&2; exit 3", 5000, None);
        assert_eq!(o.code, Some(3));
        assert_eq!(o.stdout, "hi\n");
        assert_eq!(o.stderr, "oops\n");
    }

    #[test]
    fn feeds_stdin() {
        let o = run_sh("tr a-z A-Z", 5000, Some("shout"));
        assert_eq!(o.stdout, "SHOUT");
    }

    #[test]
    fn kills_process_tree_on_timeout() {
        let start = Instant::now();
        let o = run_sh("sleep 5 & sleep 5; wait", 200, None);
        assert!(o.timed_out);
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "{:?}",
            start.elapsed()
        );
    }

    #[test]
    fn tail_and_ansi() {
        let (t, skipped) = tail("a\nb\n\u{1b}[31mc\u{1b}[0m\n", 2);
        assert_eq!(t, "b\nc");
        assert_eq!(skipped, 1);
    }
}
