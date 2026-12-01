//! `check may-start`: whether a compositor may be started from this shell.

use std::cell::OnceCell;

use super::login::get_fg_vt;
use crate::cli::MayStartArgs;
use crate::dbus::{DbusInteractions, Level};
use crate::misc::py_strip;
use crate::output;
use crate::units::{is_active, wait_for_unit};

/// Facts the check reads from the system.
pub trait MayStartHost {
    fn is_root(&self) -> bool;
    /// # Errors
    /// Unreadable parent command line.
    fn parent_cmdline(&self) -> Result<String, String>;
    /// # Errors
    /// D-Bus failures.
    fn is_active(&self) -> Result<bool, String>;
    fn fg_vt(&self) -> Option<u32>;
    /// # Errors
    /// D-Bus failures.
    fn session_vtnr(&self, session_id: &str) -> Result<u32, String>;
    /// # Errors
    /// D-Bus failures.
    fn session_remote(&self, session_id: &str) -> Result<bool, String>;
    /// # Errors
    /// D-Bus failures.
    fn graphical_target(&self, timeout: i64, quiet: bool) -> Result<bool, String>;
}

#[derive(Default)]
pub struct RealMayStart {
    session: OnceCell<DbusInteractions>,
    system: OnceCell<DbusInteractions>,
}

impl RealMayStart {
    fn session(&self) -> &DbusInteractions {
        self.session
            .get_or_init(|| DbusInteractions::new(Level::Session))
    }
    fn system(&self) -> &DbusInteractions {
        self.system
            .get_or_init(|| DbusInteractions::new(Level::System))
    }
}

