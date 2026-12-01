//! `start`: generate units, then exec the session envelope through systemd-cat.

use std::ffi::{OsStr, OsString};
use std::time::Duration;

use anyhow::anyhow;

use super::login::Logind;
use super::select::{MenuHost, RealMenu, pick};
use super::{Deps, ExecSpec, Host, Outcome, RealHost, exec};
use crate::cli::{StartArgs, UnitRung};
use crate::comp::{Compositor, ResolveError, ResolveMode};
use crate::config::{PKG_LIBEXEC_DIR, SH_BIN};
use crate::dbus::{DbusInteractions, Level, SystemdManager};
use crate::entry::Context;
use crate::env::{Env, SESSION_SPECIFIC, save_env};
use crate::misc::{py_space, shlex_join, str2bool_numeric};
use crate::output;
use crate::units::{UnitsState, get_waitenv_timeout, is_active, wait_for_unit};
use crate::xdg::which_in;

/// Hands fds 3 and 4 (copies of stdout/stderr) to the exec'd command (D-035).
pub const WRAPPER: &str = "exec \"$@\" 3>&1 4>&2";

pub const GST_WARNING: &str = "System has not reached graphical.target.\nIt might be a good idea to check default system target or screen for this\nwith a condition, i.e. via \"uwsm check may-start\".\nWill continue in 5 seconds...\n";

/// `UWSM_SILENT_START` level.
pub fn silent_level(env: &dyn Fn(&str) -> Option<String>) -> u64 {
    let raw = env("UWSM_SILENT_START").unwrap_or_else(|| "0".to_owned());
    str2bool_numeric(&raw).unwrap_or_else(|| {
        output::warning(format_args!(
            "Expected boolean or numeric or empty value for UWSM_SILENT_START, got \"{raw}\", assuming False"
        ));
        0
    })
}

/// The start banner; multi-line values are not re-indented (D-034).
#[must_use]
pub fn banner(comp: &Compositor) -> String {
    let none = |v: &Option<String>| v.clone().unwrap_or_else(|| "None".to_owned());
    let text = [
        format!("Selected compositor ID: {}", comp.id),
        format!("          Command Line: {}", shlex_join(&comp.cmdline)),
        format!("      Plugin/binary ID: {}", comp.bin_id),
        format!(" Initial Desktop Names: {}", comp.desktop_names.join(":")),
        format!("                  Name: {}", none(&comp.name)),
        format!("           Description: {}", none(&comp.description)),
    ]
    .join("\n");
    format!("{}\n", text.trim_end_matches(py_space))
}

fn which_err(name: &str, path: Option<&OsStr>) -> anyhow::Result<OsString> {
    which_in(OsStr::new(name), path)
        .map(std::path::PathBuf::into_os_string)
        .ok_or_else(|| {
            anyhow!(
                "\"{name}\" is not {}!",
                if name.contains('/') {
                    "found"
                } else {
                    "in PATH"
                }
            )
        })
}

