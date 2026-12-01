//! Python `misc.Val` patterns as hand-written checks.

/// `Val.wm_id.pattern`.
pub const WM_ID_PATTERN: &str = r"\A[a-zA-Z0-9_:.-]+\Z";

fn word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn unit_char(c: char) -> bool {
    word(c) || matches!(c, ':' | '.' | '\\' | '-')
}

#[must_use]
pub fn is_wm_id(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| word(c) || matches!(c, ':' | '.' | '-'))
}

#[must_use]
pub fn is_dn_colon(s: &str) -> bool {
    s.split(':')
        .all(|p| !p.is_empty() && p.chars().all(|c| word(c) || matches!(c, '.' | '-')))
}

/// The `.` before `desktop` is an unescaped regex dot (any char but newline).
#[must_use]
pub fn is_entry_id(s: &str) -> bool {
    let Some(head) = s.strip_suffix("desktop") else {
        return false;
    };
    let mut chars = head.chars();
    if chars.next_back().is_none_or(|c| c == '\n') {
        return false;
    }
    let mut p = chars.as_str().chars();
    p.next().is_some_and(word) && p.all(|c| word(c) || matches!(c, '.' | '-'))
}

#[must_use]
pub fn is_action_id(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// Regex `search`: anything may precede the matched unit name.
#[must_use]
pub fn is_unit_ext(s: &str) -> bool {
    fn tail(p: &str) -> bool {
        let p = p.strip_suffix('@').unwrap_or(p);
        p.chars().next_back().is_some_and(unit_char)
    }
    let fixed = ["service", "slice", "scope", "target", "socket"]
        .iter()
        .any(|ext| {
            s.strip_suffix(ext)
                .and_then(|p| p.strip_suffix('.'))
                .is_some_and(tail)
        });
    fixed || conf_alt(s, tail)
}

fn conf_alt(s: &str, tail: fn(&str) -> bool) -> bool {
    let Some(head) = s.strip_suffix("conf") else {
        return false;
    };
    let mut chars = head.chars();
    if chars.next_back().is_none_or(|c| c == '\n') {
        return false;
    }
    let t = chars.as_str();
    let Some((before, run)) = t.rsplit_once('/') else {
        return false;
    };
    !run.is_empty() && run.chars().all(unit_char) && before.strip_suffix(".d").is_some_and(tail)
}

#[must_use]
pub fn is_sh_varname(s: &str) -> bool {
    let mut c = s.chars();
    match c.next() {
        Some('_') => !c.as_str().is_empty() && c.all(word),
        Some(f) if f.is_ascii_alphabetic() => c.all(word),
        _ => false,
    }
}

/// Regex `match` of `^Invalid key: \w+\[.+\]$`.
#[must_use]
pub fn is_invalid_locale_key_error(s: &str) -> bool {
    let s = s.strip_suffix('\n').unwrap_or(s);
    if s.contains('\n') {
        return false;
    }
    let Some(rest) = s.strip_prefix("Invalid key: ") else {
        return false;
    };
    let w = |c: char| c.is_alphanumeric() || c == '_';
    let Some(i) = rest.find(|c: char| !w(c)) else {
        return false;
    };
    i > 0
        && rest[i..]
            .strip_prefix('[')
            .and_then(|r| r.strip_suffix(']'))
            .is_some_and(|inner| !inner.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    type Check = (&'static str, fn(&str) -> bool);

    #[test]
    fn validate_fixtures_match() {
        let f: Value =
            serde_json::from_str(include_str!("../tests/parity/fixtures/validate.json")).unwrap();
        assert_eq!(WM_ID_PATTERN, f["wm_id_pattern"].as_str().unwrap());
        let funcs: [Check; 7] = [
            ("wm_id", is_wm_id),
            ("dn_colon", is_dn_colon),
            ("entry_id", is_entry_id),
            ("action_id", is_action_id),
            ("unit_ext", is_unit_ext),
            ("sh_varname", is_sh_varname),
            ("invalid_locale_key_error", is_invalid_locale_key_error),
        ];
        let mut bad = Vec::new();
        for (name, func) in funcs {
            for row in f[name].as_array().unwrap() {
                let s = row[0].as_str().unwrap();
                if func(s) != row[1].as_bool().unwrap() {
                    bad.push(format!("{name} {s:?} want {}", row[1]));
                }
            }
        }
        assert!(bad.is_empty(), "mismatches:\n{}", bad.join("\n"));
    }
}
