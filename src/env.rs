//! Environment name sets, filtering, env files and the cleanup list.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;

use crate::misc::py_split;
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
}
