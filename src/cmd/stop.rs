//! `stop`: stop the compositor unit and optionally remove generated units.

use std::time::Duration;

use crate::cli::{RemoveUnits, StopArgs};
use crate::dbus::{DbusInteractions, Level, SystemdManager};
use crate::output;
use crate::units::UnitsState;

use super::Outcome;

/// Stops the running compositor unit. Returns whether one was running.
///
/// # Errors
/// D-Bus failures.
pub fn stop_wm(
    bus: &impl SystemdManager,
    dry_run: bool,
    env: &dyn Fn(&str) -> Option<String>,
) -> anyhow::Result<bool> {
    output::normal("Stopping compositor...");
    let units: Vec<String> = bus
        .list_units_by_patterns(&["active", "activating"], &["wayland-wm@*.service"])?
        .into_iter()
        .map(|u| u.name)
        .collect();
    let Some(first) = units.first() else {
        output::ok("Compositor is not running.");
        return Ok(false);
    };
    if units.len() > 1 {
        output::warning(format_args!(
            "Multiple compositor units found: {}!",
            units.join(", ")
        ));
    }
    if dry_run {
        output::normal(format_args!("Will stop compositor {first}."));
        return Ok(true);
    }
    output::normal(format_args!("Found running compositor {first}."));
    let mut mode = env("UWSM_STOP_JOB_MODE").unwrap_or_else(|| "replace".to_owned());
    if !matches!(mode.as_str(), "fail" | "replace" | "replace-irreversibly") {
        output::warning(format_args!(
            "Expected fail|replace|replace-irreversibly from UWSM_STOP_JOB_MODE, got \"{mode}\", ignored and set to \"replace\"."
        ));
        "replace".clone_into(&mut mode);
    }
    let job = bus.stop_unit(first, &mode)?;
    while bus.list_systemd_jobs()?.iter().any(|j| j.path == job) {
        bus.sleep(Duration::from_millis(100));
    }
    output::ok("Sent stop job.");
    Ok(true)
}

/// `stop` core.
///
/// # Errors
/// Unit removal failures (python lets them escape).
pub fn run_with(
    bus: &impl SystemdManager,
    units: &mut UnitsState,
    args: &StopArgs,
    env: &dyn Fn(&str) -> Option<String>,
) -> anyhow::Result<Outcome> {
    let rc = match stop_wm(bus, args.dry_run, env) {
        Ok(_) => 0,
        Err(e) => {
            output::error(e);
            1
        }
    };
    let only: Option<Vec<&str>> = match &args.remove_units {
        RemoveUnits::No => return Ok(Outcome::Exit(rc)),
        RemoveUnits::All => None,
        RemoveUnits::Only(s) => Some(s.split(',').collect()),
    };
    units.remove_units(only.as_deref(), args.unit_rung)?;
    if units.changed {
        if let Err(e) = units.reload_systemd(bus) {
            output::warning(e);
        }
    } else {
        output::normal("Units unchanged.");
    }
    Ok(Outcome::Exit(rc))
}

/// Real `stop`.
///
/// # Errors
/// Unit removal failures.
pub fn run(args: &StopArgs) -> anyhow::Result<u8> {
    output::set_log(!args.dry_run);
    let bus = DbusInteractions::new(Level::Session);
    let env = |k: &str| std::env::var(k).ok();
    let mut units = UnitsState::new(args.dry_run);
    match run_with(&bus, &mut units, args, &env)? {
        Outcome::Exit(n) => Ok(n),
        Outcome::Exec(_) => Ok(1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Command, parse_args};
    use crate::cmd::testutil::{MainCase, session_fixture};

    #[test]
    fn stop_fixtures_match() {
        let mut bad = Vec::new();
        for case in session_fixture()["stop"].as_array().unwrap() {
            let mc = MainCase::new(case);
            bad.extend(mc.check(case, |deps| {
                let parsed = parse_args(mc.argv.clone(), deps.env)?;
                let Command::Stop(args) = parsed.cli.command else {
                    unreachable!()
                };
                let mut units = UnitsState::with_dirs(
                    args.dry_run,
                    Some(mc.root().join("run")),
                    mc.root().join("home/.config"),
                );
                run_with(deps.session, &mut units, &args, deps.env)
            }));
        }
        assert!(bad.is_empty(), "mismatches:\n{}", bad.join("\n"));
    }
}
