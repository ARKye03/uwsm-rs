//! `aux cleanup-env`: remove session variables from the activation environment.

use std::collections::BTreeSet;
use std::fs;

use super::login::Logind;
use super::{Deps, Host, Outcome, RealHost};
use crate::config::BIN_NAME;
use crate::dbus::{DbusInteractions, Level, SystemdManager};
use crate::env::{CLEANUP_FILE, Env, Varnames, load_env, update_varnames_sets};
use crate::misc::py_strip;
use crate::output;
use crate::units::{is_active, set_systemd_vars, unset_systemd_vars};

/// python `cleanup_env` (main.py:2904-2973).
///
/// # Errors
/// D-Bus and file failures.
pub fn cleanup_env<B: SystemdManager + Logind, H: Host>(
    deps: &Deps<'_, B, H>,
    varnames: &mut Varnames,
) -> anyhow::Result<()> {
    update_varnames_sets(varnames, deps.env);
    output::normal("Cleaning up...");
    let dir = deps.runtime_dir()?.join(BIN_NAME);
    let cleanup_file = dir.join(CLEANUP_FILE);
    let mut names: BTreeSet<String> = BTreeSet::new();
    if cleanup_file.is_file() {
        output::normal("Found environment cleanup file \"env_cleanup.list\".");
        let text = fs::read_to_string(&cleanup_file)?;
        names.extend(
            text.replace("\r\n", "\n")
                .replace('\r', "\n")
                .split('\n')
                .map(py_strip)
                .filter(|l| !l.is_empty())
                .map(str::to_owned),
        );
    } else {
        output::warning(format_args!(
            "Environment cleanup file \"{}\" not found.",
            cleanup_file.display()
        ));
    }
    let systemd_varnames: BTreeSet<String> = deps.session.get_systemd_vars()?.into_keys().collect();
    let env_pre_file = dir.join("env_pre");
    let env_pre: Env = if env_pre_file.is_file() {
        output::normal("Found initial systemd state file \"env_pre\".");
        load_env(deps.runtime_dir()?, "env_pre", false)?
    } else {
        Env::new()
    };
    let cleanup: BTreeSet<String> = names
        .union(&varnames.always_cleanup)
        .filter(|n| {
            !varnames.never_cleanup.contains(*n)
                && systemd_varnames.contains(*n)
                && !env_pre.contains_key(*n)
        })
        .cloned()
        .collect();
    if !cleanup.is_empty() {
        unset_systemd_vars(deps.session, &cleanup)?;
    }
    if !env_pre.is_empty() {
        output::normal("Restoring initial systemd vars.");
        set_systemd_vars(deps.session, &env_pre, false, false)?;
    }
    for name in [CLEANUP_FILE, "env_pre", "env_session.conf"] {
        let p = dir.join(name);
        if fs::symlink_metadata(&p).is_err() {
            continue;
        }
        fs::remove_file(&p)?;
        output::ok(format_args!("Removed \"{name}\"."));
    }
    Ok(())
}

/// `aux cleanup-env` core.
///
/// # Errors
/// `is_active` failures (python lets them escape).
pub fn run_with<B: SystemdManager + Logind, H: Host>(
    deps: &Deps<'_, B, H>,
) -> anyhow::Result<Outcome> {
    if is_active(deps.session, "compositor-only", false, true)? {
        output::error("A compositor is running, will not cleanup environment!");
        return Ok(Outcome::Exit(1));
    }
    Ok(match cleanup_env(deps, &mut Varnames::default()) {
        Ok(()) => Outcome::Exit(0),
        Err(e) => {
            output::error(e);
            Outcome::Exit(1)
        }
    })
}

/// Real `aux cleanup-env`.
///
/// # Errors
/// `is_active` failures.
pub fn run() -> anyhow::Result<u8> {
    let session = DbusInteractions::new(Level::Session);
    let system = DbusInteractions::new(Level::System);
    let runtime = crate::xdg::runtime_dir().ok();
    let env = |k: &str| std::env::var(k).ok();
    let deps = Deps {
        session: &session,
        system: &system,
        host: &RealHost,
        runtime_dir: runtime.as_deref(),
        dirs: crate::xdg::base_dirs(),
        env: &env,
    };
    match run_with(&deps)? {
        Outcome::Exit(n) => Ok(n),
        Outcome::Exec(_) => Ok(1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::aux_guard;
    use crate::cmd::testutil::{MainCase, session_fixture};

    #[test]
    fn cleanup_fixtures_match() {
        let mut bad = Vec::new();
        for case in session_fixture()["cleanup"].as_array().unwrap() {
            let mc = MainCase::new(case);
            bad.extend(mc.check(case, |deps| {
                if let Some(code) = aux_guard(deps.env, 4243) {
                    return Ok(Outcome::Exit(code));
                }
                run_with(deps)
            }));
        }
        assert!(bad.is_empty(), "mismatches:\n{}", bad.join("\n"));
    }
}
