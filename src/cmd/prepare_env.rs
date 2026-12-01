//! `aux prepare-env`: source the session environment and export it to systemd.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs;

use anyhow::{Context as _, anyhow, bail};

use super::cleanup_env::cleanup_env;
use super::login::{Logind, get_session_by_vt};
use super::{Deps, Host, Outcome, RealHost};
use crate::cli::WmMeta;
use crate::comp::{Compositor, ResolveError, ResolveMode};
use crate::config::{BIN_NAME, PKG_LIBEXEC_DIR, SH_BIN};
use crate::dbus::{DbusInteractions, Level, SystemdManager};
use crate::entry::Context;
use crate::env::{
    ALWAYS_UNSET, Env, SESSION_SPECIFIC, Varnames, append_to_cleanup_file, filter_env, load_env,
    save_env, update_varnames_sets,
};
use crate::misc::{py_strip, shlex_quote};
use crate::output;
use crate::units::{set_systemd_vars, unset_systemd_vars};
use crate::xdg::which_in;

/// The plugin variables file. Python's dedent finds no common margin (the `__OIFS__` value has a
/// real newline), so every line keeps its 8-space indent.
///
/// # Errors
/// Empty desktop names.
pub fn aux_vars(comp: &Compositor, load_profile: bool, mark: &str) -> anyhow::Result<String> {
    let first = comp
        .desktop_names
        .first()
        .ok_or_else(|| anyhow!("list index out of range"))?;
    let tf = |b: bool| if b { "true" } else { "false" };
    let text = format!(
        "        # vars for plugins\n        __SELF_NAME__={}\n        __WM_ID__={}\n        __WM_ID_UNIT_STRING__={}\n        __WM_BIN_ID__={}\n        __WM_DESKTOP_NAMES__={}\n        __WM_FIRST_DESKTOP_NAME__={}\n        __WM_DESKTOP_NAMES_EXCLUSIVE__={}\n        __LOAD_PROFILE__={}\n        __OIFS__=\" \t\n\"\n        # random mark for environment dump at the end\n        __RANDOM_MARK__={mark}\n        # context marker for profile scripting\n        IN_UWSM_ENV_PRELOADER=true\n",
        shlex_quote(BIN_NAME),
        shlex_quote(&comp.id),
        shlex_quote(&comp.id_unit_string),
        shlex_quote(&comp.bin_id),
        shlex_quote(&comp.desktop_names.join(":")),
        shlex_quote(first),
        tf(comp.cli_desktop_names_exclusive),
        tf(load_profile),
    );
    let lines: Vec<&str> = text
        .split('\n')
        .map(|l| if l.trim().is_empty() { "" } else { l })
        .collect();
    Ok(format!("{}\n", lines.join("\n").trim_end()))
}

