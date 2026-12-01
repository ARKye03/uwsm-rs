//! Environment name sets, filtering, env files and the cleanup list.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::config::BIN_NAME;
use crate::misc::{py_split, py_strip, sane_split};
use crate::output;
use crate::validate::is_sh_varname;

pub type Env = BTreeMap<String, String>;

pub const SESSION_SPECIFIC: [&str; 5] = [
    "XDG_SEAT",
    "XDG_SEAT_PATH",
    "XDG_SESSION_ID",
    "XDG_SESSION_PATH",
    "XDG_VTNR",
];

pub const ALWAYS_UNSET: [&str; 7] = [
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XDG_SEAT",
    "XDG_SEAT_PATH",
    "XDG_SESSION_ID",
    "XDG_SESSION_PATH",
    "XDG_VTNR",
];

// OLDPWD: python has the typo OLDWD (D-005)
const DROP_SH_VARS: [&str; 5] = ["_", "SHELL", "PWD", "OLDWD", "OLDPWD"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Varnames {
    pub always_export: BTreeSet<String>,
    pub never_export: BTreeSet<String>,
    pub always_cleanup: BTreeSet<String>,
    pub never_cleanup: BTreeSet<String>,
}

fn set(names: &[&str], extra: &[&str]) -> BTreeSet<String> {
    names.iter().chain(extra).map(|s| (*s).to_owned()).collect()
}

impl Default for Varnames {
    fn default() -> Self {
        Self {
            always_export: set(
                &[
                    "PATH",
                    "XDG_CURRENT_DESKTOP",
                    "XDG_MENU_PREFIX",
                    "XDG_SESSION_DESKTOP",
                    "XDG_SESSION_CLASS",
                    "XDG_SESSION_TYPE",
                ],
                &[],
            ),
            never_export: set(
                &[
                    "PWD",
                    "LS_COLORS",
                    "INVOCATION_ID",
                    "SHLVL",
                    "SHELL",
                    "TERM",
                    "COLORTERM",
                    "TERM_SESSION_TYPE",
                    "NOTIFY_SOCKET",
                ],
                &SESSION_SPECIFIC,
            ),
            always_cleanup: set(
                &[
                    "DISPLAY",
                    "LANG",
                    "PATH",
                    "WAYLAND_DISPLAY",
                    "XCURSOR_SIZE",
                    "XCURSOR_THEME",
                    "XDG_CURRENT_DESKTOP",
                    "XDG_MENU_PREFIX",
                    "XDG_SESSION_DESKTOP",
                    "XDG_SESSION_CLASS",
                    "XDG_SESSION_TYPE",
                    "NOTIFY_SOCKET",
                ],
                &SESSION_SPECIFIC,
            ),
            never_cleanup: set(
                &["SSH_AGENT_LAUNCHER", "SSH_AUTH_SOCK", "SSH_AGENT_PID"],
                &[],
            ),
        }
    }
}

/// `filter_varnames(str)`: false (with a message) for dropped or illegal names.
#[must_use]
pub fn filter_varname(name: &str) -> bool {
    if DROP_SH_VARS.contains(&name) {
        output::debug(format_args!("Dropped {name} var"));
        false
    } else if !is_sh_varname(name) {
        output::warning(format_args!("Encountered illegal var \"{name}\"."));
        false
    } else {
        true
    }
}

/// `filter_varnames(list)`: order and duplicates kept.
pub fn filter_varnames<S: AsRef<str>>(names: impl IntoIterator<Item = S>) -> Vec<String> {
    names
        .into_iter()
        .filter(|n| filter_varname(n.as_ref()))
        .map(|n| n.as_ref().to_owned())
        .collect()
}

/// `filter_varnames(dict)`.
pub fn filter_env(env: &mut Env) {
    env.retain(|k, _| filter_varname(k));
}

/// Applies `UWSM_<SET>_VARNAMES` additions (plain or `+`) and removals (`-`).
pub fn update_varnames_sets(varnames: &mut Varnames, env: impl Fn(&str) -> Option<String>) {
    let Varnames {
        always_export,
        never_export,
        always_cleanup,
        never_cleanup,
    } = varnames;
    for (name, set) in [
        ("always_export", always_export),
        ("never_export", never_export),
        ("always_cleanup", always_cleanup),
        ("never_cleanup", never_cleanup),
    ] {
        let raw = env(&format!("UWSM_{}_VARNAMES", name.to_uppercase())).unwrap_or_default();
        let tokens = py_split(&raw);
        let add: BTreeSet<&str> = tokens
            .iter()
            .filter(|t| !t.starts_with('-'))
            .map(|t| t.strip_prefix('+').unwrap_or(t))
            .collect();
        let rem: BTreeSet<&str> = tokens.iter().filter_map(|t| t.strip_prefix('-')).collect();
        let add = filter_varnames(add);
        let rem = filter_varnames(rem);

        let new: Vec<&str> = add
            .iter()
            .filter(|v| !set.contains(*v))
            .map(String::as_str)
            .collect();
        if !new.is_empty() {
            output::normal(format_args!("Adding to {name} set: {}", new.join(", ")));
            set.extend(add.iter().cloned());
        }
        let gone: Vec<&str> = rem
            .iter()
            .filter(|v| set.contains(*v))
            .map(String::as_str)
            .collect();
        if !gone.is_empty() {
            output::normal(format_args!(
                "Removing from {name} set: {}",
                gone.join(", ")
            ));
            for v in &rem {
                set.remove(v);
            }
        }
    }
}

/// Filtered process environment. Non-UTF-8 entries are skipped with a warning (D-006).
#[must_use]
pub fn os_env() -> Env {
    env_from_os(std::env::vars_os())
}

fn env_from_os(vars: impl IntoIterator<Item = (OsString, OsString)>) -> Env {
    let mut env = Env::new();
    for (k, v) in vars {
        match (k.to_str(), v.into_string()) {
            (Some(k), Ok(v)) => {
                env.insert(k.to_owned(), v);
            }
            _ => output::warning(format_args!(
                "Skipping var \"{}\" with non-UTF-8 name or value.",
                k.to_string_lossy()
            )),
        }
    }
    filter_env(&mut env);
    env
}

pub const CLEANUP_FILE: &str = "env_cleanup.list";

#[derive(Debug, thiserror::Error)]
pub enum EnvError {
    #[error("\"{}\" does not exist!", .0.display())]
    CleanupMissing(PathBuf),
    #[error("\"{}\" is not a file!", .0.display())]
    CleanupNotFile(PathBuf),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Writes filtered `env` to `runtime_dir/uwsm/filename` as `k=v` joined by `separator`.
/// An env that filters to nothing writes nothing.
///
/// # Errors
/// I/O errors creating the dir or writing the file.
pub fn save_env(
    runtime_dir: &Path,
    filename: &str,
    env: &Env,
    separator: char,
) -> Result<(), EnvError> {
    let mut env = env.clone();
    filter_env(&mut env);
    if env.is_empty() {
        output::debug("nothing to write");
        return Ok(());
    }
    let dir = runtime_dir.join(BIN_NAME);
    let path = dir.join(filename);
    std::fs::create_dir_all(&dir)?;
    // key order, not process-env order (D-009)
    let mut text = env
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(&separator.to_string());
    if separator == '\n' {
        text.push('\n');
    }
    std::fs::write(&path, text)?;
    output::debug(format_args!("written {} {env:?}", path.display()));
    Ok(())
}

/// Reads a `\0`-separated env file. A missing file gives an empty env; a parse error
/// warns and gives the pairs read so far, unfiltered.
///
/// # Errors
/// Deleting the file failed.
pub fn load_env(runtime_dir: &Path, filename: &str, delete: bool) -> Result<Env, EnvError> {
    let path = runtime_dir.join(BIN_NAME).join(filename);
    let mut env = Env::new();
    if !path.is_file() {
        return Ok(env);
    }
    let parsed: Result<(), String> = (|| {
        let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
        let text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
        for item in sane_split(&text, '\0') {
            let (k, v) = item
                .split_once('=')
                .ok_or("not enough values to unpack (expected 2, got 1)")?;
            env.insert(k.to_owned(), v.to_owned());
        }
        Ok(())
    })();
    match parsed {
        Ok(()) => {
            filter_env(&mut env);
            output::debug(format_args!("loaded env {env:?}"));
        }
        Err(err) => output::warning(format_args!(
            "Could not read or parse \"{}\": {err}",
            path.display()
        )),
    }
    if delete {
        std::fs::remove_file(&path)?;
        output::debug(format_args!("removed {}", path.display()));
    }
    Ok(env)
}

/// Adds `names` to `runtime_dir/uwsm/env_cleanup.list`, minus never-cleanup names
/// (and always-cleanup ones when `skip_always_cleanup`), and announces them.
///
/// # Errors
/// `CleanupMissing` when the file is missing and `create` is false, `CleanupNotFile`, I/O errors.
pub fn append_to_cleanup_file(
    runtime_dir: &Path,
    varnames: &mut Varnames,
    env: impl Fn(&str) -> Option<String>,
    names: impl IntoIterator<Item = impl AsRef<str>>,
    skip_always_cleanup: bool,
    create: bool,
) -> Result<(), EnvError> {
    let path = runtime_dir.join(BIN_NAME).join(CLEANUP_FILE);
    update_varnames_sets(varnames, env);
    let mut names: BTreeSet<String> = filter_varnames(names)
        .into_iter()
        .filter(|n| !varnames.never_cleanup.contains(n))
        .collect();
    if skip_always_cleanup {
        names.retain(|n| !varnames.always_cleanup.contains(n));
    }
    if names.is_empty() {
        output::debug("no varnames to write to cleanup file");
        return Ok(());
    }
    let joined = |names: &BTreeSet<String>| {
        names
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    };
    if !path.exists() {
        if !create {
            return Err(EnvError::CleanupMissing(path));
        }
        std::fs::create_dir_all(runtime_dir.join(BIN_NAME))?;
        std::fs::write(&path, joined(&names))?;
    } else if !path.is_file() {
        return Err(EnvError::CleanupNotFile(path));
    } else {
        let text = std::fs::read_to_string(&path)?;
        let current: BTreeSet<&str> = text
            .split(['\n', '\r'])
            .map(py_strip)
            .filter(|l| !l.is_empty())
            .collect();
        for n in filter_varnames(current) {
            names.remove(&n);
        }
        if names.is_empty() {
            output::debug("no new varnames to append to cleanup file");
            return Ok(());
        }
        let mut f = std::fs::OpenOptions::new().append(true).open(&path)?;
        f.write_all(joined(&names).as_bytes())?;
    }
    output::normal(format!(
        "Marking variables for later cleanup from systemd user manager on stop:\n  {}",
        names
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n  ")
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::capture;
    use serde_json::Value;
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    fn fixture() -> Value {
        serde_json::from_str(include_str!("../tests/parity/fixtures/env.json")).unwrap()
    }

    fn strs(v: &Value) -> Vec<String> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|s| s.as_str().unwrap().to_owned())
            .collect()
    }

    fn sets(v: &Varnames) -> [Vec<String>; 4] {
        [
            &v.always_export,
            &v.never_export,
            &v.always_cleanup,
            &v.never_cleanup,
        ]
        .map(|s| s.iter().cloned().collect())
    }

    fn want_sets(case: &Value) -> [Vec<String>; 4] {
        [
            "always_export",
            "never_export",
            "always_cleanup",
            "never_cleanup",
        ]
        .map(|k| strs(&case["sets"][k]))
    }

    #[test]
    fn varnames_default_matches_python() {
        let f = fixture();
        assert_eq!(sets(&Varnames::default()), want_sets(&f["update"][0]));
    }

    #[test]
    fn filter_fixtures_match() {
        for case in fixture()["filter"].as_array().unwrap() {
            let input = strs(&case["input"]);
            let ((list, dict), c) = capture(|| {
                let list = filter_varnames(&input);
                let mut env: Env = input.iter().map(|k| (k.clone(), "v".to_owned())).collect();
                filter_env(&mut env);
                (list, env.into_keys().collect::<Vec<_>>())
            });
            assert_eq!(list, strs(&case["list"]), "{case}");
            assert_eq!(dict, strs(&case["dict"]), "{case}");
            assert_eq!(c.stdout, case["stdout"].as_str().unwrap(), "{case}");
        }
    }

    #[test]
    fn update_fixtures_match() {
        for case in fixture()["update"].as_array().unwrap() {
            let mut v = Varnames::default();
            let ((), c) = capture(|| {
                for env in case["calls"].as_array().unwrap() {
                    update_varnames_sets(&mut v, |k| {
                        env.get(k).map(|s| s.as_str().unwrap().to_owned())
                    });
                }
            });
            assert_eq!(sets(&v), want_sets(case), "{case}");
            assert_eq!(c.stdout, case["stdout"].as_str().unwrap(), "{case}");
        }
    }

    #[test]
    fn env_from_os_skips_non_utf8_d006() {
        let vars = vec![
            (OsString::from("A"), OsString::from("1")),
            (OsString::from("B"), OsString::from_vec(b"caf\xe9".to_vec())),
            (OsString::from_vec(vec![0xff]), OsString::from("x")),
        ];
        let (env, c) = capture(|| env_from_os(vars));
        assert_eq!(env, Env::from([("A".to_owned(), "1".to_owned())]));
        assert_eq!(c.stdout.matches("Skipping var").count(), 2, "{}", c.stdout);
    }

    fn runtime() -> (tempfile::TempDir, String) {
        let d = tempfile::tempdir().unwrap();
        let s = d.path().to_str().unwrap().to_owned();
        (d, s)
    }

    fn env_of(v: &Value) -> Env {
        v.as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_owned()))
            .collect()
    }

    #[test]
    fn save_fixtures_match() {
        for case in fixture()["save"].as_array().unwrap() {
            let (d, root) = runtime();
            let file = d.path().join("uwsm/env_test");
            if let Some(init) = case["initial"].as_str() {
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(&file, init).unwrap();
            }
            let sep = case["separator"].as_str().unwrap().chars().next().unwrap();
            let (r, c) = capture(|| save_env(d.path(), "env_test", &env_of(&case["env"]), sep));
            r.unwrap();
            let got = std::fs::read_to_string(&file).ok();
            assert_eq!(got.as_deref(), case["file"].as_str(), "{case}");
            assert_eq!(
                c.stdout.replace(&root, "$RUNTIME"),
                case["stdout"].as_str().unwrap(),
                "{case}"
            );
        }
    }

    #[test]
    fn load_fixtures_match() {
        for case in fixture()["load"].as_array().unwrap() {
            let (d, root) = runtime();
            let file = d.path().join("uwsm/env_test");
            if let Some(content) = case["content"].as_str() {
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(&file, content).unwrap();
            }
            let delete = case["delete"].as_bool().unwrap();
            let (r, c) = capture(|| load_env(d.path(), "env_test", delete));
            assert_eq!(r.unwrap(), env_of(&case["env"]), "{case}");
            assert_eq!(
                c.stdout.replace(&root, "$RUNTIME"),
                case["stdout"].as_str().unwrap(),
                "{case}"
            );
            assert_eq!(
                file.exists(),
                case["exists_after"].as_bool().unwrap(),
                "{case}"
            );
        }
    }

    #[test]
    fn append_fixtures_match() {
        for case in fixture()["append"].as_array().unwrap() {
            let (d, root) = runtime();
            let file = d.path().join("uwsm").join(CLEANUP_FILE);
            match case["initial"].as_str() {
                Some("<DIR>") => std::fs::create_dir_all(&file).unwrap(),
                Some(init) => {
                    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                    std::fs::write(&file, init).unwrap();
                }
                None => {}
            }
            let env = env_of(&case["env"]);
            let names = strs(&case["names"]);
            let mut v = Varnames::default();
            let (r, c) = capture(|| {
                append_to_cleanup_file(
                    d.path(),
                    &mut v,
                    |k| env.get(k).cloned(),
                    &names,
                    case["skip"].as_bool().unwrap(),
                    case["create"].as_bool().unwrap(),
                )
            });
            let err = r.err().map(|e| e.to_string().replace(&root, "$RUNTIME"));
            assert_eq!(err.as_deref(), case["error"].as_str(), "{case}");
            let final_ = if file.is_dir() {
                Some("<DIR>".to_owned())
            } else {
                std::fs::read_to_string(&file).ok()
            };
            assert_eq!(final_.as_deref(), case["final"].as_str(), "{case}");
            assert_eq!(
                c.stdout.replace(&root, "$RUNTIME"),
                case["stdout"].as_str().unwrap(),
                "{case}"
            );
        }
    }

    #[test]
    fn load_env_non_utf8_warns_and_returns_empty() {
        let (d, _) = runtime();
        std::fs::create_dir_all(d.path().join("uwsm")).unwrap();
        std::fs::write(d.path().join("uwsm/env_test"), b"A=\xff").unwrap();
        let (r, c) = capture(|| load_env(d.path(), "env_test", false));
        assert!(r.unwrap().is_empty());
        assert!(
            c.stdout.starts_with(r#"Could not read or parse ""#),
            "{}",
            c.stdout
        );
    }

    #[test]
    fn missing_cleanup_file_is_cleanup_missing() {
        let (d, _) = runtime();
        let mut v = Varnames::default();
        let r = append_to_cleanup_file(d.path(), &mut v, |_| None, ["A"], false, false);
        assert!(matches!(r, Err(EnvError::CleanupMissing(_))));
    }
}
