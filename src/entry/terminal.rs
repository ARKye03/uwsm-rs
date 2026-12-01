//! Default terminal lookup (xdg-terminal-exec lists) and the negative cache.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use super::check::{check_entry_basic, check_entry_showin};
use super::find::{NegCache, ParserAction, find_entries, mtime};
use super::{Context, DesktopEntry, EntryError, MainArg};
use crate::config::BIN_NAME;
use crate::misc::{py_expanduser, py_float, py_normpath, py_strip, sane_split};
use crate::output;

#[derive(Clone, Debug)]
pub struct Terminal {
    pub entry: DesktopEntry,
    pub entry_id: String,
    pub entry_action_id: Option<String>,
    pub default_execargs: BTreeMap<String, String>,
}

type Found = (DesktopEntry, String, Option<String>);

/// Text-mode lines: split at `\n`, `\r\n` or `\r`, no trailing empty line.
fn text_lines(text: &str) -> Vec<String> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    text.split_inclusive('\n').map(str::to_owned).collect()
}

fn neg_cache_path(cache_home: &Path, name: &str) -> PathBuf {
    cache_home.join(format!("{BIN_NAME}-{name}"))
}

/// Reads `path;mtime` lines. Any bad line removes the file; the pairs before it are kept.
#[must_use]
pub fn read_neg_cache(cache_home: &Path, name: &str) -> NegCache {
    let path = neg_cache_path(cache_home, name);
    let mut out = NegCache::new();
    if !path.is_file() {
        output::debug(format_args!("no cache {}", path.display()));
        return out;
    }
    output::debug(format_args!("reading cache {}", path.display()));
    let parsed = (|| -> Result<(), String> {
        let text = fs::read_to_string(&path).map_err(|e| e.to_string())?;
        for line in text_lines(&text) {
            let parts: Vec<&str> = py_strip(&line).split(';').collect();
            let [p, t] = parts.as_slice() else {
                return Err(format!("expected 2 fields, got {}", parts.len()));
            };
            let t =
                py_float(t).ok_or_else(|| format!("could not convert string to float: '{t}'"))?;
            out.insert(PathBuf::from(p), t);
        }
        Ok(())
    })();
    if let Err(e) = parsed {
        output::debug(format_args!(
            "Removing cache file {} due to: {e}",
            path.display()
        ));
        let _ = fs::remove_file(&path);
    }
    output::debug(format_args!("got {} items", out.len()));
    out
}

/// Writes `path;mtime` lines; on error removes the file.
pub fn write_neg_cache(cache_home: &Path, name: &str, data: &NegCache) {
    let path = neg_cache_path(cache_home, name);
    output::debug(format_args!(
        "writing cache {} ({} items)",
        path.display(),
        data.len()
    ));
    let mut text = String::new();
    for (p, t) in data {
        let _ = writeln!(text, "{};{t:?}", p.display());
    }
    if let Err(e) = fs::create_dir_all(cache_home).and_then(|()| fs::write(&path, text)) {
        output::debug(format_args!(
            "Removing cache file {} due to: {e}",
            path.display()
        ));
        if path.is_file() {
            let _ = fs::remove_file(&path);
        }
    }
}

fn failed_check(e: &EntryError) -> bool {
    matches!(
        e,
        EntryError::Check(_) | EntryError::ExecUnescaped(_) | EntryError::ExecUnquoted(_)
    )
}

/// Parser for terminal entries. With `explicit` IDs only those are checked (no `ShowIn`, no cache).
///
/// # Errors
/// Errors other than failed checks.
pub fn entry_parser_terminal(
    ctx: &Context,
    entry_id: &str,
    entry_path: &Path,
    explicit: &[(String, Option<String>)],
    neg_cache: &mut NegCache,
) -> Result<ParserAction<Found>, EntryError> {
    if !explicit.is_empty() && !explicit.iter().any(|(i, _)| i == entry_id) {
        output::debug("not an entry we are looking for");
        return Ok(ParserAction::Drop);
    }
    // no mtime, no cache entry (D-020)
    let mut cache = || {
        if let Some(t) = mtime(entry_path) {
            neg_cache.insert(entry_path.to_owned(), t);
        }
    };
    let Ok(entry) = DesktopEntry::load(entry_path, &ctx.langs) else {
        output::debug("failed to parse entry");
        cache();
        return Ok(ParserAction::Drop);
    };
    if !entry.categories().contains(&"TerminalEmulator") {
        output::debug("not a TerminalEmulator");
        cache();
        return Ok(ParserAction::Drop);
    }
    if !explicit.is_empty() {
        let mut results = Vec::new();
        let mut tried: Vec<&Option<String>> = Vec::new();
        for (id, action) in explicit {
            if id != entry_id || tried.contains(&action) {
                continue;
            }
            tried.push(action);
            match check_entry_basic(ctx, &entry, action.as_deref()) {
                Ok(()) => {
                    let found = (entry.clone(), entry_id.to_owned(), action.clone());
                    if (id, action) == (&explicit[0].0, &explicit[0].1) {
                        output::debug("bingo");
                        return Ok(ParserAction::Return(found));
                    }
                    results.push(found);
                }
                // bad Exec quoting fails like a check (D-019)
                Err(e) if failed_check(&e) => {
                    output::debug(format_args!("action {action:?} failed basic checks"));
                }
                Err(e) => return Err(e),
            }
        }
        return Ok(if results.is_empty() {
            ParserAction::Drop
        } else {
            ParserAction::Extend(results)
        });
    }
    match check_entry_basic(ctx, &entry, None) {
        Ok(()) => {}
        Err(e) if failed_check(&e) => {
            output::debug("failed basic checks");
            cache();
            return Ok(ParserAction::Drop);
        }
        Err(e) => return Err(e),
    }
    if check_entry_showin(ctx, &entry).is_err() {
        output::debug("failed ShowIn checks");
        return Ok(ParserAction::Drop);
    }
    Ok(ParserAction::Return((entry, entry_id.to_owned(), None)))
}

