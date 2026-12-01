use std::process::ExitCode;

use uwsm::cli::{AuxCommand, CheckCommand, Command, parse_args};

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

fn main() -> ExitCode {
    let parsed = match parse_args(std::env::args_os().skip(1).collect(), |k| {
        std::env::var(k).ok()
    }) {
        Ok(p) => p,
        Err(e) => e.exit(),
    };
    // shortcut: plain eprintln output, replaced by misc print_* port in plan 2.
    for warning in &parsed.warnings {
        eprintln!("Warning: {warning}");
    }
    eprintln!("uwsm: {} is not yet ported", name(&parsed.cli.command));
    ExitCode::FAILURE
}
