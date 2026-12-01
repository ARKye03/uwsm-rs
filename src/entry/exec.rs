//! Exec expansion, tokenizing and field codes.

use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;

use super::desktop_entry::DesktopEntry;
use super::error::EntryError;
use crate::misc::{py_space, py_strip};
use crate::output;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionKeys {
    pub name: String,
    pub exec: Vec<String>,
    pub icon: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EntryArgs {
    Single(Vec<OsString>),
    PerInstance(Vec<Vec<OsString>>),
}

/// Expands `\s \n \t \r \\`; an unknown escape drops the backslash.
#[must_use]
pub fn entry_expand_str(value: &str) -> String {
    if !value.contains('\\') {
        return value.to_owned();
    }
    let mut out = String::with_capacity(value.len());
    let mut escaped = false;
    for c in value.chars() {
        if escaped {
            out.push(match c {
                's' => ' ',
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                other => other,
            });
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else {
            out.push(c);
        }
    }
    out
}

/// Python `repr()` of one char, as used in tokenizer errors.
fn py_repr(c: char) -> String {
    match c {
        '\'' => "\"'\"".to_owned(),
        '\\' => "'\\\\'".to_owned(),
        c => format!("'{c}'"),
    }
}

/// Unquotes and splits an (already expanded) Exec value.
///
/// # Errors
/// Unescaped or unquoted reserved chars.
pub fn entry_tokenize_exec(value: &str) -> Result<Vec<String>, EntryError> {
    let value = py_strip(value);
    output::debug(format_args!("tokenizer received {value}"));
    let mut cmd = Vec::new();
    let mut arg = String::new();
    let (mut quoted, mut in_space, mut escaped) = (false, false, false);
    for c in value.chars() {
        if in_space && py_space(c) {
            continue;
        }
        in_space = false;
        if quoted {
            if escaped {
                arg.push(c);
                escaped = false;
            } else if c == '"' {
                quoted = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '`' || c == '$' {
                return Err(EntryError::ExecUnescaped(py_repr(c)));
            } else {
                arg.push(c);
            }
            continue;
        }
        if c == '"' {
            quoted = true;
        } else if py_space(c) {
            in_space = true;
            cmd.push(std::mem::take(&mut arg));
        } else if "\t\n'\\><~|&;$*?#()`".contains(c) {
            return Err(EntryError::ExecUnquoted(py_repr(c)));
        } else {
            arg.push(c);
        }
    }
    cmd.push(arg);
    output::debug(format_args!("tokenizer produced {cmd:?}"));
    Ok(cmd)
}

/// Name, tokenized Exec and Icon of the entry or one of its actions. Never mutates the entry (D-014).
///
/// # Errors
/// Unknown action, tokenizer errors.
pub fn entry_action_keys(
    entry: &DesktopEntry,
    action: Option<&str>,
) -> Result<ActionKeys, EntryError> {
    let mut keys = ActionKeys {
        name: entry_expand_str(entry.name()),
        exec: entry_tokenize_exec(&entry_expand_str(entry.exec()))?,
        icon: entry.icon().to_owned(),
    };
    let Some(action) = action.filter(|a| !a.is_empty()) else {
        return Ok(keys);
    };
    if !entry.actions().contains(&action) {
        return Err(EntryError::NoAction {
            file: entry.filename().display().to_string(),
            action: action.to_owned(),
        });
    }
    let group = format!("Desktop Action {action}");
    keys.name = entry_expand_str(entry.value(&group, "Name", true));
    keys.exec = entry_tokenize_exec(&entry_expand_str(entry.value(&group, "Exec", false)))?;
    let icon = entry.value(&group, "Icon", true);
    if !icon.is_empty() {
        icon.clone_into(&mut keys.icon);
    }
    Ok(keys)
}

/// `urllib.parse.quote(p)` on bytes.
fn quote(p: &[u8]) -> String {
    let mut out = String::with_capacity(p.len());
    for &b in p {
        if b.is_ascii_alphanumeric() || b"_.-~/".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// Leaves URLs as they are, turns paths into `file://` URLs. Relative paths are made
/// absolute against `cwd` (D-013); the netloc is never validated (D-016); bytes are kept (D-015).
#[must_use]
pub fn path2url(arg: &OsStr, cwd: &Path) -> OsString {
    let b = arg.as_bytes();
    let start = b.iter().position(|&c| c > 0x20).unwrap_or(b.len());
    let s: Vec<u8> = b[start..]
        .iter()
        .copied()
        .filter(|c| !matches!(c, b'\t' | b'\r' | b'\n'))
        .collect();
    if let Some(i) = s.iter().position(|&c| c == b':')
        && i > 0
        && s[0].is_ascii_alphabetic()
        && s[..i]
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || b"+-.".contains(c))
    {
        return arg.to_owned();
    }
    let path = if b.starts_with(b"/") {
        b.to_vec()
    } else {
        cwd.join(arg).into_os_string().into_vec()
    };
    OsString::from(format!("file://{}", quote(&path)))
}

fn replace_os(s: &str, pat: &str, rep: &OsStr) -> OsString {
    let parts: Vec<&[u8]> = s.split(pat).map(str::as_bytes).collect();
    OsString::from_vec(parts.join(rep.as_bytes()))
}

/// Count of `%[A-Za-z]` fields not at index 0 (python regex `(?!^|[^%])%[a-zA-Z]`).
fn field_count(arg: &str) -> usize {
    let b = arg.as_bytes();
    let (mut i, mut n) = (1, 0);
    while i + 1 < b.len() {
        if b[i] == b'%' && b[i + 1].is_ascii_alphabetic() {
            n += 1;
            i += 2;
        } else {
            i += 1;
        }
    }
    n
}

/// Renders an entry's Exec with `args` into (cmd, args).
///
/// # Errors
/// Tokenizer errors, unknown action, field conflicts, args given to an entry without fields.
#[expect(
    clippy::too_many_lines,
    reason = "one branch per python gen_entry_args field case"
)]
pub fn gen_entry_args(
    entry: &DesktopEntry,
    args: &[OsString],
    action: Option<&str>,
    cwd: &Path,
) -> Result<(String, EntryArgs), EntryError> {
    let action = action.filter(|a| !a.is_empty());
    let keys = entry_action_keys(entry, action)?;
    let (cmd, pre) = keys
        .exec
        .split_first()
        .map_or((String::new(), &[][..]), |(c, p)| (c.clone(), p));
    output::debug(format_args!("entry_cmd, entry_args pre: {cmd} {pre:?}"));
    let mut out: Vec<OsString> = Vec::new();
    let mut encountered: Option<&str> = None;
    let mut field: Option<(&str, usize)> = None;
    let conflict = |enc: Option<&str>, a: &str| match enc {
        Some(e) => Err(EntryError::Args(format!(
            "Desktop entry has conflicting args: \"{e}\", \"{a}\""
        ))),
        None => Ok(()),
    };
    for a in pre {
        let a = a.as_str();
        if field_count(a) > 1 {
            return Err(EntryError::Args(format!(
                "More than one % field in argument: \"{a}\""
            )));
        }
        let deprecated = a
            .as_bytes()
            .windows(2)
            .any(|w| w[0] == b'%' && b"DdNnvm".contains(&w[1]));
        if a.contains("%%") {
            out.push(a.replace("%%", "%").into());
        } else if deprecated {
        } else if a.contains("%f") {
            conflict(encountered, a)?;
            encountered = Some(a);
            field = Some(("%f", out.len()));
            match args {
                [] => {}
                [one] => out.push(replace_os(a, "%f", one)),
                _ => out.push(a.into()),
            }
        } else if a == "%F" {
            conflict(encountered, a)?;
            encountered = Some(a);
            out.extend(args.iter().cloned());
        } else if a.contains("%F") {
            return Err(EntryError::Args(format!(
                "Encountered \"%F\" inside argument: \"{a}\""
            )));
        } else if a.contains("%u") {
            conflict(encountered, a)?;
            encountered = Some(a);
            field = Some(("%u", out.len()));
            match args {
                [] => {}
                [one] => out.push(replace_os(a, "%u", &path2url(one, cwd))),
                _ => out.push(a.into()),
            }
        } else if a == "%U" {
            conflict(encountered, a)?;
            encountered = Some(a);
            out.extend(args.iter().map(|x| path2url(x, cwd)));
        } else if a.contains("%U") {
            return Err(EntryError::Args(format!(
                "Encountered \"%U\" inside argument: \"{a}\""
            )));
        } else if a == "%c" {
            out.push(entry_expand_str(entry.name()).into());
        } else if a == "%k" {
            out.push(entry.filename().as_os_str().to_owned());
        } else if a == "%i" {
            if !keys.icon.is_empty() {
                out.push("--icon".into());
                out.push(keys.icon.clone().into());
            }
        } else {
            out.push(a.into());
        }
    }
    output::debug(format_args!("entry_cmd, entry_args post: {cmd} {out:?}"));
    if !args.is_empty() && encountered.is_none() {
        let base = entry
            .filename()
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        return Err(EntryError::Args(match action {
            Some(act) => format!("Entry \"{base}\" action \"{act}\" does not support arguments"),
            None => format!("Entry \"{base}\" does not support arguments"),
        }));
    }
    // one instance per arg, also for a field inside a longer argument (D-012)
    if let (true, Some((f, idx))) = (args.len() > 1, field) {
        let instances = args
            .iter()
            .map(|arg| {
                let mut cur = out.clone();
                let rep = if f == "%u" {
                    path2url(arg, cwd)
                } else {
                    arg.clone()
                };
                cur[idx] = replace_os(&cur[idx].to_string_lossy(), f, &rep);
                cur
            })
            .collect();
        return Ok((cmd, EntryArgs::PerInstance(instances)));
    }
    Ok((cmd, EntryArgs::Single(out)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::testutil::{build_tree, fixture};
    use serde_json::Value;
    use std::os::unix::ffi::OsStrExt;

    fn s(v: &Value) -> &str {
        v.as_str().unwrap()
    }

    fn strs(v: &Value) -> Vec<String> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|x| s(x).to_owned())
            .collect()
    }

    #[test]
    fn expand_fixtures_match() {
        for row in fixture()["expand"].as_array().unwrap() {
            assert_eq!(entry_expand_str(s(&row[0])), s(&row[1]), "{row}");
        }
    }

    #[test]
    fn tokenize_fixtures_match() {
        for row in fixture()["tokenize"].as_array().unwrap() {
            let got = match entry_tokenize_exec(s(&row[0])) {
                Ok(t) => serde_json::json!({ "ok": t }),
                Err(e) => serde_json::json!({ "error": e.to_string() }),
            };
            assert_eq!(got, row[1], "{row}");
        }
    }

    #[test]
    fn path2url_fixtures_match() {
        for row in fixture()["path2url"].as_array().unwrap() {
            let got = path2url(OsStr::new(s(&row[0])), Path::new("/work"));
            assert_eq!(got, OsStr::new(s(&row[1])), "{row}");
        }
    }

    #[test]
    fn action_keys_fixtures_match() {
        let f = fixture();
        let dir = tempfile::tempdir().unwrap();
        build_tree(dir.path(), &f["corpus"]);
        let rs = dir.path().to_str().unwrap();
        for case in f["action_keys"].as_array().unwrap() {
            let e = DesktopEntry::load(&dir.path().join(s(&case["file"])), &[]).unwrap();
            let got = match entry_action_keys(&e, case["action"].as_str()) {
                Ok(k) => serde_json::json!({"name": k.name, "exec": k.exec, "icon": k.icon}),
                Err(err) => serde_json::json!({"error": err.to_string().replace(rs, "$ROOT")}),
            };
            assert_eq!(got, case["result"], "{case}");
        }
    }

    #[test]
    fn gen_args_fixtures_match() {
        let f = fixture();
        let dir = tempfile::tempdir().unwrap();
        build_tree(dir.path(), &f["corpus"]);
        let rs = dir.path().to_str().unwrap();
        let lossy = |v: &[OsString]| -> Vec<String> {
            v.iter()
                .map(|a| a.to_string_lossy().replace(rs, "$ROOT"))
                .collect()
        };
        for case in f["gen_args"].as_array().unwrap() {
            let e = DesktopEntry::load(&dir.path().join(s(&case["file"])), &[]).unwrap();
            let args: Vec<OsString> = strs(&case["args"])
                .into_iter()
                .map(OsString::from)
                .collect();
            let got = match gen_entry_args(&e, &args, case["action"].as_str(), Path::new("/work")) {
                Ok((cmd, EntryArgs::Single(a))) => {
                    serde_json::json!({"cmd": cmd, "args": lossy(&a)})
                }
                Ok((cmd, EntryArgs::PerInstance(a))) => serde_json::json!({
                    "cmd": cmd,
                    "args": a.iter().map(|i| lossy(i)).collect::<Vec<_>>()
                }),
                Err(err) => serde_json::json!({"error": err.to_string().replace(rs, "$ROOT")}),
            };
            assert_eq!(got, case["result"], "{case}");
        }
    }

    #[test]
    fn path2url_percent_encodes_non_utf8_d015() {
        assert_eq!(
            path2url(OsStr::from_bytes(b"/caf\xe9"), Path::new("/")),
            OsString::from("file:///caf%E9")
        );
    }

    #[test]
    fn gen_args_keeps_non_utf8_file_arg_d015() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.desktop");
        std::fs::write(
            &p,
            "[Desktop Entry]\nType=Application\nName=X\nExec=okbin %f\n",
        )
        .unwrap();
        let e = DesktopEntry::load(&p, &[]).unwrap();
        let arg = OsStr::from_bytes(b"caf\xe9").to_owned();
        let (_, out) =
            gen_entry_args(&e, std::slice::from_ref(&arg), None, Path::new("/")).unwrap();
        assert_eq!(out, EntryArgs::Single(vec![arg]));
    }
}
