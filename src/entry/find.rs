//! Entry search over XDG data dirs.

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use super::check::check_entry_basic;
use super::{Context, DesktopEntry, EntryError};
use crate::output;
use crate::validate::is_entry_id;

/// Path to mtime of entries known not to be what is searched for.
pub type NegCache = BTreeMap<PathBuf, f64>;

/// What `find_entries` does with a parser's result.
pub enum ParserAction<T> {
    Append(T),
    Extend(Vec<T>),
    Return(T),
    Drop,
}

/// `CPython` `st_mtime` of a path, following symlinks.
#[expect(
    clippy::cast_precision_loss,
    reason = "same float as CPython's st_mtime"
)]
pub(crate) fn mtime(path: &Path) -> Option<f64> {
    let d = fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?;
    Some(d.as_secs() as f64 + f64::from(d.subsec_nanos()) * 1e-9)
}

type Visit<'a> = dyn FnMut(&Path, &OsStr) -> Result<bool, EntryError> + 'a;

/// `os.walk(dir, followlinks=True)`: files of a dir in read order, then its subdirs.
/// Unlike Python, a symlink back to an ancestor is not followed (D-021).
/// Returns true when `visit` asked to stop.
fn walk(
    dir: &Path,
    ancestors: &mut Vec<(u64, u64)>,
    visit: &mut Visit<'_>,
) -> Result<bool, EntryError> {
    // a dir already being walked further up is a symlink loop: skip it (D-021)
    let Ok(meta) = fs::metadata(dir) else {
        return Ok(false);
    };
    let id = (meta.dev(), meta.ino());
    if ancestors.contains(&id) {
        return Ok(false);
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return Ok(false);
    };
    let (mut files, mut subdirs) = (Vec::new(), Vec::new());
    for e in rd.flatten() {
        let p = e.path();
        if fs::metadata(&p).is_ok_and(|m| m.is_dir()) {
            subdirs.push(p);
        } else {
            files.push(e.file_name());
        }
    }
    for name in files {
        if visit(dir, &name)? {
            return Ok(true);
        }
    }
    ancestors.push(id);
    for d in subdirs {
        if walk(&d, ancestors, visit)? {
            ancestors.pop();
            return Ok(true);
        }
    }
    ancestors.pop();
    Ok(false)
}

/// Walks `subpath` in every data dir and feeds each new valid entry ID to `parser`.
///
/// # Errors
/// Whatever the parser returns.
pub fn find_entries<T>(
    ctx: &Context,
    subpath: &str,
    reject_pmt: Option<&NegCache>,
    reject_ids: &[String],
    mut parser: impl FnMut(&str, &Path) -> Result<ParserAction<T>, EntryError>,
) -> Result<Vec<T>, EntryError> {
    let mut seen = HashSet::new();
    let mut results = Vec::new();
    output::debug(format_args!("searching entries in {subpath}"));
    for data_dir in ctx.dirs.load_data_paths(subpath) {
        let mut ret = None;
        walk(&data_dir, &mut Vec::new(), &mut |dirpath, name| {
            if !name.as_bytes().ends_with(b".desktop") {
                return Ok(false);
            }
            let entry_path = dirpath.join(name);
            // an unreadable mtime is never rejected (D-020)
            if let Some(&t) = reject_pmt.and_then(|p| p.get(&entry_path))
                && mtime(&entry_path) == Some(t)
            {
                output::debug(format_args!(
                    "rejected {} by path to mtime mapping",
                    entry_path.display()
                ));
                return Ok(false);
            }
            let Some(rel) = entry_path
                .strip_prefix(&data_dir)
                .ok()
                .and_then(Path::to_str)
            else {
                return Ok(false);
            };
            let id = rel.replace('/', "-");
            if reject_ids.contains(&id) {
                output::debug(format_args!("rejected {} by id list", entry_path.display()));
                return Ok(false);
            }
            if !is_entry_id(&id) {
                return Ok(false);
            }
            if !seen.insert(id.clone()) {
                output::debug(format_args!("already seen {id}"));
                return Ok(false);
            }
            output::debug(format_args!("considering {id} {}", entry_path.display()));
            match parser(&id, &entry_path)? {
                ParserAction::Return(x) => {
                    ret = Some(x);
                    return Ok(true);
                }
                ParserAction::Append(x) => results.push(x),
                ParserAction::Extend(v) => results.extend(v),
                ParserAction::Drop => {}
            }
            Ok(false)
        })?;
        if let Some(x) = ret {
            return Ok(vec![x]);
        }
    }
    Ok(results)
}

/// Parser for `wayland-sessions`: entries that load and pass the basic checks.
/// Bad Exec quoting drops the entry like a failed check (D-019).
///
/// # Errors
/// None in practice; kept for the parser signature.
pub fn entry_parser_session(
    ctx: &Context,
    entry_id: &str,
    entry_path: &Path,
) -> Result<ParserAction<(String, DesktopEntry)>, EntryError> {
    let Ok(entry) = DesktopEntry::load(entry_path, &ctx.langs) else {
        output::debug(format_args!(
            "failed parsing {}, skipping",
            entry_path.display()
        ));
        return Ok(ParserAction::Drop);
    };
    match check_entry_basic(ctx, &entry, None) {
        Ok(()) => Ok(ParserAction::Append((entry_id.to_owned(), entry))),
        Err(EntryError::Check(_) | EntryError::ExecUnescaped(_) | EntryError::ExecUnquoted(_)) => {
            Ok(ParserAction::Drop)
        }
        Err(e) => Err(e),
    }
}