/// Python `repr()` of a str.
fn py_repr(s: &str) -> String {
    // shortcut: Python also escapes non-printable non-control chars (Zs/Cf/Cn); extend if a dump ever shows one.
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::from(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_control() => {
                let _ = write!(out, "\\x{:02x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// Parses the shell's `env -0` dump, reporting items without a value.
#[must_use]
pub fn parse_env_dump(stdout: &str) -> Env {
    let mut env = Env::new();
    for item in stdout.split('\0') {
        match item.split_once('=') {
            Some((k, v)) if k != "_" => {
                env.insert(k.to_owned(), v.to_owned());
            }
            _ => {
                let parts: Vec<String> = match item.split_once('=') {
                    Some((k, v)) => vec![py_repr(k), py_repr(v)],
                    None => vec![py_repr(item)],
                };
                output::error(format_args!("No value: [{}]!", parts.join(", ")));
            }
        }
    }
    filter_env(&mut env);
    env
}

/// python `prepare_env` (main.py:2663-2901).
///
/// # Errors
/// Any failure; the caller cleans up.
#[expect(
    clippy::too_many_lines,
    reason = "one block per python prepare_env step"
)]
pub fn prepare_env<B: SystemdManager + Logind, H: Host>(
    deps: &Deps<'_, B, H>,
    comp: &Compositor,
    varnames: &mut Varnames,
) -> anyhow::Result<()> {
    let name = comp
        .name
        .as_deref()
        .filter(|n| !n.is_empty())
        .unwrap_or(&comp.bin_name);
    output::normal(format_args!("Preparing environment for {name}..."));
    let rt = deps.runtime_dir()?;
    let mut env_login = load_env(rt, "env_login", true)?;
    let have_env_login = !env_login.is_empty();
    if have_env_login {
        output::normal("Got saved login session variables.");
    }
    let missing = |k: &str, e: &Env| e.get(k).is_none_or(String::is_empty);
    if missing("XDG_SEAT", &env_login) || missing("XDG_SESSION_ID", &env_login) {
        let vtnr = env_login
            .get("XDG_VTNR")
            .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()));
        let v_term: u32 = if let Some(v) = vtnr.and_then(|v| v.parse().ok()) {
            v
        } else {
            let v = deps
                .host
                .fg_vt()
                .ok_or_else(|| anyhow!("Could not determine foreground VT"))?;
            output::ok(format_args!("Deduced XDG_VTNR={v} from foreground VT"));
            env_login.insert("XDG_VTNR".into(), v.to_string());
            v
        };
        // the VT number is filled in (D-029)
        let (id, seat) = get_session_by_vt(deps.system, deps.host.login_uid(), v_term)?
            .ok_or_else(|| anyhow!("Could not determine session on foreground VT {v_term}"))?;
        output::ok(format_args!("Deduced XDG_SESSION_ID={id}, XDG_SEAT={seat}"));
        env_login.insert("XDG_SESSION_ID".into(), id.clone());
        env_login.insert("XDG_SEAT".into(), seat);
        if deps
            .session
            .list_units_by_patterns(
                &["active", "activating"],
                &["wayland-session-bindpid@*.service"],
            )?
            .is_empty()
        {
            output::warning(format_args!(
                "No running wayland-session-bindpid@*.service unit found, starting one on session {id} leader PID..."
            ));
            let leader = u32::try_from(deps.system.get_session_property(&id, "Leader")?)?;
            deps.host
                .run_checked(&[
                    "systemctl".into(),
                    "--user".into(),
                    "start".into(),
                    format!("wayland-session-bindpid@{leader}.service"),
                ])
                .map_err(|e| anyhow!(e))?;
        }
        let session_env: Env = SESSION_SPECIFIC
            .iter()
            .filter_map(|k| {
                env_login
                    .get(*k)
                    .filter(|v| !v.is_empty())
                    .map(|v| ((*k).to_owned(), v.clone()))
            })
            .collect();
        save_env(rt, "env_session.conf", &session_env, '\n')?;
    }
    let mut env_pre = deps.session.get_systemd_vars()?;
    filter_env(&mut env_pre);
    let systemd_varnames: BTreeSet<String> = env_pre.keys().cloned().collect();
    save_env(rt, "env_pre", &env_pre, '\0')?;
    let mut env_merged = env_pre.clone();
    env_merged.extend(env_login.clone());
    let mark = deps.host.random_mark();
    let vars_file = rt.join(BIN_NAME).join(format!("vars_{mark}"));
    fs::write(&vars_file, aux_vars(comp, have_env_login, &mark)?)?;
    let plugins = deps
        .dirs
        .load_data_paths(&format!("uwsm/plugins/{}.sh", comp.bin_id));
    let path = (deps.env)("PATH").map(OsString::from);
    let sh = which_in(SH_BIN.as_ref(), path.as_deref()).ok_or_else(|| {
        anyhow!(
            "\"{SH_BIN}\" is not {}!",
            if SH_BIN.contains('/') {
                "found"
            } else {
                "in PATH"
            }
        )
    })?;
    let mut argv: Vec<OsString> = vec![sh.into_os_string()];
    if output::debug_enabled() {
        argv.push("-x".into());
    }
    argv.push(format!("{PKG_LIBEXEC_DIR}/prepare-env.sh").into());
    argv.push(vars_file.into_os_string());
    argv.extend(plugins.into_iter().map(std::path::PathBuf::into_os_string));
    let out = deps.host.capture(&argv, &env_merged)?;
    let stdout = String::from_utf8(out.stdout).context("shell output is not valid UTF-8")?;
    let stderr = String::from_utf8(out.stderr).context("shell error output is not valid UTF-8")?;
    let Some(pos) = stdout.find(&mark) else {
        if !py_strip(&stdout).is_empty() {
            output::normal(py_strip(&stdout));
        }
        if !py_strip(&stderr).is_empty() {
            output::error(py_strip(&stderr));
        }
        bail!("Env output mark \"{mark}\" not found in shell output!");
    };
    let msg = &stdout[..pos];
    let dump = stdout[pos + mark.len()..].trim_end_matches('\0');
    if !py_strip(msg).is_empty() {
        output::normal(py_strip(msg));
    }
    if !py_strip(&stderr).is_empty() {
        output::error(py_strip(&stderr));
    }
    if out.status != 0 {
        bail!("Shell returned {}!", out.status);
    }
    let env_post = parse_env_dump(dump);
    let mut set_env: Env = env_post
        .iter()
        .filter(|(k, v)| env_pre.get(*k) != Some(v))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    update_varnames_sets(varnames, |k| env_post.get(k).cloned());
    for k in &varnames.always_export {
        if varnames.never_export.contains(k) || ALWAYS_UNSET.contains(&k.as_str()) {
            continue;
        }
        if let Some(v) = env_post.get(k) {
            output::debug(format_args!("Forcing export of {k}=\"{v}\""));
            set_env.insert(k.clone(), v.clone());
        }
    }
    set_env.retain(|k, _| {
        let drop = varnames.never_export.contains(k) || ALWAYS_UNSET.contains(&k.as_str());
        if drop {
            output::debug(format_args!("Excluding export of {k}"));
        }
        !drop
    });
    let unset: BTreeSet<String> = env_pre
        .keys()
        .filter(|k| !env_post.contains_key(*k))
        .cloned()
        .chain(ALWAYS_UNSET.iter().map(|s| (*s).to_owned()))
        .filter(|k| systemd_varnames.contains(k))
        .collect();
    let cleanup: Vec<String> = set_env
        .keys()
        .filter(|k| !varnames.never_cleanup.contains(*k))
        .cloned()
        .collect();
    append_to_cleanup_file(rt, varnames, deps.env, &cleanup, false, true)?;
    set_systemd_vars(deps.session, &set_env, false, true)?;
    if !unset.is_empty() {
        unset_systemd_vars(deps.session, &unset)?;
    }
    Ok(())
}