/// `start` core.
///
/// # Errors
/// Never; failures give exit 1.
#[expect(clippy::too_many_lines, reason = "one block per python start step")]
pub fn run_with<B: SystemdManager + Logind, H: Host>(
    deps: &Deps<'_, B, H>,
    ctx: &Context,
    menu: &impl MenuHost,
    units: &mut UnitsState,
    args: &StartArgs,
    silent: u64,
) -> anyhow::Result<Outcome> {
    let (dry, only) = (args.dry_run, args.only_generate);
    if (args.gst_warn_seconds >= 0 || args.gst_abort_seconds >= 0) && !dry && !only {
        let timeout = if args.gst_abort_seconds >= 0 {
            args.gst_abort_seconds
        } else {
            args.gst_warn_seconds
        };
        match wait_for_unit(
            deps.system,
            "graphical.target",
            timeout,
            &["active", "activating"],
            false,
        ) {
            Err(e) => {
                output::error("Could not check if graphical.target is reached!");
                output::error(e);
                return Ok(Outcome::Exit(1));
            }
            Ok(false) if args.gst_abort_seconds >= 0 => {
                output::error("System has not reached graphical.target. Aborting.");
                return Ok(Outcome::Exit(1));
            }
            Ok(false) if args.gst_warn_seconds >= 0 && silent <= 1 => {
                output::warning(GST_WARNING);
                deps.system.sleep(Duration::from_secs(5));
            }
            Ok(_) => {}
        }
    }
    let mut wm_cmdline = args.wm_cmdline.clone();
    if let Some(first) = wm_cmdline
        .first()
        .and_then(|f| f.to_str())
        .filter(|f| *f == "select" || *f == "default")
    {
        match pick(ctx, menu, deps.dirs, dry, first == "default") {
            Err(e) => {
                output::error(e);
                return Ok(Outcome::Exit(1));
            }
            Ok(None) => {
                output::error("No compositor was selected!");
                return Ok(Outcome::Exit(1));
            }
            Ok(Some(id)) => wm_cmdline = vec![id.into()],
        }
    }
    let mut inner = || -> anyhow::Result<Outcome> {
        let comp = match Compositor::resolve(
            ctx,
            &ResolveMode::Start {
                wm_cmdline: &wm_cmdline,
                meta: &args.meta,
                hardcode: args.hardcode,
            },
            deps.env,
        ) {
            Ok(c) => c,
            Err(ResolveError::NestedArgs(e)) => {
                let _ = e.print();
                return Ok(Outcome::Exit(u8::try_from(e.exit_code()).unwrap_or(2)));
            }
            Err(e) => return Err(e.into()),
        };
        output::normal(banner(&comp));
        if is_active(deps.session, "", false, true)? {
            output::error("A compositor or graphical-session* target is already active!");
            if !dry {
                return Ok(Outcome::Exit(1));
            }
            output::ok("...but this is dry run, so the dream continues.");
        }
        let rung = args.unit_rung;
        units.generate_dropins(&comp, rung, get_waitenv_timeout(deps.env))?;
        if args.tweaks {
            units.generate_tweaks(rung)?;
        } else {
            units.remove_units(Some(&["tweaks"]), rung)?;
        }
        units.remove_units(
            None,
            if rung == UnitRung::Home {
                UnitRung::Run
            } else {
                UnitRung::Home
            },
        )?;
        if units.changed {
            units.reload_systemd(deps.session)?;
        } else {
            output::normal("Units unchanged.");
        }
        if only {
            output::warning("Only unit creation was requested. Will not go further.");
            return Ok(Outcome::Exit(0));
        }
        if dry {
            output::normal(format_args!("Will start {}...", comp.id));
            output::warning("Dry Run Mode. Will not go further.");
            return Ok(Outcome::Exit(0));
        }
        output::normal(format_args!(
            "Starting {} and waiting while it is running...",
            comp.id
        ));
        deps.host
            .run_checked(&[
                "systemctl".into(),
                "--user".into(),
                "start".into(),
                format!("wayland-session-bindpid@{}.service", deps.host.pid()),
            ])
            .map_err(|e| anyhow!(e))?;
        let rt = deps.runtime_dir()?;
        let os_env = deps.host.os_env();
        save_env(rt, "env_login", &os_env, '\0')?;
        let session_env: Env = SESSION_SPECIFIC
            .iter()
            .filter_map(|k| {
                os_env
                    .get(*k)
                    .filter(|v| !v.is_empty())
                    .map(|v| ((*k).to_owned(), v.clone()))
            })
            .collect();
        save_env(rt, "env_session.conf", &session_env, '\n')?;
        let path = (deps.env)("PATH").map(OsString::from);
        let sh = which_err(SH_BIN, path.as_deref())?;
        which_err("systemd-cat", path.as_deref())?;
        // fds 3 and 4 are set up by a shell wrapper (D-035)
        let wrapper: Vec<OsString> = vec![
            sh.clone(),
            "-c".into(),
            WRAPPER.into(),
            sh.clone(),
            "systemd-cat".into(),
            "--identifier=uwsm".into(),
            "--stderr-priority=err".into(),
            "--".into(),
            sh,
            format!("{PKG_LIBEXEC_DIR}/signal-handler.sh").into(),
            format!("wayland-session-envelope@{}.target", comp.id_unit_string).into(),
        ];
        let flag = |on: bool| if on { "1".to_owned() } else { String::new() };
        Ok(Outcome::Exec(ExecSpec {
            argv: wrapper,
            env: vec![
                ("UWSM_SH_NO_STDOUT".into(), flag(silent > 0)),
                ("UWSM_SH_NO_WARN".into(), flag(silent > 1)),
            ],
            env_remove: Vec::new(),
        }))
    };
    Ok(inner().unwrap_or_else(|e| {
        output::error(e);
        Outcome::Exit(1)
    }))
}