/// Parser returning the entry with `match_id` once it passes the basic checks.
///
/// # Errors
/// `ParseFailed` or the check's error for the matching entry.
pub fn entry_parser_by_ids(
    ctx: &Context,
    entry_id: &str,
    entry_path: &Path,
    match_id: &str,
    match_action: Option<&str>,
) -> Result<ParserAction<DesktopEntry>, EntryError> {
    if entry_id != match_id {
        output::debug("not an entry we are looking for");
        return Ok(ParserAction::Drop);
    }
    let entry =
        DesktopEntry::load(entry_path, &ctx.langs).map_err(|source| EntryError::ParseFailed {
            id: match_id.to_owned(),
            path: entry_path.display().to_string(),
            source,
        })?;
    check_entry_basic(ctx, &entry, match_action)?;
    output::debug("matched and checked");
    Ok(ParserAction::Return(entry))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::testutil::{build_tree, fixture, sub_root};
    use serde_json::Value;
    use std::ffi::OsString;

    fn ctx(root: &Path, env: &Value) -> Context {
        Context::from_env(
            |k| {
                env.get(k)
                    .map(|v| OsString::from(sub_root(v.as_str().unwrap(), root)))
            },
            root.to_owned(),
        )
    }

    fn sort_err_lines(msg: &str) -> String {
        let (mut errs, head): (Vec<&str>, Vec<&str>) =
            msg.split('\n').partition(|l| l.starts_with("  err: "));
        errs.sort_unstable();
        head.into_iter().chain(errs).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn find_fixtures_match() {
        for case in fixture()["find"].as_array().unwrap() {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            build_tree(root, &case["tree"]);
            let ctx = ctx(root, &case["env"]);
            let rs = root.to_str().unwrap();
            let rel = |s: String| s.replace(rs, "$ROOT");
            let mut list = find_entries(&ctx, "applications", None, &[], |id, p| {
                Ok(ParserAction::Append(serde_json::json!([
                    id,
                    rel(p.display().to_string())
                ])))
            })
            .unwrap();
            list.sort_by_key(ToString::to_string);
            assert_eq!(Value::from(list), case["list"], "{} list", case["name"]);
            let session = match find_entries(&ctx, "wayland-sessions", None, &[], |id, p| {
                entry_parser_session(&ctx, id, p)
            }) {
                Ok(v) => {
                    let mut ids: Vec<String> = v.into_iter().map(|(id, _)| id).collect();
                    ids.sort();
                    serde_json::json!(ids)
                }
                Err(e) => serde_json::json!({"error": rel(e.to_string())}),
            };
            assert_eq!(session, case["session"], "{} session", case["name"]);
            for b in case["by_ids"].as_array().unwrap() {
                let (id, action) = (b["id"].as_str().unwrap(), b["action"].as_str());
                let got = match find_entries(
                    &ctx,
                    b["subpath"].as_str().unwrap(),
                    None,
                    &[],
                    |eid, p| entry_parser_by_ids(&ctx, eid, p, id, action),
                ) {
                    Ok(v) => match v.first() {
                        Some(e) => {
                            serde_json::json!({"filename": rel(e.filename().display().to_string())})
                        }
                        None => serde_json::json!({"none": true}),
                    },
                    Err(e) => serde_json::json!({"error": sort_err_lines(&rel(e.to_string()))}),
                };
                assert_eq!(got, b["result"], "{} {b}", case["name"]);
            }
        }
    }

    #[test]
    fn non_utf8_file_name_is_skipped() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        let apps = dir.path().join("share/applications");
        fs::create_dir_all(&apps).unwrap();
        fs::write(apps.join(std::ffi::OsStr::from_bytes(b"\xff.desktop")), "").unwrap();
        fs::write(apps.join("ok.desktop"), "").unwrap();
        let share = dir.path().join("share");
        let ctx = Context::from_env(
            |k| match k {
                "XDG_DATA_HOME" => Some(share.clone().into_os_string()),
                "XDG_DATA_DIRS" => Some(OsString::from("/nonexistent")),
                _ => None,
            },
            dir.path().to_owned(),
        );
        let ids = find_entries(&ctx, "applications", None, &[], |id, _| {
            Ok(ParserAction::Append(id.to_owned()))
        })
        .unwrap();
        assert_eq!(ids, ["ok.desktop"]);
    }
    #[test]
    fn branching_symlink_loops_end_d021() {
        let dir = tempfile::tempdir().unwrap();
        let apps = dir.path().join("share/applications");
        fs::create_dir_all(&apps).unwrap();
        fs::write(apps.join("a.desktop"), "").unwrap();
        std::os::unix::fs::symlink(".", apps.join("x")).unwrap();
        std::os::unix::fs::symlink("..", apps.join("y")).unwrap();
        let share = dir.path().join("share");
        let ctx = Context::from_env(
            |k| match k {
                "XDG_DATA_HOME" => Some(share.clone().into_os_string()),
                "XDG_DATA_DIRS" => Some(OsString::from("/nonexistent")),
                _ => None,
            },
            dir.path().to_owned(),
        );
        let ids = find_entries(&ctx, "applications", None, &[], |id, _| {
            Ok(ParserAction::Append(id.to_owned()))
        })
        .unwrap();
        assert_eq!(ids, ["a.desktop"]);
    }
}
