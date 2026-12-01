mod bench;
mod install;
mod render;

use std::process::Command;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(about = "uwsm build tasks")]
struct Cli {
    #[command(subcommand)]
    task: Task,
}

#[derive(Subcommand)]
enum Task {
    /// Check formatting and run clippy with warnings denied
    Lint,
    /// Run the workspace test suite
    Test,
    /// Build and install the package (layout and options match the old meson build)
    Install(Box<install::InstallOpts>),
    /// Time `uwsm app -- true` startup (never fails on a slow result)
    BenchApp {
        /// Timed runs per binary
        #[arg(long, default_value_t = 50)]
        runs: u32,
        /// Also time this command, e.g. the Python uwsm
        #[arg(long)]
        compare: Option<String>,
    },
}

fn cargo(args: &[&str]) -> Result<()> {
    let status = Command::new(env!("CARGO")).args(args).status()?;
    if !status.success() {
        bail!("cargo {} failed: {status}", args.join(" "));
    }
    Ok(())
}

fn main() -> Result<()> {
    match Cli::parse().task {
        Task::Lint => {
            cargo(&["fmt", "--all", "--check"])?;
            cargo(&[
                "clippy",
                "--workspace",
                "--all-targets",
                "--all-features",
                "--locked",
                "--",
                "-D",
                "warnings",
            ])
        }
        Task::Test => cargo(&["test", "--workspace", "--locked"]),
        Task::Install(opts) => install::install(&opts),
        Task::BenchApp { runs, compare } => bench::bench_app(runs, compare.as_deref()),
    }
}
