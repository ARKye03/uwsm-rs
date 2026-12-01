//! `check is-active`.

use crate::dbus::{DbusInteractions, Level, SystemdManager};
use crate::output;
use crate::units::is_active;

/// 0 when the session (or `wm`) is active, else 1.
pub fn run_with(
    bus: &impl SystemdManager,
    wm: Option<&str>,
    verbose: bool,
    env: &dyn Fn(&str) -> Option<String>,
) -> u8 {
    if env("DBUS_SESSION_BUS_ADDRESS").is_none_or(|v| v.is_empty()) {
        output::error("DBUS_SESSION_BUS_ADDRESS is not available");
        return 1;
    }
    match is_active(bus, wm.unwrap_or(""), verbose, false) {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(e) => {
            output::error(e);
            1
        }
    }
}

/// Real `check is-active`.
///
/// # Errors
/// Never.
pub fn run(wm: Option<&str>, verbose: bool) -> anyhow::Result<u8> {
    let env = |k: &str| std::env::var(k).ok();
    Ok(run_with(
        &DbusInteractions::new(Level::Session),
        wm,
        verbose,
        &env,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{CheckCommand, Command, parse_args};
    use crate::cmd::Outcome;
    use crate::cmd::testutil::{MainCase, session_fixture};

    #[test]
    fn is_active_fixtures_match() {
        let mut bad = Vec::new();
        for case in session_fixture()["is_active"].as_array().unwrap() {
            let mc = MainCase::new(case);
            bad.extend(mc.check(case, |deps| {
                let parsed = parse_args(mc.argv.clone(), deps.env)?;
                let Command::Check(CheckCommand::IsActive { wm, verbose }) = parsed.cli.command
                else {
                    unreachable!()
                };
                Ok(Outcome::Exit(run_with(
                    deps.session,
                    wm.as_deref(),
                    verbose,
                    deps.env,
                )))
            }));
        }
        assert!(bad.is_empty(), "mismatches:\n{}", bad.join("\n"));
    }

    #[test]
    #[ignore = "needs live session"]
    fn live_is_active_answers() {
        assert!(matches!(run(None, true), Ok(0 | 1)));
    }
}
