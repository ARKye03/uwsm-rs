//! Small helpers shared across commands.

use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::hash::{BuildHasher, RandomState};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// Boolean'ish string to bool, as python `str2bool_plus(s)`: numbers are true when > 0,
/// empty/no/false/n are false, yes/true/y are true (case-insensitive). `None` if neither.
#[must_use]
pub fn str2bool(s: &str) -> Option<bool> {
    str2bool_numeric(s).map(|n| n > 0)
}

/// Python `str2bool_plus(s, numeric=True)`: numbers as is (saturating at `u64::MAX`),
/// empty/no/false/n give 0, yes/true/y give 1. `None` if neither.
#[must_use]
pub fn str2bool_numeric(s: &str) -> Option<u64> {
    // shortcut: python isnumeric() also accepts non-ASCII digits; ASCII only here, extend if anyone sets such values.
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) {
        return Some(s.bytes().fold(0u64, |n, b| {
            n.saturating_mul(10).saturating_add(u64::from(b - b'0'))
        }));
    }
    match s.to_lowercase().as_str() {
        "" | "no" | "false" | "n" => Some(0),
        "yes" | "true" | "y" => Some(1),
        _ => None,
    }
}

/// Splits by `delimiter`, but an empty string gives an empty list.
#[must_use]
pub fn sane_split(s: &str, delimiter: char) -> Vec<&str> {
    if s.is_empty() {
        Vec::new()
    } else {
        s.split(delimiter).collect()
    }
}

/// `len` random lowercase hex chars. Not cryptographic.
#[must_use]
pub fn random_hex(len: usize) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut out = String::with_capacity(len + 16);
    while out.len() < len {
        let n = RandomState::new().hash_one(COUNTER.fetch_add(1, Ordering::Relaxed));
        let _ = write!(out, "{n:016x}");
    }
    out.truncate(len);
    out
}

/// Python `str.isspace()` for one char.
#[must_use]
pub fn py_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

/// Python `str.split()` with no arguments.
#[must_use]
pub fn py_split(s: &str) -> Vec<&str> {
    s.split(py_space).filter(|t| !t.is_empty()).collect()
}

/// Python `str.strip()` with no arguments.
#[must_use]
pub fn py_strip(s: &str) -> &str {
    s.trim_matches(py_space)
}

/// Python `posixpath.normpath`, on bytes.
#[must_use]
pub fn py_normpath(p: &OsStr) -> OsString {
    let b = p.as_bytes();
    if b.is_empty() {
        return OsString::from(".");
    }
    let lead: &[u8] = if b.starts_with(b"//") && !b.starts_with(b"///") {
        b"//"
    } else if b.starts_with(b"/") {
        b"/"
    } else {
        b""
    };
    let mut parts: Vec<&[u8]> = Vec::new();
    for part in b.split(|&c| c == b'/') {
        match part {
            b"" | b"." => {}
            b".." => {
                if !lead.is_empty() && parts.is_empty() {
                } else if parts.last().is_some_and(|l| *l != b"..") {
                    parts.pop();
                } else {
                    parts.push(part);
                }
            }
            _ => parts.push(part),
        }
    }
    let mut out = lead.to_vec();
    out.extend(parts.join(&b'/'));
    if out.is_empty() {
        out.push(b'.');
    }
    OsString::from_vec(out)
}

/// Python `posixpath.expanduser` with `HOME = home`. `~user` is left as is (D-010).
#[must_use]
pub fn py_expanduser(p: &OsStr, home: &OsStr) -> OsString {
    let b = p.as_bytes();
    let rest = match b.strip_prefix(b"~") {
        Some(r) if r.is_empty() || r.starts_with(b"/") => r,
        _ => return p.to_owned(),
    };
    let h = home.as_bytes();
    let end = h.iter().rposition(|&c| c != b'/').map_or(0, |i| i + 1);
    let mut out = h[..end].to_vec();
    out.extend_from_slice(rest);
    if out.is_empty() {
        out.push(b'/');
    }
    OsString::from_vec(out)
}

/// Python `posixpath.relpath`, with relative paths made absolute against `cwd`.
#[must_use]
pub fn py_relpath(path: &OsStr, start: &OsStr, cwd: &Path) -> OsString {
    let abs = |p: &OsStr| -> Vec<u8> {
        let joined = if p.as_bytes().starts_with(b"/") {
            p.to_owned()
        } else {
            cwd.join(p).into_os_string()
        };
        py_normpath(&joined).into_vec()
    };
    let (p, s) = (abs(path), abs(start));
    let split = |v: &[u8]| -> Vec<Vec<u8>> {
        v.split(|&c| c == b'/')
            .filter(|x| !x.is_empty())
            .map(<[u8]>::to_vec)
            .collect()
    };
    let (p, s) = (split(&p), split(&s));
    let i = p.iter().zip(&s).take_while(|(a, b)| a == b).count();
    let mut parts: Vec<Vec<u8>> = vec![b"..".to_vec(); s.len() - i];
    parts.extend(p[i..].iter().cloned());
    if parts.is_empty() {
        return OsString::from(".");
    }
    OsString::from_vec(parts.join(&b'/'))
}

/// Python `float(s)`: surrounding whitespace and `_` between digits allowed, `inf`/`nan` in any case.
// shortcut: non-ASCII digits rejected, extend if a real value uses them.
#[must_use]
pub fn py_float(s: &str) -> Option<f64> {
    let s = py_strip(s);
    let b = s.as_bytes();
    let underscores_ok = b.iter().enumerate().all(|(i, &c)| {
        c != b'_'
            || (i > 0 && b[i - 1].is_ascii_digit() && b.get(i + 1).is_some_and(u8::is_ascii_digit))
    });
    if !underscores_ok {
        return None;
    }
    s.replace('_', "").parse().ok()
}