impl MayStartHost for RealMayStart {
    fn is_root(&self) -> bool {
        rustix::process::geteuid().is_root()
    }
    fn parent_cmdline(&self) -> Result<String, String> {
        let ppid = rustix::process::getppid().map_or(0, |p| p.as_raw_nonzero().get());
        let text =
            std::fs::read_to_string(format!("/proc/{ppid}/cmdline")).map_err(|e| e.to_string())?;
        output::debug(format_args!("parent_pid: {ppid}, parent_cmdline: {text:?}"));
        Ok(py_strip(&text).to_owned())
    }
    fn is_active(&self) -> Result<bool, String> {
        is_active(self.session(), "", false, false).map_err(|e| e.to_string())
    }
    fn fg_vt(&self) -> Option<u32> {
        get_fg_vt()
    }
    fn session_vtnr(&self, session_id: &str) -> Result<u32, String> {
        let v = self
            .system()
            .get_session_property(session_id, "VTNr")
            .map_err(|e| e.to_string())?;
        u32::try_from(v).map_err(|e| e.to_string())
    }
    fn session_remote(&self, session_id: &str) -> Result<bool, String> {
        let v = self
            .system()
            .get_session_property(session_id, "Remote")
            .map_err(|e| e.to_string())?;
        bool::try_from(v).map_err(|e| e.to_string())
    }
    fn graphical_target(&self, timeout: i64, quiet: bool) -> Result<bool, String> {
        wait_for_unit(
            self.system(),
            "graphical.target",
            timeout,
            &["active", "activating"],
            quiet,
        )
        .map_err(|e| e.to_string())
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Verdict {
    pub errors: Vec<String>,
    pub v_dealbreakers: Vec<String>,
    pub dealbreakers: Vec<String>,
}

fn add(list: &mut Vec<String>, item: impl Into<String>) {
    let item = item.into();
    if !list.contains(&item) {
        list.push(item);
    }
}

/// python `check_may_start` (main.py:4576-4726); failed checks are reported (D-037).
#[must_use]
#[expect(
    clippy::too_many_lines,
    reason = "one block per python check_may_start step"
)]
pub fn check_may_start(
    args: &MayStartArgs,
    host: &impl MayStartHost,
    env: &dyn Fn(&str) -> Option<String>,
) -> Verdict {
    let mut v = Verdict::default();
    let verbose = args.verbose;
    if host.is_root() {
        add(&mut v.dealbreakers, "Running as root");
        return v;
    }
    if env("DBUS_SESSION_BUS_ADDRESS").is_none_or(|s| s.is_empty()) {
        add(
            &mut v.dealbreakers,
            "DBUS_SESSION_BUS_ADDRESS is not available",
        );
        return v;
    }
    macro_rules! fail {
        ($header:expr, $e:expr) => {{
            add(&mut v.errors, $header);
            add(&mut v.errors, $e);
            return v;
        }};
    }
    macro_rules! deal {
        ($list:ident, $text:expr) => {{
            add(&mut v.$list, $text);
            if !verbose {
                return v;
            }
        }};
    }
    if !args.nologin {
        match host.parent_cmdline() {
            Err(e) => fail!("Could not determine parent process command!", e),
            Ok(c) if !c.starts_with('-') => deal!(dealbreakers, "Not in login shell"),
            Ok(_) => {}
        }
    }
    match host.is_active() {
        Err(e) => fail!("Could not check for active compositor!", e),
        Ok(true) => deal!(
            v_dealbreakers,
            "A compositor and/or graphical-session* targets are already active"
        ),
        Ok(false) => {}
    }
    let allowed: Vec<i64> = if args.vtnr.is_empty() {
        vec![1]
    } else {
        args.vtnr.clone()
    };
    let allowed_text = allowed
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("|");
    let vt_checks = allowed != [0];
    if vt_checks {
        match host.fg_vt() {
            None => deal!(dealbreakers, "Could not determine foreground VT"),
            Some(fg) if !allowed.contains(&i64::from(fg)) => {
                deal!(
                    dealbreakers,
                    format!("Foreground VT ({fg}) is not among allowed VTs ({allowed_text})")
                );
            }
            Some(_) => {}
        }
    }
    let id = env("XDG_SESSION_ID").unwrap_or_default();
    if vt_checks {
        if id.is_empty() {
            deal!(dealbreakers, "XDG_SESSION_ID is not available");
        } else {
            match host.session_vtnr(&id) {
                Err(e) => fail!("Could not get session VTNr!", e),
                Ok(0) => deal!(
                    dealbreakers,
                    format!("Session {id} is not associated with a VT")
                ),
                Ok(n) if !allowed.contains(&i64::from(n)) => {
                    deal!(
                        dealbreakers,
                        format!("Session VT ({n}) is not among allowed VTs ({allowed_text})")
                    );
                }
                Ok(_) => {}
            }
        }
    }
    if !args.allow_remote {
        if id.is_empty() {
            deal!(dealbreakers, "XDG_SESSION_ID is not available");
        } else {
            match host.session_remote(&id) {
                Err(e) => fail!("Could not get session Remote attr!", e),
                Ok(true) => deal!(dealbreakers, format!("Session {id} is not local")),
                Ok(false) => {}
            }
        }
    }
    if args.gst_seconds > 0 {
        match host.graphical_target(args.gst_seconds, args.quiet) {
            Err(e) => fail!("Could not check if graphical.target is reached!", e),
            Ok(false) => deal!(dealbreakers, "System has not reached graphical.target"),
            Ok(true) => {}
        }
    }
    v
}

/// Prints the verdict; 0 when the compositor may start.
#[must_use]
pub fn report(args: &MayStartArgs, verdict: &Verdict) -> u8 {
    let Verdict {
        errors,
        v_dealbreakers,
        dealbreakers,
    } = verdict;
    if errors.is_empty() && v_dealbreakers.is_empty() && dealbreakers.is_empty() {
        if args.verbose {
            output::ok("May start compositor.");
        }
        return 0;
    }
    if !errors.is_empty() {
        output::error(format_args!(
            "Got errors while checking if may start compositor:\n{}",
            errors.join("\n")
        ));
    }
    if !v_dealbreakers.is_empty() || !dealbreakers.is_empty() {
        if args.verbose {
            let all: Vec<&str> = v_dealbreakers
                .iter()
                .chain(dealbreakers)
                .map(String::as_str)
                .collect();
            output::warning(format_args!(
                "May not start compositor:\n  {}",
                all.join("\n  ")
            ));
        } else if !args.quiet && !v_dealbreakers.is_empty() {
            output::warning(v_dealbreakers.join("\n"));
        }
    }
    1
}