#[derive(Default)]
struct Lists {
    terminals: Vec<(String, Option<String>)>,
    excluded: Vec<String>,
    unexcluded: Vec<String>,
    execargs: BTreeMap<String, String>,
}

impl Lists {
    fn read_line(&mut self, ctx: &Context, raw: &str) {
        let line = py_strip(raw);
        if line.is_empty() || line.starts_with('#') {
            return;
        }
        let has_entry = line.contains(".desktop");
        let (fb, rest) = if has_entry && line.starts_with('-') {
            (-1, &line[1..])
        } else if has_entry && line.starts_with('+') {
            (1, &line[1..])
        } else if has_entry && line.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
            (0, line)
        } else if let Some(l) = line.strip_prefix("/execarg_default:")
            && let Some((e, arg)) = l.split_once(".desktop:")
        {
            let entry = format!("{e}.desktop");
            if let Entry::Vacant(v) = self.execargs.entry(entry) {
                output::debug(format_args!(
                    "adding default exec arg for {}: {arg}",
                    v.key()
                ));
                v.insert(arg.to_owned());
            }
            return;
        } else {
            output::debug(format_args!("discarded config line {line}"));
            return;
        };
        let Ok(arg) = MainArg::parse(ctx, Some(OsStr::new(rest))) else {
            return;
        };
        let (Some(id), None) = (arg.entry_id, arg.path) else {
            return;
        };
        let action = arg.entry_action;
        let listed = self.excluded.contains(&id) || self.unexcluded.contains(&id);
        match fb {
            0 if !self.terminals.contains(&(id.clone(), action.clone())) => {
                output::debug(format_args!("got terminal entry {rest}"));
                self.terminals.push((id, action));
            }
            -1 if action.is_none() && !listed => self.excluded.push(id),
            1 if action.is_none() && !listed => self.unexcluded.push(id),
            _ => output::debug(format_args!("ignored line {line}")),
        }
    }
}