/// Python `shlex.quote`.
#[must_use]
pub fn shlex_quote(s: &str) -> std::borrow::Cow<'_, str> {
    if s.is_empty() {
        return "''".into();
    }
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c))
    {
        return s.into();
    }
    format!("'{}'", s.replace('\'', "'\"'\"'")).into()
}

/// Python `shlex.join`.
#[must_use]
pub fn shlex_join<S: AsRef<str>>(args: &[S]) -> String {
    args.iter()
        .map(|a| shlex_quote(a.as_ref()))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn str2bool_accepts_true_words_and_positive_numbers() {
        for s in ["yes", "TRUE", "y", "1", "42"] {
            assert_eq!(str2bool(s), Some(true), "{s}");
        }
    }

    #[test]
    fn str2bool_accepts_false_words_zero_and_empty() {
        for s in ["no", "False", "n", "0", "00", ""] {
            assert_eq!(str2bool(s), Some(false), "{s}");
        }
    }

    #[test]
    fn str2bool_rejects_other_strings() {
        assert_eq!(str2bool("maybe"), None);
    }

    fn fixture() -> serde_json::Value {
        serde_json::from_str(include_str!("../tests/parity/fixtures/misc.json")).unwrap()
    }

    fn s(v: &serde_json::Value) -> &str {
        v.as_str().unwrap()
    }

    #[test]
    fn misc_fixtures_match() {
        let f = fixture();
        let mut bad = Vec::new();
        for row in f["str2bool"].as_array().unwrap() {
            let want = row[1].as_bool();
            if str2bool(s(&row[0])) != want {
                bad.push(format!("str2bool {row}"));
            }
        }
        for row in f["str2bool_numeric"].as_array().unwrap() {
            if str2bool_numeric(s(&row[0])) != row[1].as_u64() {
                bad.push(format!("str2bool_numeric {row}"));
            }
        }
        for row in f["sane_split"].as_array().unwrap() {
            let d = s(&row[1]).chars().next().unwrap();
            let want: Vec<&str> = row[2].as_array().unwrap().iter().map(s).collect();
            if sane_split(s(&row[0]), d) != want {
                bad.push(format!("sane_split {row}"));
            }
        }
        for row in f["split"].as_array().unwrap() {
            let want: Vec<&str> = row[1].as_array().unwrap().iter().map(s).collect();
            if py_split(s(&row[0])) != want {
                bad.push(format!("split {row}"));
            }
        }
        for row in f["strip"].as_array().unwrap() {
            if py_strip(s(&row[0])) != s(&row[1]) {
                bad.push(format!("strip {row}"));
            }
        }
        assert!(bad.is_empty(), "mismatches:\n{}", bad.join("\n"));
    }

    #[test]
    fn random_hex_has_requested_length_and_charset() {
        for n in [0, 8, 16, 40] {
            let h = random_hex(n);
            assert_eq!(h.len(), n);
            assert!(
                h.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            );
        }
    }

    #[test]
    fn random_hex_differs_between_calls() {
        assert_ne!(random_hex(16), random_hex(16));
    }
    fn os(v: &serde_json::Value) -> &OsStr {
        OsStr::new(s(v))
    }

    #[test]
    fn path_fixtures_match() {
        let f = fixture();
        let mut bad = Vec::new();
        for row in f["normpath"].as_array().unwrap() {
            if py_normpath(os(&row[0])) != os(&row[1]) {
                bad.push(format!("normpath {row}"));
            }
        }
        for row in f["expanduser"].as_array().unwrap() {
            if py_expanduser(os(&row[0]), os(&row[1])) != os(&row[2]) {
                bad.push(format!("expanduser {row}"));
            }
        }
        for row in f["relpath"].as_array().unwrap() {
            if py_relpath(os(&row[0]), os(&row[1]), Path::new("/")) != os(&row[2]) {
                bad.push(format!("relpath {row}"));
            }
        }
        assert!(bad.is_empty(), "mismatches:\n{}", bad.join("\n"));
    }
    #[test]
    fn shlex_fixtures_match() {
        let f: serde_json::Value =
            serde_json::from_str(include_str!("../tests/parity/fixtures/units.json")).unwrap();
        for row in f["shlex"].as_array().unwrap() {
            assert_eq!(shlex_quote(s(&row[0])), s(&row[1]), "{row}");
        }
        assert_eq!(
            shlex_join(&["/usr/bin/uwsm", "aux", "exec", "--", "%I", ""]),
            "/usr/bin/uwsm aux exec -- %I ''"
        );
    }
    #[test]
    fn float_fixtures_match() {
        for row in fixture()["float"].as_array().unwrap() {
            let got = py_float(s(&row[0]));
            match &row[1] {
                serde_json::Value::Null => assert_eq!(got, None, "{row}"),
                serde_json::Value::String(t) if t == "nan" => {
                    assert!(got.unwrap().is_nan(), "{row}");
                }
                serde_json::Value::String(t) => assert_eq!(
                    got,
                    Some(if t == "inf" {
                        f64::INFINITY
                    } else {
                        f64::NEG_INFINITY
                    }),
                    "{row}"
                ),
                n => assert_eq!(got, n.as_f64(), "{row}"),
            }
        }
    }
}
