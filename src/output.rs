//! Output and logging, as python misc.py print_* functions.

use std::fmt::Display;
use std::io::{IsTerminal, Write};
use std::os::unix::net::UnixDatagram;
use std::panic::Location;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, OnceLock};

use crate::config::BIN_NAME;
use crate::misc::{py_strip, str2bool};

const GREEN: &str = "\x1b[32m";
const YELLOW: &str = "\x1b[33m";
const RED: &str = "\x1b[31m";
const GREY: &str = "\x1b[90m";
const RESET: &str = "\x1b[0m";

static LOG: AtomicBool = AtomicBool::new(false);
static PREFIX: AtomicBool = AtomicBool::new(false);
static NOSTDOUT: AtomicBool = AtomicBool::new(false);
static NOWARN: AtomicBool = AtomicBool::new(false);
static NOTIFIER: OnceLock<Notifier> = OnceLock::new();
static DEBUG: LazyLock<(bool, Option<String>)> =
    LazyLock::new(|| debug_flag(|k| std::env::var(k).ok()));

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    pub summary: &'static str,
    pub icon: &'static str,
    pub body: String,
    pub urgency: u8,
}

pub type Notifier = fn(&Notification) -> Result<(), String>;

#[derive(Clone, Copy)]
enum Kind {
    Normal,
    NormalStderr,
    Ok,
    Warning,
    Error,
    Debug,
}

#[derive(Clone, Copy, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors python LogFlag/NoStdOutFlag"
)]
struct Flags {
    log: bool,
    prefix: bool,
    nostdout: bool,
    nowarn: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Stream {
    Stdout,
    Stderr,
}

struct Rendered {
    out: Option<(Stream, String)>,
    syslog: Option<(u8, String)>,
    notify: Option<Notification>,
}

pub fn set_log(on: bool) {
    LOG.store(on, Ordering::Relaxed);
}
pub fn set_prefix(on: bool) {
    PREFIX.store(on, Ordering::Relaxed);
}
pub fn set_nostdout(on: bool) {
    NOSTDOUT.store(on, Ordering::Relaxed);
}
pub fn set_nowarn(on: bool) {
    NOWARN.store(on, Ordering::Relaxed);
}
#[must_use]
pub fn nostdout() -> bool {
    NOSTDOUT.load(Ordering::Relaxed)
}
#[must_use]
pub fn nowarn() -> bool {
    NOWARN.load(Ordering::Relaxed)
}

/// `DebugFlag.debug`, read once from the process env.
#[must_use]
pub fn debug_enabled() -> bool {
    DEBUG.0
}

/// `DebugFlag.warning`.
#[must_use]
pub fn debug_warning() -> Option<&'static str> {
    DEBUG.1.as_deref()
}

/// Registers the notification sender. First call wins.
pub fn set_notifier(notifier: Notifier) {
    let _ = NOTIFIER.set(notifier);
}

fn debug_flag(env: impl Fn(&str) -> Option<String>) -> (bool, Option<String>) {
    let raw = env("UWSM_DEBUG")
        .or_else(|| env("DEBUG"))
        .unwrap_or_else(|| "0".to_owned());
    match str2bool(&raw) {
        Some(on) => (on, None),
        None => (
            false,
            Some(format!(
                "Expected boolean or numeric or empty value for DEBUG, got \"{raw}\", assuming False"
            )),
        ),
    }
}

fn flags() -> Flags {
    #[cfg(test)]
    if let Some(f) = FLAGS_OVERRIDE.with(std::cell::Cell::get) {
        return f;
    }
    Flags {
        log: LOG.load(Ordering::Relaxed),
        prefix: PREFIX.load(Ordering::Relaxed),
        nostdout: nostdout(),
        nowarn: nowarn(),
    }
}

