//! `aux exec`: exec the compositor; a re-exec'd leaf stage declares the unit ready.

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::time::Duration;

use anyhow::anyhow;

use super::login::Logind;
use super::waitenv::{settle_time, unit_timeout, waitenv};
use super::{Autoready, Deps, ExecSpec, Host, Outcome, RealHost, exec};
use crate::comp::{Compositor, ResolveError, ResolveMode};
use crate::dbus::{DbusInteractions, Level, SystemdManager};
use crate::entry::Context;
use crate::env::{Env, EnvError, Varnames, append_to_cleanup_file, filter_env};
use crate::misc::{py_split, shlex_join};
use crate::output;
use crate::units::{get_active_wm_unit, set_systemd_vars};

/// Internal stage marker: `intermediate` or `leaf`.
pub const STAGE_VAR: &str = "__UWSM_AUTOREADY";
const MAINPID_VAR: &str = "__UWSM_AUTOREADY_MAINPID";
const ID_VAR: &str = "__UWSM_AUTOREADY_ID";
const ID_UNIT_VAR: &str = "__UWSM_AUTOREADY_ID_UNIT_STRING";
const STAGE_VARS: [&str; 4] = [STAGE_VAR, MAINPID_VAR, ID_VAR, ID_UNIT_VAR];

/// `aux exec` core: resolve, start the autoready stage, exec the compositor.
///
/// # Errors
/// Never; failures give exit 1.
pub fn run_with<B: SystemdManager + Logind, H: Host>(
    deps: &Deps<'_, B, H>,
    ctx: &Context,
    wm_id: &str,
    wm_cmdline: &[OsString],
) -> anyhow::Result<Outcome> {
    let inner = || -> anyhow::Result<Outcome> {
        let comp =
            match Compositor::resolve(ctx, &ResolveMode::Exec { wm_id, wm_cmdline }, deps.env) {
                Ok(c) => c,
                Err(ResolveError::NestedArgs(e)) => {
                    let _ = e.print();
                    return Ok(Outcome::Exit(u8::try_from(e.exit_code()).unwrap_or(2)));
                }
                Err(e) => return Err(e.into()),
            };
        output::normal(format_args!("Starting: {}...", shlex_join(&comp.cmdline)));
        let mut env_pre = deps.session.get_systemd_vars()?;
        filter_env(&mut env_pre);
        deps.host.spawn_autoready(&Autoready {
            mainpid: deps.host.pid(),
            id: comp.id.clone(),
            id_unit_string: comp.id_unit_string.clone(),
            env_pre,
        })?;
        Ok(Outcome::Exec(ExecSpec {
            argv: comp.cmdline.iter().map(OsString::from).collect(),
            ..ExecSpec::default()
        }))
    };
    Ok(inner().unwrap_or_else(|e| {
        output::error(e);
        Outcome::Exit(1)
    }))
}

/// The leaf stage: wait for the compositor's variables, export new ones, declare the unit ready.
#[must_use]
pub fn autoready<B: SystemdManager + Logind, H: Host>(
    deps: &Deps<'_, B, H>,
    spec: &Autoready,
) -> Outcome {
    let notify = |args: &[&str]| {
        Outcome::Exec(ExecSpec {
            argv: std::iter::once("systemd-notify")
                .chain(args.iter().copied())
                .map(OsString::from)
                .collect(),
            env: Vec::new(),
            env_remove: STAGE_VARS.map(str::to_owned).to_vec(),
        })
    };
    let inner = || -> anyhow::Result<Outcome> {
        let unit = format!("wayland-wm@{}.service", spec.id_unit_string);
        let timeout = unit_timeout(deps.session, &unit);
        let mut names = vec!["WAYLAND_DISPLAY".to_owned()];
        names.extend(
            py_split(&(deps.env)("UWSM_WAIT_VARNAMES").unwrap_or_default())
                .into_iter()
                .map(str::to_owned),
        );
        waitenv(deps.session, deps.host, &names, timeout, deps.env)?;
        let s = settle_time(deps.env, true);
        deps.session.sleep(
            Duration::try_from_secs_f64(s)
                .map_err(|_| anyhow!("sleep length must be non-negative"))?,
        );
        let mut env_post = deps.session.get_systemd_vars()?;
        filter_env(&mut env_post);
        let delta: Env = env_post
            .into_iter()
            .filter(|(k, v)| spec.env_pre.get(k) != Some(v))
            .collect();
        if !delta.is_empty() {
            set_systemd_vars(deps.session, &delta, true, true)?;
            let names: BTreeSet<&String> = delta.keys().collect();
            match append_to_cleanup_file(
                deps.runtime_dir()?,
                &mut Varnames::default(),
                deps.env,
                names,
                true,
                true,
            ) {
                Ok(()) => {}
                Err(e @ EnvError::CleanupMissing(_)) => {
                    return Ok(preloader_failed(deps, spec, &e));
                }
                Err(EnvError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(preloader_failed(deps, spec, &e));
                }
                Err(e) => return Err(e.into()),
            }
        }
        if !get_active_wm_unit(deps.session, false, true)?.is_empty() {
            output::normal(format_args!(
                "Autoready: Declaring unit for {} ready and restricting notification access.",
                spec.id
            ));
            return Ok(notify(&["READY=1", "NOTIFYACCESS=exec"]));
        }
        let access = deps
            .session
            .get_unit_property(&unit, "NotifyAccess", true)?;
        if String::try_from(access).is_ok_and(|a| a == "all") {
            output::normal(format_args!(
                "Autoready: Unit for {} is already active, restricting notification access.",
                spec.id
            ));
            return Ok(notify(&["NOTIFYACCESS=exec"]));
        }
        output::normal(format_args!(
            "Autoready: Unit for {} is already active, notification access is restricted.",
            spec.id
        ));
        Ok(Outcome::Exit(0))
    };
    inner().unwrap_or_else(|e| {
        output::warning(format_args!("Autoready failed: {e}"));
        Outcome::Exit(1)
    })
}

