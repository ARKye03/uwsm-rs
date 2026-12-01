//! Command implementations and their shared seams.

pub mod app;
pub mod app_daemon;
pub mod cleanup_env;
pub mod exec;
pub mod finalize;
pub mod is_active;
pub mod login;
pub mod may_start;
pub mod prepare_env;
pub mod select;
pub mod start;
pub mod stop;
#[cfg(test)]
pub(crate) mod testutil;
pub mod waitenv;
pub mod waitpid;

use std::ffi::OsString;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use crate::dbus::SystemdManager;
use crate::env::{Env, os_env};
use crate::misc::{py_strip, random_hex, shlex_join};
use crate::output;
use crate::xdg::{BaseDirs, XdgError};

/// What a command core decided: exit with a code, or exec a program.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Exit(u8),
    Exec(ExecSpec),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ExecSpec {
    pub argv: Vec<OsString>,
    pub env: Vec<(String, String)>,
    pub env_remove: Vec<String>,
}

/// Replaces the process; returns only on failure.
#[must_use]
pub fn exec(spec: &ExecSpec) -> std::io::Error {
    let Some((prog, args)) = spec.argv.split_first() else {
        return std::io::Error::other("empty command line");
    };
    let mut cmd = Command::new(prog);
    cmd.args(args).envs(spec.env.iter().map(|(k, v)| (k, v)));
    for k in &spec.env_remove {
        cmd.env_remove(k);
    }
    cmd.exec()
}

/// Python `subprocess.run` result: exit code, or `-signal`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ProcOutput {
    pub status: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Inputs of the autoready re-exec stage of `aux exec`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Autoready {
    pub mainpid: u32,
    pub id: String,
    pub id_unit_string: String,
    pub env_pre: Env,
}

/// Process-level side effects of commands.
pub trait Host {
    fn os_env(&self) -> Env;
    fn fg_vt(&self) -> Option<u32>;
    /// # Errors
    /// Login UID unknown.
    fn login_uid(&self) -> Result<u32, String>;
    /// # Errors
    /// Spawn failure.
    fn capture(&self, argv: &[OsString], env: &Env) -> std::io::Result<ProcOutput>;
    /// # Errors
    /// Spawn failure or non-zero exit, as text.
    fn run_checked(&self, argv: &[String]) -> Result<(), String>;
    fn random_mark(&self) -> String;
    fn pid(&self) -> u32;
    fn monotonic(&self) -> Duration;
    /// # Errors
    /// `kill(2)` failure.
    fn kill_term(&self, pid: u32) -> std::io::Result<()>;
    /// # Errors
    /// Spawn failure.
    fn spawn_autoready(&self, spec: &Autoready) -> std::io::Result<()>;
}

pub struct RealHost;

static START: LazyLock<Instant> = LazyLock::new(Instant::now);

impl Host for RealHost {
    fn os_env(&self) -> Env {
        os_env()
    }
    fn fg_vt(&self) -> Option<u32> {
        login::get_fg_vt()
    }
    fn login_uid(&self) -> Result<u32, String> {
        login::login_uid()
    }
    fn capture(&self, argv: &[OsString], env: &Env) -> std::io::Result<ProcOutput> {
        let Some((program, rest)) = argv.split_first() else {
            return Err(std::io::Error::other("empty command line"));
        };
        let out = Command::new(program)
            .args(rest)
            .env_clear()
            .envs(env)
            .stdin(Stdio::inherit())
            .output()?;
        let status = out
            .status
            .code()
            .or_else(|| out.status.signal().map(|s| -s))
            .unwrap_or_default();
        Ok(ProcOutput {
            status,
            stdout: out.stdout,
            stderr: out.stderr,
        })
    }
    fn run_checked(&self, argv: &[String]) -> Result<(), String> {
        let Some((program, rest)) = argv.split_first() else {
            return Err("empty command line".to_owned());
        };
        let status = Command::new(program)
            .args(rest)
            .status()
            .map_err(|e| e.to_string())?;
        match status.code() {
            Some(0) => Ok(()),
            code => Err(format!(
                "Command '{}' returned non-zero exit status {}.",
                shlex_join(argv),
                code.or_else(|| status.signal().map(|s| -s))
                    .unwrap_or_default()
            )),
        }
    }
    fn random_mark(&self) -> String {
        random_hex(16)
    }
    fn pid(&self) -> u32 {
        std::process::id()
    }
    fn monotonic(&self) -> Duration {
        START.elapsed()
    }
    fn kill_term(&self, pid: u32) -> std::io::Result<()> {
        let pid = i32::try_from(pid)
            .ok()
            .and_then(rustix::process::Pid::from_raw)
            .ok_or_else(|| std::io::Error::other("invalid pid"))?;
        Ok(rustix::process::kill_process(
            pid,
            rustix::process::Signal::TERM,
        )?)
    }
    fn spawn_autoready(&self, spec: &Autoready) -> std::io::Result<()> {
        exec::spawn_intermediate(spec)
    }
}

