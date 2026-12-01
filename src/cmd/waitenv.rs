//! `aux waitenv`: wait for variables in the systemd activation environment.

use std::collections::BTreeSet;
use std::time::Duration;

use anyhow::anyhow;

use super::login::Logind;
use super::{Deps, Host, Outcome, RealHost};
use crate::dbus::{DbusInteractions, Level, SystemdManager};
use crate::env::filter_varnames;
use crate::misc::{py_float, py_split};
use crate::output;
use crate::units::get_waitenv_timeout;

fn joined(set: &BTreeSet<String>) -> String {
    set.iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Waits until `varnames` are in the activation environment.
///
/// # Errors
/// Timeout, D-Bus failures.
pub fn waitenv(
    bus: &impl SystemdManager,
    host: &impl Host,
    varnames: &[String],
    timeout: Option<u64>,
    env: &dyn Fn(&str) -> Option<String>,
) -> anyhow::Result<()> {
    let timeout = timeout.unwrap_or_else(|| get_waitenv_timeout(env));
    let varnames = filter_varnames(varnames);
    let set: BTreeSet<String> = varnames.iter().cloned().collect();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let start = host.monotonic();
    let mut warned = false;
    for attempt in 1..=timeout.saturating_mul(2) {
        let present: BTreeSet<String> = bus.get_systemd_vars()?.into_keys().collect();
        if set.is_subset(&present) {
            if attempt == 1 {
                output::ok(format_args!(
                    "All expected variables appeared in activation environment:\n  {}",
                    varnames.join(", ")
                ));
            } else {
                output::ok("All expected variables appeared in activation environment.");
            }
            return Ok(());
        }
        let appeared: BTreeSet<String> = set
            .intersection(&present)
            .filter(|v| !seen.contains(*v))
            .cloned()
            .collect();
        if !appeared.is_empty() {
            seen.extend(appeared.iter().cloned());
            let still: BTreeSet<String> = set.difference(&seen).cloned().collect();
            output::normal(format_args!(
                "Expected variables appeared in activation environment:\n  {}\nStill expecting:\n  {}",
                joined(&appeared),
                joined(&still)
            ));
        } else if attempt == 1 {
            output::normal(format_args!(
                "Expecting variables to appear in activation environment:\n  {}",
                joined(&set)
            ));
        } else if !warned && attempt * 5 >= timeout * 8 {
            // attempt * 0.5 / timeout >= 0.8
            warned = true;
            output::warning(format_args!(
                "Still waiting for variables in activation environment, nearing timeout:\n  {}",
                joined(&set)
            ));
        }
        if host.monotonic().saturating_sub(start) > Duration::from_secs(timeout) {
            break;
        }
        bus.sleep(Duration::from_millis(500));
    }
    bus.sleep(Duration::from_secs(3));
    let missing: BTreeSet<String> = set.difference(&seen).cloned().collect();
    Err(anyhow!(
        "Timed out waiting for variables in activation environment:\n  {}",
        joined(&missing)
    ))
}

/// `TimeoutStartUSec` of `unit` in seconds.
pub fn unit_timeout(bus: &impl SystemdManager, unit: &str) -> Option<u64> {
    match bus.get_unit_property(unit, "TimeoutStartUSec", true) {
        Ok(v) => {
            let usec = v
                .try_clone()
                .ok()
                .and_then(|c| u64::try_from(c).ok())
                .or_else(|| u32::try_from(v).ok().map(u64::from));
            output::debug(format_args!("{unit} TimeoutStartUSec {usec:?}"));
            usec.map(|u| u / 1_000_000)
        }
        Err(e) => {
            output::debug(e);
            None
        }
    }
}

/// `UWSM_WAIT_VARNAMES_SETTLETIME` or 0.2.
pub fn settle_time(env: &dyn Fn(&str) -> Option<String>, autoready: bool) -> f64 {
    let raw = env("UWSM_WAIT_VARNAMES_SETTLETIME").unwrap_or_else(|| "0.2".to_owned());
    py_float(&raw).unwrap_or_else(|| {
        let prefix = if autoready { "Autoready: " } else { "" };
        output::warning(format_args!(
            "{prefix}\"UWSM_WAIT_VARNAMES_SETTLETIME\" contains invalid value \"{raw}\", using \"0.2\""
        ));
        0.2
    })
}

/// `aux waitenv` core.
///
/// # Errors
/// Never; failures are printed and give exit 1.
pub fn run_with<B: SystemdManager + Logind, H: Host>(
    deps: &Deps<'_, B, H>,
    env_names: &[String],
) -> anyhow::Result<Outcome> {
    let inner = || -> anyhow::Result<()> {
        // the unit's start timeout is read as intended (D-028)
        let timeout = unit_timeout(deps.session, "wayland-session-waitenv.service");
        let mut names = vec!["WAYLAND_DISPLAY".to_owned()];
        names.extend(env_names.iter().cloned());
        names.extend(
            py_split(&(deps.env)("UWSM_WAIT_VARNAMES").unwrap_or_default())
                .into_iter()
                .map(str::to_owned),
        );
        waitenv(deps.session, deps.host, &names, timeout, deps.env)?;
        let s = settle_time(deps.env, false);
        let d = Duration::try_from_secs_f64(s)
            .map_err(|_| anyhow!("sleep length must be non-negative"))?;
        deps.session.sleep(d);
        Ok(())
    };
    Ok(match inner() {
        Ok(()) => Outcome::Exit(0),
        Err(e) => {
            output::error(e);
            Outcome::Exit(1)
        }
    })
}

/// Real `aux waitenv`.
///
/// # Errors
/// Only from setup.
pub fn run(env_names: &[String]) -> anyhow::Result<u8> {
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
    match run_with(&deps, env_names)? {
        Outcome::Exit(n) => Ok(n),
        Outcome::Exec(_) => Ok(1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{AuxCommand, Command, parse_args};
    use crate::cmd::aux_guard;
    use crate::cmd::testutil::{MainCase, session_fixture};

    fn run_case(case: &serde_json::Value) -> Vec<String> {
        let mc = MainCase::new(case);
        mc.check(case, |deps| {
            if let Some(code) = aux_guard(deps.env, 4243) {
                return Ok(Outcome::Exit(code));
            }
            let parsed = parse_args(mc.argv.clone(), deps.env)?;
            let Command::Aux(AuxCommand::Waitenv { env_names }) = parsed.cli.command else {
                unreachable!()
            };
            run_with(deps, &env_names)
        })
    }

    #[test]
    fn waitenv_fixtures_match() {
        let bad: Vec<String> = session_fixture()["waitenv"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(run_case)
            .collect();
        assert!(bad.is_empty(), "mismatches:\n{}", bad.join("\n"));
    }

    #[test]
    fn waitenv_unit_timeout_used_d028() {
        let case = session_fixture()["waitenv"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "unit_timeout")
            .unwrap();
        let bad = run_case(case);
        assert!(bad.is_empty(), "mismatches:\n{}", bad.join("\n"));
    }
}
