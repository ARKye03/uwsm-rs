//! Main argument of `app`/`start`: entry ID (with action), entry path or executable.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::PathBuf;

use std::os::unix::ffi::OsStrExt;

use rustix::fs::{Access, access};

use super::{Context, EntryError};
use crate::misc::{py_expanduser, py_normpath, py_relpath};
use crate::output;
use crate::validate::{is_action_id, is_entry_id};
use crate::xdg::which_in;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MainArg {
    pub entry_id: Option<String>,
    pub entry_action: Option<String>,
    pub executable: Option<OsString>,
    pub path: Option<PathBuf>,
}

impl fmt::Display for MainArg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut parts = Vec::new();
        if let Some(v) = &self.entry_id {
            parts.push(format!("entry_id={v}"));
        }
        if let Some(v) = &self.entry_action {
            parts.push(format!("entry_action={v}"));
        }
        if let Some(v) = &self.executable {
            parts.push(format!("executable={}", v.to_string_lossy()));
        }
        if let Some(v) = &self.path {
            parts.push(format!("path={}", v.display()));
        }
        write!(f, "MainArg({})", parts.join(", "))
    }
}

impl MainArg {
    /// Evaluates the main argument: entry ID (with action), entry path, or executable.
    ///
    /// # Errors
    /// Invalid action or entry ID.
    pub fn parse(ctx: &Context, arg: Option<&OsStr>) -> Result<Self, EntryError> {
        let mut out = Self::default();
        let Some(arg) = arg else {
            return Ok(out);
        };
        let b = arg.as_bytes();
        let marker = b".desktop:";
        let split = b.windows(marker.len()).position(|w| w == marker);
        if !(b.ends_with(b".desktop") || split.is_some()) {
            out.executable = Some(arg.to_owned());
            if b.contains(&b'/') {
                out.path = Some(PathBuf::from(py_normpath(&py_expanduser(arg, &ctx.home))));
            }
            return Ok(out);
        }
        // non-UTF-8 IDs are read lossily (D-015)
        let raw: Vec<u8> = match split {
            Some(i) => {
                let action = String::from_utf8_lossy(&b[i + marker.len()..]).into_owned();
                if !action.is_empty() {
                    if !is_action_id(&action) {
                        return Err(EntryError::InvalidAction(action));
                    }
                    out.entry_action = Some(action);
                }
                [&b[..i], b".desktop"].concat()
            }
            None => b.to_vec(),
        };
        // the path keeps its bytes, only the ID is lossy (D-015)
        let raw = OsStr::from_bytes(&raw);
        let mut id = raw.to_string_lossy().into_owned();
        if raw.as_bytes().contains(&b'/') {
            let path = py_normpath(&py_expanduser(raw, &ctx.home));
            let base = raw
                .as_bytes()
                .rsplit(|&c| c == b'/')
                .next()
                .unwrap_or_default();
            id = String::from_utf8_lossy(base).into_owned();
            for dir in ctx.dirs.load_data_paths("applications") {
                let rel = py_relpath(&path, dir.as_os_str(), &ctx.cwd);
                if !rel.as_bytes().starts_with(b"../") {
                    id = rel.to_string_lossy().replace('/', "-");
                    break;
                }
            }
            out.path = Some(PathBuf::from(path));
        }
        if !is_entry_id(&id) {
            if out.path.is_none() && ctx.cwd.join(&id).is_file() {
                out.path = Some(PathBuf::from(format!("./{id}")));
            } else if out.path.is_none() {
                return Err(EntryError::InvalidEntryId(id));
            }
            output::warning_notify(format_args!("Invalid Desktop Entry ID \"{id}\""));
        }
        out.entry_id = Some(id);
        Ok(out)
    }

    /// The executable is found in `ctx.path`.
    ///
    /// # Errors
    /// No executable, or not found.
    pub fn check_exec(&self, ctx: &Context) -> Result<(), EntryError> {
        let Some(exe) = &self.executable else {
            return Err(EntryError::NotExecutable(self.to_string()));
        };
        let exe_path = if exe.as_bytes().contains(&b'/') {
            ctx.cwd.join(exe).into_os_string()
        } else {
            exe.clone()
        };
        if which_in(&exe_path, ctx.path.as_deref()).is_none() {
            return Err(EntryError::ExecNotFound(exe.to_string_lossy().into_owned()));
        }
        Ok(())
    }