/// Real `check may-start`.
///
/// # Errors
/// Never.
pub fn run(args: &MayStartArgs) -> anyhow::Result<u8> {
    let env = |k: &str| std::env::var(k).ok();
    Ok(report(
        args,
        &check_may_start(args, &RealMayStart::default(), &env),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{CheckCommand, Command, parse_args};
    use crate::cmd::testutil::session_fixture;
    use crate::output::capture;
    use serde_json::{Value, json};
    use std::cell::RefCell;

    struct FakeMayStart<'a> {
        facts: &'a Value,
        calls: RefCell<Vec<Value>>,
    }

    impl FakeMayStart<'_> {
        fn answer(&self, k: &str) -> Result<&Value, String> {
            let v = &self.facts[k];
            if v == "boom" {
                Err("boom".into())
            } else {
                Ok(v)
            }
        }
    }

    impl MayStartHost for FakeMayStart<'_> {
        fn is_root(&self) -> bool {
            self.facts["euid"] == 0
        }
        fn parent_cmdline(&self) -> Result<String, String> {
            Ok(py_strip(self.answer("parent")?.as_str().unwrap()).to_owned())
        }
        fn is_active(&self) -> Result<bool, String> {
            Ok(self.answer("active")?.as_bool().unwrap())
        }
        fn fg_vt(&self) -> Option<u32> {
            self.facts["fg_vt"]
                .as_u64()
                .map(|v| u32::try_from(v).unwrap())
        }
        fn session_vtnr(&self, _: &str) -> Result<u32, String> {
            Ok(u32::try_from(self.answer("vtnr")?.as_u64().unwrap()).unwrap())
        }
        fn session_remote(&self, _: &str) -> Result<bool, String> {
            Ok(self.answer("remote")?.as_bool().unwrap())
        }
        fn graphical_target(&self, timeout: i64, quiet: bool) -> Result<bool, String> {
            self.calls.borrow_mut().push(json!([
                "graphical_target",
                timeout,
                quiet,
                ["active", "activating"]
            ]));
            Ok(self.answer("gst")?.as_bool().unwrap())
        }
    }

    fn lines(s: &str) -> Vec<String> {
        let mut l: Vec<String> = s.lines().map(str::to_owned).collect();
        l.sort();
        l
    }

    fn run_case(case: &Value) -> Vec<String> {
        let facts = &case["facts"];
        let host = FakeMayStart {
            facts,
            calls: RefCell::new(Vec::new()),
        };
        let env = |k: &str| match k {
            "DBUS_SESSION_BUS_ADDRESS" => facts["dbus"]
                .as_bool()
                .unwrap()
                .then(|| "unix:path=/x".to_owned()),
            "XDG_SESSION_ID" => facts["session_id"].as_str().map(str::to_owned),
            _ => None,
        };
        let words = case["argv"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap().into())
            .collect();
        let parsed = parse_args(words, |_| None).unwrap();
        let Command::Check(CheckCommand::MayStart(args)) = parsed.cli.command else {
            unreachable!()
        };
        let (code, c) = capture(|| report(&args, &check_may_start(&args, &host, &env)));
        let got = json!({"exit": code, "stdout": lines(&c.stdout), "stderr": lines(&c.stderr), "proc": *host.calls.borrow()});
        ["exit", "stdout", "stderr", "proc"]
            .iter()
            .filter(|k| got[**k] != case[**k])
            .map(|k| format!("{} {k}: got {} want {}", case["name"], got[*k], case[*k]))
            .collect()
    }

    #[test]
    fn may_start_fixtures_match() {
        let bad: Vec<String> = session_fixture()["may_start"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(run_case)
            .collect();
        assert!(bad.is_empty(), "mismatches:\n{}", bad.join("\n"));
    }

    #[test]
    fn failed_check_reports_error_d037() {
        let case = session_fixture()["may_start"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "parent_error")
            .unwrap();
        let bad = run_case(case);
        assert!(bad.is_empty(), "{bad:?}");
    }

    #[test]
    #[ignore = "needs live session"]
    fn live_may_start_verbose_runs() {
        let parsed = parse_args(
            vec!["check".into(), "may-start".into(), "-v".into()],
            |_| None,
        )
        .unwrap();
        let Command::Check(CheckCommand::MayStart(args)) = parsed.cli.command else {
            unreachable!()
        };
        let (code, captured) = capture(|| run(&args).unwrap());
        assert_eq!(code, 1);
        assert!(
            captured
                .stdout
                .contains("A compositor and/or graphical-session* targets are already active"),
            "{}",
            captured.stdout
        );
    }
}