/// `aux prepare-env` core.
///
/// # Errors
/// Compositor resolution errors (python lets them escape `main()`).
pub fn run_with<B: SystemdManager + Logind, H: Host>(
    deps: &Deps<'_, B, H>,
    ctx: &Context,
    wm_id: &str,
    wm_cmdline: &[OsString],
    meta: &WmMeta,
) -> anyhow::Result<Outcome> {
    let rt = deps.runtime_dir()?;
    let comp = match Compositor::resolve(
        ctx,
        &ResolveMode::PrepareEnv {
            wm_id,
            wm_cmdline,
            meta,
            runtime_dir: rt,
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
    let mut varnames = Varnames::default();
    Ok(match prepare_env(deps, &comp, &mut varnames) {
        Ok(()) => Outcome::Exit(0),
        Err(e) => {
            output::error(e);
            if let Err(e2) = cleanup_env(deps, &mut varnames) {
                output::error(e2);
            }
            Outcome::Exit(1)
        }
    })
}

/// Real `aux prepare-env`.
///
/// # Errors
/// Compositor resolution errors.
pub fn run(wm_id: &str, wm_cmdline: &[OsString], meta: &WmMeta) -> anyhow::Result<u8> {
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
    match run_with(&deps, &Context::current(), wm_id, wm_cmdline, meta)? {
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
    use crate::output::capture;

    fn run_case(case: &serde_json::Value) -> Vec<String> {
        let mc = MainCase::new(case);
        let ctx = Context::from_env(|k| mc.lookup(k).map(OsString::from), mc.root().to_owned());
        mc.check(case, |deps| {
            if let Some(code) = aux_guard(deps.env, 4243) {
                return Ok(Outcome::Exit(code));
            }
            let parsed = parse_args(mc.argv.clone(), deps.env)?;
            let Command::Aux(AuxCommand::PrepareEnv {
                wm_id,
                wm_cmdline,
                meta,
            }) = parsed.cli.command
            else {
                unreachable!()
            };
            run_with(deps, &ctx, &wm_id, &wm_cmdline, &meta)
        })
    }

    #[test]
    fn prepare_fixtures_match() {
        let bad: Vec<String> = session_fixture()["prepare"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(run_case)
            .collect();
        assert!(bad.is_empty(), "mismatches:\n{}", bad.join("\n"));
    }

    #[test]
    fn prepare_no_session_prints_vt_number_d029() {
        let case = session_fixture()["prepare"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "no_session")
            .unwrap();
        let bad = run_case(case);
        assert!(bad.is_empty(), "mismatches:\n{}", bad.join("\n"));
    }

    #[test]
    fn aux_vars_matches_python_layout() {
        let comp = Compositor {
            id: "sway".into(),
            id_unit_string: "sway".into(),
            bin_id: "sway".into(),
            desktop_names: vec!["sway".into()],
            ..Compositor::default()
        };
        assert_eq!(
            aux_vars(&comp, true, "m").unwrap(),
            "        # vars for plugins\n        __SELF_NAME__=uwsm\n        __WM_ID__=sway\n        __WM_ID_UNIT_STRING__=sway\n        __WM_BIN_ID__=sway\n        __WM_DESKTOP_NAMES__=sway\n        __WM_FIRST_DESKTOP_NAME__=sway\n        __WM_DESKTOP_NAMES_EXCLUSIVE__=false\n        __LOAD_PROFILE__=true\n        __OIFS__=\" \t\n\"\n        # random mark for environment dump at the end\n        __RANDOM_MARK__=m\n        # context marker for profile scripting\n        IN_UWSM_ENV_PRELOADER=true\n"
        );
    }

    #[test]
    fn dump_keeps_carriage_returns_d038() {
        let (env, _) = capture(|| parse_env_dump("A=x\ry\0B=1\r\n2"));
        assert_eq!(env["A"], "x\ry");
        assert_eq!(env["B"], "1\r\n2");
    }

    #[test]
    fn parse_env_dump_reports_python_repr() {
        let (env, c) = capture(|| parse_env_dump("A=1\0garbage\0it's\0_=/x\0"));
        assert_eq!(env, Env::from([("A".to_owned(), "1".to_owned())]));
        assert_eq!(
            c.stderr,
            "No value: ['garbage']!\nNo value: [\"it's\"]!\nNo value: ['_', '/x']!\nNo value: ['']!\n"
        );
    }
}