    /// The path is a readable file (and executable for an executable); relative to `ctx.cwd`.
    ///
    /// # Errors
    /// No path, missing, unreadable or not executable.
    pub fn check_path(&self, ctx: &Context) -> Result<(), EntryError> {
        let Some(path) = &self.path else {
            return Err(EntryError::NotAPath(self.to_string()));
        };
        let shown = path.display().to_string();
        let full = ctx.cwd.join(path);
        if !full.is_file() {
            return Err(EntryError::PathMissing(shown));
        }
        if access(&full, Access::READ_OK).is_err() {
            return Err(EntryError::PathNotReadable(shown));
        }
        if self.executable.is_some() && access(&full, Access::EXEC_OK).is_err() {
            return Err(EntryError::PathNotExecutable(shown));
        }
        output::debug(format_args!("Path {shown} OK"));
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::entry::testutil::{build_tree, fixture, sub_root};
    use crate::output::capture;
    use serde_json::Value;

    pub(crate) fn ctx_for(root: &std::path::Path, extra: &[(&str, &str)]) -> Context {
        let env = &fixture()["ctx_env"];
        Context::from_env(
            |k| {
                extra
                    .iter()
                    .find(|(ek, _)| *ek == k)
                    .map(|(_, v)| OsString::from(*v))
                    .or_else(|| {
                        env.get(k)
                            .map(|v| OsString::from(sub_root(v.as_str().unwrap(), root)))
                    })
            },
            root.join("cwd"),
        )
    }

    #[test]
    fn mainarg_fixtures_match() {
        let f = fixture();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        build_tree(root, &f["corpus"]);
        let ctx = ctx_for(root, &[]);
        let rs = root.to_str().unwrap();
        let rel = |s: String| s.replace(rs, "$ROOT");
        for case in f["mainarg"].as_array().unwrap() {
            let arg = case["arg"]
                .as_str()
                .map(|a| OsString::from(sub_root(a, root)));
            let (got, c) = capture(|| {
                let mut got = serde_json::Map::new();
                match MainArg::parse(&ctx, arg.as_deref()) {
                    Ok(m) => {
                        got.insert("result".into(), serde_json::json!({
                            "entry_id": m.entry_id,
                            "entry_action": m.entry_action,
                            "executable": m.executable.as_ref().map(|e| rel(e.to_string_lossy().into_owned())),
                            "path": m.path.as_ref().map(|p| rel(p.display().to_string())),
                            "str": rel(m.to_string()),
                        }));
                        let ok = |r: Result<(), EntryError>| match r {
                            Ok(()) => "ok".to_owned(),
                            Err(e) => rel(e.to_string()),
                        };
                        got.insert("check_path".into(), Value::from(ok(m.check_path(&ctx))));
                        got.insert("check_exec".into(), Value::from(ok(m.check_exec(&ctx))));
                    }
                    Err(e) => {
                        got.insert(
                            "result".into(),
                            serde_json::json!({"error": rel(e.to_string())}),
                        );
                    }
                }
                got
            });
            for k in ["result", "check_path", "check_exec"] {
                assert_eq!(got.get(k), case.get(k), "{k} {case}");
            }
            assert_eq!(rel(c.stdout), case["stdout"].as_str().unwrap(), "{case}");
            let notes: Vec<String> = c.notify.into_iter().map(|n| rel(n.body)).collect();
            let want: Vec<String> = case["notify"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().to_owned())
                .collect();
            assert_eq!(notes, want, "{case}");
        }
    }
    #[test]
    fn non_utf8_dir_in_entry_path_is_kept_d015() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join(OsStr::from_bytes(b"caf\xe9"));
        std::fs::create_dir_all(&sub).unwrap();
        let path = sub.join("foo.desktop");
        std::fs::write(&path, "").unwrap();
        let ctx = ctx_for(dir.path(), &[]);
        let m = MainArg::parse(&ctx, Some(path.as_os_str())).unwrap();
        assert_eq!(m.path.as_deref(), Some(path.as_path()));
        assert_eq!(m.entry_id.as_deref(), Some("foo.desktop"));
        m.check_path(&ctx).unwrap();
    }
}
