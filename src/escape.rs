//! systemd-style escaping, as python `char2cesc` and `simple_systemd_escape`.

use std::fmt::Write as _;

/// `\xNN` (lowercase hex) for each UTF-8 byte.
#[must_use]
pub fn char2cesc(s: &str) -> String {
    s.bytes().fold(String::new(), |mut out, b| {
        let _ = write!(out, "\\x{b:02x}");
        out
    })
}

/// Escapes simple strings by systemd rules. `start=false` when the result isn't the start of a name.
#[must_use]
pub fn simple_systemd_escape(s: &str, start: bool) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    if start && let Some(r) = s.strip_prefix('.') {
        out.push_str(&char2cesc("."));
        rest = r;
    }
    for c in rest.chars() {
        match c {
            '/' => out.push('-'),
            '.' | '_' | '0'..=':' | 'A'..='Z' | 'a'..='z' => out.push(c),
            _ => out.push_str(&char2cesc(c.encode_utf8(&mut [0; 4]))),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn escape_fixtures_match() {
        let rows: Vec<Value> =
            serde_json::from_str(include_str!("../tests/parity/fixtures/escape.json")).unwrap();
        let mut bad = Vec::new();
        for r in &rows {
            let s = r["s"].as_str().unwrap();
            let got = (
                char2cesc(s),
                simple_systemd_escape(s, true),
                simple_systemd_escape(s, false),
            );
            let want = (
                r["cesc"].as_str().unwrap().to_owned(),
                r["start"].as_str().unwrap().to_owned(),
                r["nostart"].as_str().unwrap().to_owned(),
            );
            if got != want {
                bad.push(format!("{s:?}: got {got:?} want {want:?}"));
            }
        }
        assert!(bad.is_empty(), "mismatches:\n{}", bad.join("\n"));
    }
}
