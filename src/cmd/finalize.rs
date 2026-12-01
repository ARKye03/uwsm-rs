//! `finalize`: export the compositor's variables and declare its unit ready.

use std::collections::BTreeSet;
use std::ffi::OsString;

use anyhow::bail;

use super::login::Logind;
use super::{Deps, Host, Outcome, RealHost};
use super::{ExecSpec, exec};
use crate::dbus::{DbusInteractions, Level, SystemdManager};
use crate::env::{Env, EnvError, Varnames, append_to_cleanup_file, filter_varname};
use crate::misc::py_split;
use crate::output;
use crate::units::{extract_wm_id, get_active_wm_unit, set_systemd_vars};

fn notify(args: &[&str]) -> Outcome {
    Outcome::Exec(ExecSpec {
        argv: std::iter::once("systemd-notify")
            .chain(args.iter().copied())
            .map(OsString::from)
            .collect(),
        ..ExecSpec::default()
    })
}

/// python `finalize` (main.py:2405-2497).
///
/// # Errors
/// No `WAYLAND_DISPLAY`, D-Bus and cleanup-file failures.
pub fn finalize<B: SystemdManager + Logind, H: Host>(
    deps: &Deps<'_, B, H>,
    names: &[String],
) -> anyhow::Result<Outcome> {
    output::debug(format_args!("additional_vars {names:?}"));
    if (deps.env)("WAYLAND_DISPLAY").is_none_or(|v| v.is_empty()) {
        bail!(
            "WAYLAND_DISPLAY is not defined or empty. Are we being run by a wayland compositor or not?"
        );
    }
    let distinct: BTreeSet<&String> = names.iter().collect();
    let mut export = Env::new();
    let mut export_names: Vec<String> = Vec::new();
    for var in ["WAYLAND_DISPLAY", "DISPLAY"]
        .into_iter()
        .chain(distinct.iter().map(|s| s.as_str()))
    {
        let (name, value) = if let Some((name, value)) = var.split_once('=') {
            if !filter_varname(name) {
                continue;
            }
            if name == "WAYLAND_DISPLAY" || name == "DISPLAY" {
                output::warning(format_args!(
                    "Refusing to override {name}, will take from environment"
                ));
                continue;
            }
            (name, Some(value.to_owned()))
        } else {
            if !filter_varname(var) {
                continue;
            }
            (var, (deps.env)(var))
        };
        if let Some(v) = value
            && !export_names.iter().any(|n| n == name)
        {
            export.insert(name.to_owned(), v);
            export_names.push(name.to_owned());
        }
    }
    let wm_unit = get_active_wm_unit(deps.session, true, true)?;
    let wm_id = extract_wm_id(&wm_unit);
    let activating_id = extract_wm_id(&get_active_wm_unit(deps.session, false, true)?);
    if wm_id.is_empty() {
        output::error(
            "Finalization: Could not get ID of active or activating Wayland session. If it is in activating state, it will time out in 30 seconds (by default).",
        );
        return Ok(Outcome::Exit(1));
    }
    if !activating_id.is_empty() && activating_id != wm_id {
        output::error(format_args!(
            "Finalization: Unit conflict, active: \"{wm_id}\", but another is activating: \"{activating_id}\"!"
        ));
        return Ok(Outcome::Exit(1));
    }
    match append_to_cleanup_file(
        deps.runtime_dir()?,
        &mut Varnames::default(),
        deps.env,
        &export_names,
        false,
        false,
    ) {
        Ok(()) => {}
        Err(e @ EnvError::CleanupMissing(_)) => {
            output::error(format_args!("{e} Assuming env preloader failed."));
            return Ok(Outcome::Exit(1));
        }
        Err(e) => return Err(e.into()),
    }
    set_systemd_vars(deps.session, &export, false, true)?;
    if !activating_id.is_empty() {
        output::normal(format_args!(
            "Declaring unit for {wm_id} ready and restricting notification access."
        ));
        return Ok(notify(&["READY=1", "NOTIFYACCESS=exec"]));
    }
    let access = deps
        .session
        .get_unit_property(&wm_unit, "NotifyAccess", true)?;
    if String::try_from(access).is_ok_and(|a| a == "all") {
        output::normal(format_args!(
            "Unit for {wm_id} is already active, restricting notification access."
        ));
        return Ok(notify(&["NOTIFYACCESS=exec"]));
    }
    output::normal(format_args!(
        "Unit for {wm_id} is already active, notification access is restricted."
    ));
    Ok(Outcome::Exit(0))
}

/// `finalize` core; errors notify and give exit 1 (D-033).
pub fn run_with<B: SystemdManager + Logind, H: Host>(
    deps: &Deps<'_, B, H>,
    env_names: &[String],
) -> Outcome {
    let mut names = env_names.to_vec();
    names.extend(
        py_split(&(deps.env)("UWSM_FINALIZE_VARNAMES").unwrap_or_default())
            .into_iter()
            .map(str::to_owned),
    );
    finalize(deps, &names).unwrap_or_else(|e| {
        output::error_notify(e);
        Outcome::Exit(1)
    })
}

/// Real `finalize`.
///
/// # Errors
/// Never.
pub fn run(env_names: &[String]) -> anyhow::Result<u8> {
    output::set_prefix(true);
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
    Ok(match run_with(&deps, env_names) {
        Outcome::Exit(n) => n,
        Outcome::Exec(spec) => {
            output::error_notify(exec(&spec));
            1
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Command, parse_args};
    use crate::cmd::testutil::{MainCase, session_fixture};

    fn run_case(case: &serde_json::Value) -> Vec<String> {
        let mc = MainCase::new(case);
        mc.check(case, |deps| {
            let parsed = parse_args(mc.argv.clone(), deps.env)?;
            let Command::Finalize { env_names } = parsed.cli.command else {
                unreachable!()
            };
            Ok(run_with(deps, &env_names))
        })
    }

    #[test]
    fn finalize_fixtures_match() {
        let bad: Vec<String> = session_fixture()["finalize"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(run_case)
            .collect();
        assert!(bad.is_empty(), "mismatches:\n{}", bad.join("\n"));
    }

    #[test]
    fn finalize_error_exits_1_d033() {
        let case = session_fixture()["finalize"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "no_wayland_display")
            .unwrap();
        assert_eq!(case["notify"].as_array().unwrap().len(), 1);
        let bad = run_case(case);
        assert!(bad.is_empty(), "{bad:?}");
    }
}