/// Real `start`.
///
/// # Errors
/// Never.
pub fn run(args: &StartArgs) -> anyhow::Result<u8> {
    output::set_log(!args.dry_run && !args.only_generate);
    let env = |k: &str| std::env::var(k).ok();
    let silent = silent_level(&env);
    output::set_nostdout(silent > 0);
    output::set_nowarn(silent > 1);
    let session = DbusInteractions::new(Level::Session);
    let system = DbusInteractions::new(Level::System);
    let runtime = crate::xdg::runtime_dir().ok();
    let deps = Deps {
        session: &session,
        system: &system,
        host: &RealHost,
        runtime_dir: runtime.as_deref(),
        dirs: crate::xdg::base_dirs(),
        env: &env,
    };
    let mut units = UnitsState::new(args.dry_run);
    match run_with(
        &deps,
        &Context::current(),
        &RealMenu,
        &mut units,
        args,
        silent,
    )? {
        Outcome::Exit(n) => Ok(n),
        Outcome::Exec(spec) => {
            output::error(exec(&spec));
            Ok(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Command, parse_args};
    use crate::cmd::testutil::{FakeMenu, MainCase, session_fixture};
    use crate::output::capture;
    use serde_json::Value;

    fn run_case(case: &Value) -> (Vec<String>, Option<Vec<OsString>>) {
        let mc = MainCase::new(case);
        let ctx = Context::from_env(|k| mc.lookup(k).map(OsString::from), mc.root().to_owned());
        let menu = FakeMenu::from_case(case, &mc.host.calls);
        let env = |k: &str| mc.lookup(k);
        let silent = capture(|| silent_level(&env)).0;
        let mut argv_out = None;
        let bad = mc.check_flags(case, (silent > 0, silent > 1), |deps| {
            let s = silent_level(deps.env);
            let parsed = parse_args(mc.argv.clone(), deps.env)?;
            let Command::Start(args) = parsed.cli.command else {
                unreachable!()
            };
            let mut units = UnitsState::with_dirs(
                args.dry_run,
                Some(mc.root().join("run")),
                mc.root().join("home/.config"),
            );
            let o = run_with(deps, &ctx, &menu, &mut units, &args, s)?;
            if let Outcome::Exec(spec) = &o {
                argv_out = Some(spec.argv.clone());
            }
            Ok(o)
        });
        (bad, argv_out)
    }

    fn named(name: &str) -> &'static Value {
        session_fixture()["start"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .unwrap()
    }

    #[test]
    fn start_fixtures_match() {
        let bad: Vec<String> = session_fixture()["start"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|c| run_case(c).0)
            .collect();
        assert!(bad.is_empty(), "mismatches:\n{}", bad.join("\n"));
    }

    #[test]
    fn start_execs_through_fd_wrapper_d035() {
        let (bad, argv) = run_case(named("plain"));
        assert!(bad.is_empty(), "{bad:?}");
        let argv = argv.unwrap();
        assert_eq!(argv[1], "-c");
        assert_eq!(argv[2], "exec \"$@\" 3>&1 4>&2");
        assert_eq!(argv[3], argv[0]);
        assert_eq!(argv[4], "systemd-cat");
    }

    #[test]
    fn fd_wrapper_hands_fds_3_and_4_to_the_command_d035() {
        let out = std::process::Command::new("sh")
            .args([
                "-c",
                WRAPPER,
                "sh",
                "sh",
                "-c",
                "test -e /proc/self/fd/3 && test -e /proc/self/fd/4",
            ])
            .status()
            .unwrap();
        assert!(out.success());
    }

    #[test]
    fn banner_keeps_layout_with_multiline_values_d034() {
        let (bad, _) = run_case(named("multiline_comment"));
        assert!(bad.is_empty(), "{bad:?}");
    }

    #[test]
    fn banner_prints_none_and_strips_last_line() {
        let comp = Compositor {
            description: Some(String::new()),
            ..Compositor::default()
        };
        assert!(banner(&comp).ends_with("                  Name: None\n           Description:\n"));
    }
}