/// Everything a command core reaches outside itself.
pub struct Deps<'a, B: SystemdManager + login::Logind, H: Host> {
    pub session: &'a B,
    pub system: &'a B,
    pub host: &'a H,
    pub runtime_dir: Option<&'a Path>,
    pub dirs: &'a BaseDirs,
    pub env: &'a dyn Fn(&str) -> Option<String>,
}

impl<B: SystemdManager + login::Logind, H: Host> Deps<'_, B, H> {
    /// `$XDG_RUNTIME_DIR`; an empty value is kept.
    ///
    /// # Errors
    /// `NoRuntimeDir` when unset.
    pub fn runtime_dir(&self) -> Result<&Path, XdgError> {
        self.runtime_dir.ok_or(XdgError::NoRuntimeDir)
    }
}

/// Aux actions run only as children of the systemd user manager.
pub fn aux_guard(env: &dyn Fn(&str) -> Option<String>, ppid: u32) -> Option<u8> {
    let manager_pid = env("MANAGERPID").map_or(Some(0), |v| py_strip(&v).parse::<i64>().ok());
    output::debug(format_args!("manager_pid: {manager_pid:?}, ppid: {ppid}"));
    match manager_pid {
        Some(m) if m != 0 && m == i64::from(ppid) => None,
        _ => {
            output::error("Aux actions can only be run by systemd user manager!");
            Some(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::capture;

    #[test]
    fn aux_guard_rejects_unset_and_mismatched_manager_pid() {
        let (r, c) = capture(|| aux_guard(&|_| None, 10));
        assert_eq!(r, Some(1));
        assert_eq!(
            c.stderr,
            "Aux actions can only be run by systemd user manager!\n"
        );
        assert_eq!(aux_guard(&|_| Some("10".into()), 10), None);
        let (r, _) = capture(|| aux_guard(&|_| Some("x".into()), 10));
        assert_eq!(r, Some(1));
    }

    #[test]
    fn runtime_dir_missing_is_python_keyerror_text() {
        let bus = crate::dbus::fake::FakeBus::default();
        let host = testutil::FakeHost::default();
        let dirs = crate::xdg::BaseDirs::from_env(|_| None);
        let deps = Deps {
            session: &bus,
            system: &bus,
            host: &host,
            runtime_dir: None,
            dirs: &dirs,
            env: &|_| None,
        };
        assert_eq!(
            deps.runtime_dir().unwrap_err().to_string(),
            "'XDG_RUNTIME_DIR'"
        );
    }

    #[test]
    fn children_start_with_default_sigpipe_d036() {
        let argv: Vec<OsString> = ["/bin/sh", "-c", "grep ^SigIgn: /proc/self/status"]
            .map(OsString::from)
            .to_vec();
        let out = RealHost
            .capture(
                &argv,
                &Env::from([("PATH".to_owned(), "/usr/bin:/bin".to_owned())]),
            )
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        let mask =
            u64::from_str_radix(text.trim().trim_start_matches("SigIgn:").trim(), 16).unwrap();
        assert_eq!(mask & (1 << 12), 0, "{text}");
    }

    #[test]
    fn real_host_capture_reports_signal_as_negative_status() {
        let argv: Vec<OsString> = ["sh", "-c", "kill -TERM $$"].map(OsString::from).to_vec();
        assert_eq!(RealHost.capture(&argv, &Env::new()).unwrap().status, -15);
    }
}