fn preloader_failed<B: SystemdManager + Logind, H: Host>(
    deps: &Deps<'_, B, H>,
    spec: &Autoready,
    e: &dyn std::fmt::Display,
) -> Outcome {
    output::error(format_args!(
        "Autoready: Assuming env preloader failed: {e}"
    ));
    let _ = deps.host.kill_term(spec.mainpid);
    Outcome::Exit(1)
}

fn real_deps_run<T>(f: impl FnOnce(&Deps<'_, DbusInteractions, RealHost>) -> T) -> T {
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
    f(&deps)
}

fn finish(outcome: Outcome) -> u8 {
    match outcome {
        Outcome::Exit(n) => n,
        Outcome::Exec(spec) => {
            output::error(exec(&spec));
            1
        }
    }
}

/// Real `aux exec`.
///
/// # Errors
/// Never.
pub fn run(wm_id: &str, wm_cmdline: &[OsString]) -> anyhow::Result<u8> {
    Ok(finish(real_deps_run(|deps| {
        run_with(deps, &Context::current(), wm_id, wm_cmdline)
    })?))
}

/// Spawns the intermediate stage with `env_pre` on its stdin and waits for it.
pub(crate) fn spawn_intermediate(spec: &Autoready) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::process::CommandExt;
    let mut child = std::process::Command::new("/proc/self/exe")
        .arg0(crate::config::BIN_NAME)
        .env(STAGE_VAR, "intermediate")
        .env(MAINPID_VAR, spec.mainpid.to_string())
        .env(ID_VAR, &spec.id)
        .env(ID_UNIT_VAR, &spec.id_unit_string)
        .stdin(std::process::Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        let data: Vec<String> = spec
            .env_pre
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        stdin.write_all(data.join("\0").as_bytes())?;
    }
    child.wait()?;
    Ok(())
}

/// Entry point for the internal re-exec stages; `main.rs` calls it before parsing arguments.
#[must_use]
pub fn run_stage(stage: &OsStr) -> u8 {
    use std::os::unix::process::CommandExt;
    output::set_prefix(true);
    if stage == "intermediate" {
        return match std::process::Command::new("/proc/self/exe")
            .arg0(crate::config::BIN_NAME)
            .env(STAGE_VAR, "leaf")
            .spawn()
        {
            Ok(_) => 0,
            Err(e) => {
                output::error(e);
                1
            }
        };
    }
    if stage != "leaf" {
        return 1;
    }
    let mut raw = String::new();
    let _ = std::io::stdin().read_to_string(&mut raw);
    let env_pre: Env = raw
        .split('\0')
        .filter_map(|i| i.split_once('='))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
    let var = |k: &str| std::env::var(k).unwrap_or_default();
    let spec = Autoready {
        mainpid: var(MAINPID_VAR).parse().unwrap_or_default(),
        id: var(ID_VAR),
        id_unit_string: var(ID_UNIT_VAR),
        env_pre,
    };
    match real_deps_run(|deps| autoready(deps, &spec)) {
        Outcome::Exit(n) => n,
        Outcome::Exec(spec) => {
            output::warning(format_args!("Autoready failed: {}", exec(&spec)));
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{AuxCommand, Command, parse_args};
    use crate::cmd::aux_guard;
    use crate::cmd::testutil::{MainCase, session_fixture};
    use serde_json::Value;

    fn run_case(case: &Value) -> (Vec<String>, Option<Outcome>) {
        let mc = MainCase::new(case);
        let mut leaf_outcome = None;
        let bad = if case.get("leaf").is_some() {
            let env_pre: Env = case["env_pre"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_owned()))
                .collect();
            let spec = Autoready {
                mainpid: 4242,
                id: "sway".into(),
                id_unit_string: "sway".into(),
                env_pre,
            };
            mc.check(case, |deps| {
                let o = autoready(deps, &spec);
                if let Outcome::Exec(e) = &o {
                    leaf_outcome = Some(Outcome::Exec(ExecSpec {
                        argv: e.argv.clone(),
                        env: e.env.clone(),
                        env_remove: e.env_remove.clone(),
                    }));
                }
                Ok(o)
            })
        } else {
            let ctx = Context::from_env(|k| mc.lookup(k).map(OsString::from), mc.root().to_owned());
            mc.check(case, |deps| {
                if let Some(code) = aux_guard(deps.env, 4243) {
                    return Ok(Outcome::Exit(code));
                }
                let parsed = parse_args(mc.argv.clone(), deps.env)?;
                let Command::Aux(AuxCommand::Exec { wm_id, wm_cmdline }) = parsed.cli.command
                else {
                    unreachable!()
                };
                run_with(deps, &ctx, &wm_id, &wm_cmdline)
            })
        };
        (bad, leaf_outcome)
    }

    #[test]
    fn exec_fixtures_match() {
        let bad: Vec<String> = session_fixture()["exec"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|c| run_case(c).0)
            .collect();
        assert!(bad.is_empty(), "mismatches:\n{}", bad.join("\n"));
    }

    #[test]
    fn leaf_execs_without_internal_env_vars() {
        let case = session_fixture()["exec"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "leaf_activating")
            .unwrap();
        let (_, o) = run_case(case);
        let Some(Outcome::Exec(spec)) = o else {
            panic!("no exec")
        };
        assert_eq!(spec.env_remove, STAGE_VARS.map(str::to_owned).to_vec());
    }
}
