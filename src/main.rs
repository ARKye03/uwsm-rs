use std::process::ExitCode;

use uwsm::cli::{AuxCommand, CheckCommand, Command, parse_args};
use uwsm::{cmd, output};

fn name(command: &Command) -> &'static str {
    match command {
        Command::Select => "select",
        Command::Start(_) => "start",
        Command::Stop(_) => "stop",
        Command::Finalize { .. } => "finalize",
        Command::App(_) => "app",
        Command::Check(CheckCommand::IsActive { .. }) => "check is-active",
        Command::Check(CheckCommand::MayStart(_)) => "check may-start",
        Command::Aux(AuxCommand::PrepareEnv { .. }) => "aux prepare-env",
        Command::Aux(AuxCommand::CleanupEnv) => "aux cleanup-env",
        Command::Aux(AuxCommand::Exec { .. }) => "aux exec",
        Command::Aux(AuxCommand::Waitpid { .. }) => "aux waitpid",
        Command::Aux(AuxCommand::Waitenv { .. }) => "aux waitenv",
        Command::Aux(AuxCommand::AppDaemon) => "aux app-daemon",
    }
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "same shape as the ported arms until every command is ported"
)]
fn not_ported(command: &Command) -> anyhow::Result<u8> {
    output::error(format_args!("uwsm: {} is not yet ported", name(command)));
    Ok(1)
}

fn dispatch(command: &Command) -> anyhow::Result<u8> {
    let env = |k: &str| std::env::var(k).ok();
    match command {
        Command::Select => cmd::select::run(),
        Command::Start(args) => cmd::start::run(args),
        Command::Stop(args) => cmd::stop::run(args),
        Command::Finalize { env_names } => cmd::finalize::run(env_names),
        Command::Check(CheckCommand::IsActive { wm, verbose }) => {
            cmd::is_active::run(wm.as_deref(), *verbose)
        }
        Command::Check(CheckCommand::MayStart(args)) => cmd::may_start::run(args),
        Command::Aux(aux) => {
            output::set_prefix(true);
            let ppid =
                rustix::process::getppid().map_or(0, |p| p.as_raw_nonzero().get().unsigned_abs());
            if let Some(code) = cmd::aux_guard(&env, ppid) {
                return Ok(code);
            }
            match aux {
                AuxCommand::Waitpid { pid } => cmd::waitpid::run(*pid),
                AuxCommand::Waitenv { env_names } => cmd::waitenv::run(env_names),
                AuxCommand::PrepareEnv {
                    wm_id,
                    wm_cmdline,
                    meta,
                } => cmd::prepare_env::run(wm_id, wm_cmdline, meta),
                AuxCommand::CleanupEnv => cmd::cleanup_env::run(),
                AuxCommand::Exec { wm_id, wm_cmdline } => cmd::exec::run(wm_id, wm_cmdline),
                AuxCommand::AppDaemon => not_ported(command),
            }
        }
        Command::App(a) => match cmd::app::run(a) {
            Ok(c) => Ok(c),
            Err(e) => {
                output::error_notify(&e);
                Ok(1)
            }
        },
    }
}

fn main() -> ExitCode {
    uwsm::dbus::register_notifier();
    if let Some(s) = std::env::var_os(cmd::exec::STAGE_VAR) {
        return ExitCode::from(cmd::exec::run_stage(&s));
    }
    if let Some(w) = output::debug_warning() {
        output::warning(w);
    }
    let parsed = match parse_args(std::env::args_os().skip(1).collect(), |k| {
        std::env::var(k).ok()
    }) {
        Ok(p) => p,
        Err(e) => e.exit(),
    };
    output::debug(format_args!("Args.parsed {:?}", parsed.cli));
    for warning in &parsed.warnings {
        output::warning(warning);
    }
    match dispatch(&parsed.cli.command) {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            output::error(e);
            ExitCode::FAILURE
        }
    }
}