/// Finds the default terminal: explicit `xdg-terminals.list` entries first, then any
/// `TerminalEmulator` entry, skipping cached non-terminals.
///
/// # Errors
/// `NoTerminal`, or errors from the search.
pub fn find_terminal_entry(ctx: &Context) -> Result<Terminal, EntryError> {
    let mut dirs = ctx.dirs.config_dirs.clone();
    let home = py_normpath(&py_expanduser(OsStr::new("~"), &ctx.home));
    let data_home = py_normpath(ctx.dirs.data_home.as_os_str());
    for p in &ctx.dirs.data_dirs {
        let n = py_normpath(p.as_os_str());
        if n == data_home || n.as_bytes().starts_with(home.as_bytes()) {
            continue;
        }
        dirs.push(PathBuf::from(n).join("xdg-terminal-exec"));
    }
    let mut files: Vec<String> = sane_split(&ctx.current_desktop, ':')
        .into_iter()
        .filter(|d| !d.is_empty())
        .map(|d| format!("{d}-xdg-terminals.list"))
        .collect();
    files.push("xdg-terminals.list".to_owned());
    let mut lists = Lists::default();
    for dir in &dirs {
        for f in &files {
            let path = dir.join(f);
            let text = match fs::read(&path).map(String::from_utf8) {
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => {
                    output::warning_notify(e);
                    continue;
                }
                Ok(Err(e)) => {
                    output::warning_notify(e);
                    continue;
                }
                Ok(Ok(t)) => t,
            };
            output::debug(format_args!("reading {}", path.display()));
            for line in text_lines(&text) {
                lists.read_line(ctx, &line);
            }
        }
    }
    output::debug(format_args!(
        "explicit terminal_entries {:?}",
        lists.terminals
    ));
    let terminal = |(entry, entry_id, entry_action_id): Found, execargs| Terminal {
        entry,
        entry_id,
        entry_action_id,
        default_execargs: execargs,
    };
    if !lists.terminals.is_empty() {
        let mut throwaway = NegCache::new();
        let found = find_entries(ctx, "applications", None, &[], |id, p| {
            entry_parser_terminal(ctx, id, p, &lists.terminals, &mut throwaway)
        })?;
        for want in &lists.terminals {
            if let Some(f) = found.iter().find(|(_, i, a)| (i, a) == (&want.0, &want.1)) {
                output::debug(format_args!("found terminal {}:{:?}", want.0, want.1));
                return Ok(terminal(f.clone(), lists.execargs));
            }
        }
    }
    output::debug("no explicit terminals matched, starting terminal entry search");
    let initial = read_neg_cache(&ctx.dirs.cache_home, "not-terminals");
    let mut cache = initial.clone();
    let found = find_entries(
        ctx,
        "applications",
        Some(&initial),
        &lists.excluded,
        |id, p| entry_parser_terminal(ctx, id, p, &[], &mut cache),
    )?;
    let Some(first) = found.into_iter().next() else {
        return Err(EntryError::NoTerminal);
    };
    output::debug(format_args!("found terminal {}", first.1));
    if cache != initial {
        write_neg_cache(&ctx.dirs.cache_home, "not-terminals", &cache);
    }
    Ok(terminal(first, lists.execargs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::testutil::{build_tree, fixture, sub_root};
    use crate::output::capture;
    use serde_json::Value;
    use std::ffi::OsString;
    use std::path::PathBuf;

    #[test]
    fn neg_cache_fixtures_match() {
        let f = &fixture()["neg_cache"];
        for case in f["read"].as_array().unwrap() {
            let dir = tempfile::tempdir().unwrap();
            let p = dir.path().join("uwsm-not-terminals");
            std::fs::write(&p, case["content"].as_str().unwrap()).unwrap();
            let got = read_neg_cache(dir.path(), "not-terminals");
            let want: NegCache = case["result"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (PathBuf::from(k), v.as_f64().unwrap()))
                .collect();
            assert_eq!(got, want, "{case}");
            assert_eq!(
                p.exists(),
                case["exists_after"].as_bool().unwrap(),
                "{case}"
            );
        }
        for case in f["write"].as_array().unwrap() {
            let dir = tempfile::tempdir().unwrap();
            let home = dir.path().join("sub");
            let data: NegCache = case["data"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (PathBuf::from(k), v.as_f64().unwrap()))
                .collect();
            write_neg_cache(&home, "not-terminals", &data);
            let got = std::fs::read_to_string(home.join("uwsm-not-terminals")).ok();
            let set = |s: &str| {
                let mut l: Vec<String> = s.lines().map(str::to_owned).collect();
                l.sort();
                l
            };
            assert_eq!(
                got.as_deref().map(set),
                case["content"].as_str().map(set),
                "{case}"
            );
        }
    }

    #[test]
    fn terminal_fixtures_match() {
        for case in fixture()["terminal"].as_array().unwrap() {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            build_tree(root, &case["tree"]);
            let env = &case["env"];
            let ctx = Context::from_env(
                |k| {
                    env.get(k)
                        .map(|v| OsString::from(sub_root(v.as_str().unwrap(), root)))
                },
                root.to_owned(),
            );
            let rs = root.to_str().unwrap();
            let rel = |s: String| s.replace(rs, "$ROOT");
            let (res, c) = capture(|| find_terminal_entry(&ctx));
            let got = match res {
                Ok(t) => serde_json::json!({
                    "entry_id": t.entry_id,
                    "action": t.entry_action_id,
                    "filename": rel(t.entry.filename().display().to_string()),
                    "default_execargs": t.default_execargs,
                }),
                Err(e) => serde_json::json!({"error": rel(e.to_string())}),
            };
            assert_eq!(got, case["result"], "{}", case["name"]);
            let cache = std::fs::read_to_string(root.join("home/.cache/uwsm-not-terminals"))
                .ok()
                .map(|t| {
                    let mut l: Vec<String> = t.lines().map(|l| rel(l.to_owned())).collect();
                    l.sort();
                    l
                });
            assert_eq!(
                serde_json::json!(cache),
                case["neg_cache"],
                "{}",
                case["name"]
            );
            if case.get("stdout_builtin").is_some() {
                assert!(!c.stdout.is_empty(), "{}", case["name"]);
            } else {
                assert_eq!(
                    Value::from(rel(c.stdout)),
                    case["stdout"],
                    "{}",
                    case["name"]
                );
            }
        }
    }

    #[test]
    fn neg_cache_mtime_matches_python_float() {
        use std::time::{Duration, SystemTime};
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("f");
        std::fs::write(&p, "").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_789))
            .unwrap();
        assert_eq!(
            crate::entry::find::mtime(&p),
            Some(1_700_000_000.0 + 123_456_789.0 * 1e-9)
        );
    }
}