/// Python `str.splitlines()`.
fn py_splitlines(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        if matches!(
            c,
            '\n' | '\r' | '\x0b' | '\x0c' | '\x1c'..='\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}'
        ) {
            out.push(&s[start..i]);
            let mut end = i + c.len_utf8();
            if c == '\r' && it.peek().is_some_and(|&(_, n)| n == '\n') {
                it.next();
                end += 1;
            }
            start = end;
        }
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

fn debug_text(file: &str, line: u32, msg: &str) -> String {
    format!("DEBUG {file}:{line}\n {msg} \nEND_DEBUG")
}

fn render(kind: Kind, msg: &str, end: &str, tty: bool, notify: bool, flags: Flags) -> Rendered {
    let (stream, color, level, note, suppress) = match kind {
        Kind::Normal | Kind::NormalStderr => {
            let stream = if matches!(kind, Kind::Normal) {
                Stream::Stdout
            } else {
                Stream::Stderr
            };
            let text = format!("{msg}{end}");
            let syslog = flags.log.then(|| (8 | 6, py_strip(&text).to_owned()));
            let out = (!(flags.nostdout && stream == Stream::Stdout)).then_some((stream, text));
            return Rendered {
                out,
                syslog,
                notify: None,
            };
        }
        Kind::Ok => (
            Stream::Stdout,
            GREEN,
            5,
            ("Message", "applications-system", 0),
            flags.nostdout,
        ),
        Kind::Warning => (
            Stream::Stdout,
            YELLOW,
            4,
            ("Warning", "dialog-warning", 1),
            flags.nostdout && flags.nowarn,
        ),
        Kind::Error => (Stream::Stderr, RED, 3, ("Error", "dialog-error", 2), false),
        Kind::Debug => (Stream::Stderr, GREY, 7, ("", "", 0), false),
    };
    let text = format!("{msg}\n");
    let out = if tty {
        (!suppress).then(|| format!("{color}{text}{RESET}"))
    } else if flags.prefix {
        let lines: Vec<String> = py_splitlines(&text)
            .iter()
            .map(|l| format!("<{level}>{l}"))
            .collect();
        Some(lines.join("\n") + "\n")
    } else {
        Some(text.clone())
    };
    Rendered {
        out: out.map(|s| (stream, s)),
        syslog: flags.log.then(|| (8 | level, py_strip(&text).to_owned())),
        notify: (notify && !tty).then(|| Notification {
            summary: note.0,
            icon: note.1,
            body: msg.to_owned(),
            urgency: note.2,
        }),
    }
}

#[cfg(test)]
#[derive(Default, Debug)]
pub(crate) struct Captured {
    pub stdout: String,
    pub stderr: String,
    pub syslog: Vec<(u8, String)>,
    pub notify: Vec<Notification>,
}

#[cfg(test)]
thread_local! {
    static CAPTURE: std::cell::RefCell<Option<Captured>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    static FLAGS_OVERRIDE: std::cell::Cell<Option<Flags>> = const { std::cell::Cell::new(None) };
}

/// Like `capture`, with `nostdout`/`nowarn` set for this thread only (the globals stay untouched).
#[cfg(test)]
pub(crate) fn capture_with<R>(
    nostdout: bool,
    nowarn: bool,
    f: impl FnOnce() -> R,
) -> (R, Captured) {
    let flags = Flags {
        nostdout,
        nowarn,
        ..Flags::default()
    };
    FLAGS_OVERRIDE.with(|c| c.set(Some(flags)));
    let r = capture(f);
    FLAGS_OVERRIDE.with(|c| c.set(None));
    r
}

/// Runs `f` with all output of this thread collected instead of written. Streams count as non-tty.
#[cfg(test)]
pub(crate) fn capture<R>(f: impl FnOnce() -> R) -> (R, Captured) {
    CAPTURE.with(|c| *c.borrow_mut() = Some(Captured::default()));
    let r = f();
    let captured = CAPTURE.with(|c| c.borrow_mut().take()).unwrap_or_default();
    (r, captured)
}

#[cfg(test)]
fn capturing() -> bool {
    CAPTURE.with(|c| c.borrow().is_some())
}
#[cfg(not(test))]
fn capturing() -> bool {
    false
}

fn is_tty(stream: Stream) -> bool {
    !capturing()
        && match stream {
            Stream::Stdout => std::io::stdout().is_terminal(),
            Stream::Stderr => std::io::stderr().is_terminal(),
        }
}

fn emit(r: &Rendered) {
    #[cfg(test)]
    {
        let done = CAPTURE.with(|c| {
            let mut c = c.borrow_mut();
            let Some(cap) = c.as_mut() else { return false };
            match &r.out {
                Some((Stream::Stdout, s)) => cap.stdout.push_str(s),
                Some((Stream::Stderr, s)) => cap.stderr.push_str(s),
                None => {}
            }
            cap.syslog.extend(r.syslog.clone());
            cap.notify.extend(r.notify.clone());
            true
        });
        if done {
            return;
        }
    }
    // write errors are ignored on purpose (D-004)
    match &r.out {
        Some((Stream::Stdout, s)) => {
            let mut o = std::io::stdout().lock();
            let _ = o.write_all(s.as_bytes()).and_then(|()| o.flush());
        }
        Some((Stream::Stderr, s)) => {
            let mut o = std::io::stderr().lock();
            let _ = o.write_all(s.as_bytes()).and_then(|()| o.flush());
        }
        None => {}
    }
    if let Some((pri, msg)) = &r.syslog
        && let Ok(sock) = UnixDatagram::unbound()
    {
        let _ = sock.send_to(format!("<{pri}>{BIN_NAME}: {msg}").as_bytes(), "/dev/log");
    }
    if let (Some(n), Some(notifier)) = (&r.notify, NOTIFIER.get())
        && let Err(e) = notifier(n)
    {
        warning(e);
    }
}

fn print(kind: Kind, msg: &str, end: &str, notify: bool) {
    let stream = match kind {
        Kind::Normal | Kind::Ok | Kind::Warning => Stream::Stdout,
        Kind::NormalStderr | Kind::Error | Kind::Debug => Stream::Stderr,
    };
    emit(&render(kind, msg, end, is_tty(stream), notify, flags()));
}

/// `print_normal(msg)`
pub fn normal(msg: impl Display) {
    print(Kind::Normal, &msg.to_string(), "\n", false);
}
/// `print_normal(msg, end=end)`
pub fn normal_end(msg: impl Display, end: &str) {
    print(Kind::Normal, &msg.to_string(), end, false);
}
/// `print_normal(msg, file=sys.stderr)`
pub fn normal_stderr(msg: impl Display) {
    print(Kind::NormalStderr, &msg.to_string(), "\n", false);
}
pub fn ok(msg: impl Display) {
    print(Kind::Ok, &msg.to_string(), "\n", false);
}
pub fn warning(msg: impl Display) {
    print(Kind::Warning, &msg.to_string(), "\n", false);
}
/// `print_warning(msg, notify=1)`
pub fn warning_notify(msg: impl Display) {
    print(Kind::Warning, &msg.to_string(), "\n", true);
}
pub fn error(msg: impl Display) {
    print(Kind::Error, &msg.to_string(), "\n", false);
}
/// `print_error(msg, notify=1)`
pub fn error_notify(msg: impl Display) {
    print(Kind::Error, &msg.to_string(), "\n", true);
}

/// Debug message with the caller's file and line. No-op unless debug is enabled.
#[track_caller]
pub fn debug(msg: impl Display) {
    if !debug_enabled() {
        return;
    }
    let loc = Location::caller();
    let text = debug_text(loc.file(), loc.line(), &msg.to_string());
    print(Kind::Debug, &text, "\n", false);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn kind_of(func: &str) -> (Kind, &'static str, bool) {
        match func {
            "normal" => (Kind::Normal, "\n", false),
            "normal_end" => (Kind::Normal, "", false),
            "normal_stderr" => (Kind::NormalStderr, "\n", false),
            "ok" => (Kind::Ok, "\n", false),
            "warning" => (Kind::Warning, "\n", false),
            "error" => (Kind::Error, "\n", false),
            "warning_notify" => (Kind::Warning, "\n", true),
            "error_notify" => (Kind::Error, "\n", true),
            other => panic!("unknown func {other}"),
        }
    }

    #[test]
    fn output_fixtures_match() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../tests/parity/fixtures/output.json")).unwrap();
        let mut bad = Vec::new();
        for c in &cases {
            let b = |k: &str| c[k].as_bool().unwrap();
            let (kind, end, notify) = kind_of(c["func"].as_str().unwrap());
            let flags = Flags {
                log: b("log"),
                prefix: b("prefix"),
                nostdout: b("nostdout"),
                nowarn: b("nowarn"),
            };
            let r = render(
                kind,
                c["msg"].as_str().unwrap(),
                end,
                b("tty"),
                notify,
                flags,
            );
            let (mut stdout, mut stderr) = (String::new(), String::new());
            match r.out {
                Some((Stream::Stdout, s)) => stdout = s,
                Some((Stream::Stderr, s)) => stderr = s,
                None => {}
            }
            let syslog: Vec<(u8, String)> = c["syslog"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| {
                    (
                        u8::try_from(x[0].as_u64().unwrap()).unwrap(),
                        x[1].as_str().unwrap().to_owned(),
                    )
                })
                .collect();
            let notes: Vec<(String, String, String, u64)> = c["notify"]
                .as_array()
                .unwrap()
                .iter()
                .map(|n| {
                    (
                        n["summary"].as_str().unwrap().to_owned(),
                        n["icon"].as_str().unwrap().to_owned(),
                        n["body"].as_str().unwrap().to_owned(),
                        n["urgency"].as_u64().unwrap(),
                    )
                })
                .collect();
            let got_notes: Vec<(String, String, String, u64)> = r
                .notify
                .iter()
                .map(|n| {
                    (
                        n.summary.to_owned(),
                        n.icon.to_owned(),
                        n.body.clone(),
                        u64::from(n.urgency),
                    )
                })
                .collect();
            if stdout != c["stdout"].as_str().unwrap()
                || stderr != c["stderr"].as_str().unwrap()
                || r.syslog.into_iter().collect::<Vec<_>>() != syslog
                || got_notes != notes
            {
                bad.push(format!("{c}\n  got stdout={stdout:?} stderr={stderr:?}"));
            }
        }
        assert!(
            bad.is_empty(),
            "{} mismatches:\n{}",
            bad.len(),
            bad.join("\n")
        );
    }

    #[test]
    fn py_splitlines_matches_python() {
        assert_eq!(py_splitlines("\n"), [""]);
        assert_eq!(py_splitlines(""), Vec::<&str>::new());
        assert_eq!(
            py_splitlines("a\r\nb\rc\x1cd\u{2028}e\n"),
            ["a", "b", "c", "d", "e"]
        );
    }

    #[test]
    fn debug_text_wraps_with_location_and_markers() {
        assert_eq!(
            debug_text("src/x.rs", 7, "m"),
            "DEBUG src/x.rs:7\n m \nEND_DEBUG"
        );
    }

    #[test]
    fn debug_flag_from_env() {
        let run = |u: Option<&str>, d: Option<&str>| {
            debug_flag(|k| match k {
                "UWSM_DEBUG" => u.map(str::to_owned),
                "DEBUG" => d.map(str::to_owned),
                _ => None,
            })
        };
        assert_eq!(run(None, None), (false, None));
        assert_eq!(run(None, Some("1")), (true, None));
        assert_eq!(run(Some(""), Some("1")), (false, None));
        assert_eq!(run(Some("yes"), None), (true, None));
        assert_eq!(
            run(None, Some("maybe")),
            (
                false,
                Some(
                    r#"Expected boolean or numeric or empty value for DEBUG, got "maybe", assuming False"#
                        .to_owned()
                )
            )
        );
    }

    #[test]
    fn capture_collects_stdout_and_stderr() {
        let ((), c) = capture(|| {
            warning("w");
            error("e");
            normal("n");
        });
        assert_eq!((c.stdout.as_str(), c.stderr.as_str()), ("w\nn\n", "e\n"));
    }
}
