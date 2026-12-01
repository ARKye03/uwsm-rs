//! Command line definition, matching python uwsm's argparse surface.
#![expect(
    clippy::doc_markdown,
    reason = "doc comments here are CLI help text, shown verbatim"
)]

use std::ffi::OsString;

use clap::{Arg, ArgAction, Args, CommandFactory, FromArgMatches, Parser, Subcommand, ValueEnum};

use crate::config::{BIN_NAME, PROJECT_VERSION};
use crate::misc::str2bool;

/// Universal Wayland Session Manager.
///
/// Launches arbitrary wayland compositor via a set of systemd user units to provide graphical user
/// session with environment management, XDG autostart support, scoped application launch helpers,
/// clean shutdown.
#[derive(Parser, Debug)]
#[command(
    name = BIN_NAME,
    version = PROJECT_VERSION,
    disable_version_flag = true,
    disable_help_subcommand = true,
    infer_long_args = true,
    subcommand_value_name = "subcommand",
    subcommand_help_heading = "Action subcommands",
    after_help = "See \"uwsm {subcommand} -h\" for further help on each subcommand.\n\nSee \"man uwsm\" for more detailed info on integration and operation."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Select default compositor entry
    #[command(
        long_about = "Invokes whiptail menu for selecting wayland-sessions Desktop Entries.",
        after_help = "Entries are selected from \"wayland-sessions\" XDG data hierarchy. Default selection is read from first encountered \"uwsm/default-id\" file in XDG Config hierarchy and system part of XDG Data hierarchy. When selected, choice is saved to user part of XDG Config hierarchy (\"${XDG_CONFIG_HOME}/uwsm/default-id\"). Nothing else is done."
    )]
    Select,
    /// Start compositor
    #[command(
        long_about = "Generates units for given compositor command line or Desktop Entry and starts compositor.",
        after_help = "Compositor should either put WAYLAND_DISPLAY var into systemd user service environment itself, or finalize its startup by running this:\n\n  uwsm finalize [VAR ...]\n\nOtherwise, the compositor's unit will terminate due to startup timeout."
    )]
    Start(StartArgs),
    /// Stop compositor
    #[command(long_about = "Stops compositor and optionally removes generated units.")]
    Stop(StopArgs),
    /// Export variables from compositor, notify systemd of unit startup.
    #[command(
        long_about = "For use inside compositor to export essential variables and complete compositor unit startup.",
        after_help = "Exports variables to systemd user manager: WAYLAND_DISPLAY, DISPLAY, and any optional variables mentioned by name as arguments, or listed whitespace-separated in UWSM_FINALIZE_VARNAMES environment var.\n\nVariables are also added to cleanup list to be unset during deactivation.\n\nIf all is well, sends startup notification to systemd user manager, so compositor unit is considered started and graphical-session.target can be declared reached."
    )]
    Finalize {
        /// Additional vars to export by name. Direct assignment "VAR_NAME=value" is also possible, but recommended only for creating flags for "UWSM_WAIT_VARNAMES" mechanism.
        #[arg(value_name = "VAR_NAME")]
        env_names: Vec<String>,
    },
    /// Application unit launcher
    #[command(
        long_about = "Launches application as a scope or service in specific slice.",
        after_help = "It is highly recommended to configure your compositor to launch apps via this command to fully utilize user-level systemd unit management.\nIt would not be prudent to accumulate app processes in compositor's unit."
    )]
    App(AppArgs),
    /// Performs state checks
    #[command(
        subcommand,
        long_about = "Performs a check, returns 0 if true, 1 if false.",
        after_help = "Use may-start checker to integrate startup into shell profile\nSee \"uwsm check may-start -h\"",
        disable_help_subcommand = true,
        subcommand_value_name = "checker",
        subcommand_help_heading = "Subcommands"
    )]
    Check(CheckCommand),
    /// Auxiliary functions
    #[command(
        subcommand,
        long_about = "Can only be called by systemd user manager, used in units Exec*= keys",
        disable_help_subcommand = true,
        subcommand_value_name = "subcommand",
        subcommand_help_heading = "Action subcommands"
    )]
    Aux(AuxCommand),
}

#[derive(Args, Debug)]
pub struct WmMeta {
    /// Names to fill XDG_CURRENT_DESKTOP with (:-separated). Existing var content is a starting point if no active session is running.
    #[arg(short = 'D', value_name = "name[:name...]", default_value = "")]
    pub desktop_names: String,
    /// Append desktop names set by -D to other sources (default).
    #[arg(short = 'a', conflicts_with = "desktop_names_exclusive")]
    append_desktop_names: bool,
    /// Use desktop names set by -D exclusively, discard other sources.
    #[arg(short = 'e')]
    pub desktop_names_exclusive: bool,
    /// Fancy name for compositor (filled from Desktop Entry by default).
    #[arg(short = 'N', value_name = "Name", default_value = "")]
    pub wm_name: String,
    /// Fancy description for compositor (filled from Desktop Entry by default).
    #[arg(short = 'C', value_name = "Comment", default_value = "")]
    pub wm_comment: String,
}

#[derive(ValueEnum, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UnitRung {
    #[default]
    Run,
    Home,
}

impl UnitRung {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Run => "run",
            Self::Home => "home",
        }
    }
}

#[derive(Args, Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one field per python argparse dest"
)]
pub struct StartArgs {
    /// Compositor command line. The first argument acts as an ID and should be either one of: executable name; Desktop Entry ID (optionally with ":"-delimited action ID); special value "select" or "default". If given as path, hardcode mode is implied.
    #[arg(value_name = "args", required = true)]
    pub wm_cmdline: Vec<OsString>,
    #[command(flatten)]
    pub meta: WmMeta,
    /// Generated unit/drop-in files destination (default: run, can be preset by UWSM_UNIT_RUNG env var).
    #[arg(short = 'U', value_enum)]
    unit_rung_arg: Option<UnitRung>,
    #[arg(skip)]
    pub unit_rung: UnitRung,
    /// Do not generate tweak drop-ins (can be preset by UWSM_TWEAKS=false env var).
    #[arg(short = 't', conflicts_with = "force_tweaks")]
    no_tweaks: bool,
    /// Generate tweak drop-ins (default).
    #[arg(short = 'T')]
    force_tweaks: bool,
    #[arg(skip)]
    pub tweaks: bool,
    /// Hardcode resulting command line (with path) to unit drop-ins.
    #[arg(short = 'F')]
    pub hardcode: bool,
    /// Seconds to wait for graphical.target in queue and warn if timed out (default: 60; negative to disable).
    #[arg(
        short = 'g',
        value_name = "S",
        default_value_t = 60,
        allow_negative_numbers = true,
        conflicts_with = "gst_abort_seconds"
    )]
    pub gst_warn_seconds: i64,
    /// Seconds to wait for graphical.target in queue and abort if timed out (takes precedence over -g, default: -1 (disabled)).
    #[arg(short = 'G', value_name = "S", default_value_t = -1, allow_negative_numbers = true)]
    pub gst_abort_seconds: i64,
    /// Only generate units, but do not start.
    #[arg(short = 'o')]
    pub only_generate: bool,
    /// Dry run, do not write or start anything.
    #[arg(short = 'n')]
    pub dry_run: bool,
}

/// `stop -r`: python `False` / `None` / `"marks"`.
#[derive(Debug, Default, PartialEq, Eq)]
pub enum RemoveUnits {
    #[default]
    No,
    All,
    Only(String),
}

#[derive(Args, Debug)]
pub struct StopArgs {
    /// Also remove unit files, all or only with specific mark(s) (compositor ID, "tweaks", "generic" as comma-separated list).
    #[arg(short = 'r', value_name = "compositor", num_args = 0..=1)]
    #[expect(
        clippy::option_option,
        reason = "absent / -r / -r marks are three distinct python values"
    )]
    remove_units_arg: Option<Option<String>>,
    #[arg(skip)]
    pub remove_units: RemoveUnits,
    /// Generated unit/drop-in files destination (default: run, can be preset by UWSM_UNIT_RUNG env var).
    #[arg(short = 'U', value_enum)]
    unit_rung_arg: Option<UnitRung>,
    #[arg(skip)]
    pub unit_rung: UnitRung,
    /// Dry run, do not stop or remove anything.
    #[arg(short = 'n')]
    pub dry_run: bool,
}

#[derive(ValueEnum, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AppUnitType {
    #[default]
    Scope,
    Service,
}

impl AppUnitType {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Scope => "scope",
            Self::Service => "service",
        }
    }
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Silent {
    Out,
    Err,
    Both,
}

impl Silent {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Out => "out",
            Self::Err => "err",
            Self::Both => "both",
        }
    }
}

#[derive(Args, Debug)]
pub struct AppArgs {
    /// Application command line. The first argument can be either one of: executable name or path; Desktop Entry ID (with optional ":"-delimited action ID); path to Desktop Entry file (with optional ":"-delimited action ID).
    #[arg(value_name = "args", required = true)]
    pub cmdline: Vec<OsString>,
    /// Slice selector: a(pp-graphical.slice), b(ackground-graphical.slice), s(ession-graphical.slice), or custom by full name (default: a)
    #[arg(short = 's', value_name = "{a,b,s,custom.slice}", default_value = "a")]
    pub slice_name: String,
    /// Type of unit to launch (default: scope, can be preset by UWSM_APP_UNIT_TYPE env var).
    #[arg(short = 't', value_enum)]
    app_unit_type_arg: Option<AppUnitType>,
    #[arg(skip)]
    pub app_unit_type: AppUnitType,
    /// Override app name (a substring in unit name).
    #[arg(short = 'a', value_name = "app_name", default_value = "")]
    pub app_name: String,
    /// Override the whole autogenerated unit name.
    #[arg(short = 'u', value_name = "unit_name", default_value = "")]
    pub unit_name: String,
    /// Unit Description.
    #[arg(short = 'd', value_name = "unit_description", default_value = "")]
    pub unit_description: String,
    /// Pass Unit property assignment.
    #[arg(short = 'p', value_name = "Property=value")]
    pub unit_properties: Option<Vec<String>>,
    /// Silence stdout, stderr, or both.
    #[arg(short = 'S', value_enum)]
    pub silent: Option<Silent>,
    /// Launch app in a terminal, or just a terminal if command is empty.
    #[arg(short = 'T')]
    pub terminal: bool,
    /// Unknown options between `-T` and `--`, passed to the terminal.
    #[arg(skip)]
    pub terminal_opts: Vec<String>,
    /// `--print-*` options between `-T` and `--`.
    #[arg(skip)]
    pub terminal_print_opts: Vec<String>,
}

#[derive(Subcommand, Debug)]
pub enum CheckCommand {
    /// Checks for active compositor
    #[command(
        long_about = "Checks for specific compositor or graphical-session*.target in general in active or activating state"
    )]
    IsActive {
        /// Specify compositor by executable or Desktop Entry (without arguments).
        wm: Option<String>,
        /// Show additional info.
        #[arg(short = 'v')]
        verbose: bool,
    },
    /// Checks for start conditions
    #[command(
        long_about = "Checks whether it is OK to launch a wayland session.",
        after_help = "Conditions:\n  - User's dbus is available\n  - Running from login shell\n  - System is at graphical.target\n  - User graphical-session*.target are not yet active\n  - Foreground and session's VT is among allowed (default: 1)\n\nThis command is essential for integrating startup into shell profile."
    )]
    MayStart(MayStartArgs),
}

#[derive(Args, Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one field per python argparse dest"
)]
pub struct MayStartArgs {
    /// VT numbers allowed for startup (default: 1; disable check: 0).
    #[arg(value_name = "N", default_values_t = [1])]
    pub vtnr: Vec<i64>,
    /// Show all failed tests.
    #[arg(short = 'v', conflicts_with = "quiet")]
    pub verbose: bool,
    /// Do not show anything.
    #[arg(short = 'q')]
    pub quiet: bool,
    /// Do not check for login shell.
    #[arg(short = 'i')]
    pub nologin: bool,
    /// Do not check for local session (allow remote).
    #[arg(short = 'r')]
    pub allow_remote: bool,
    /// Seconds to wait for graphical.target in queue (default: 60; 0 or less disables check).
    #[arg(
        short = 'g',
        value_name = "S",
        default_value_t = 60,
        allow_negative_numbers = true
    )]
    pub gst_seconds: i64,
}

#[derive(Subcommand, Debug)]
pub enum AuxCommand {
    /// Prepares environment (for wayland-wm-env@.service, wayland-session-pre@.target).
    #[command(
        long_about = "Prepares environment variables, loads into systemd user activation environment.",
        after_help = "Used in ExecStart in wayland-wm-env@.service for wayland-session-pre@.target, graphical-session-pre.target."
    )]
    PrepareEnv {
        /// Compositor ID.
        #[arg(value_name = "ID")]
        wm_id: String,
        /// Full Compositor command line.
        #[arg(value_name = "args")]
        wm_cmdline: Vec<OsString>,
        #[command(flatten)]
        meta: WmMeta,
    },
    /// Cleans up environment (for wayland-wm-env@.service, wayland-session-pre@.target).
    #[command(
        long_about = "Cleans up systemd user activation environment from previously loaded session-related variables.",
        after_help = "Used in ExecStop in wayland-wm-env@.service for wayland-session-pre@.target, graphical-session-pre.target."
    )]
    CleanupEnv,
    /// Executes binary with arguments or Desktop Entry (for wayland-wm@.service, wayland-session@.target).
    #[command(
        long_about = "Executes compositor command line or Desktop Entry.",
        after_help = "Used in ExecStart of wayland-wm@.service for wayland-session@.target, graphical-session.target."
    )]
    Exec {
        /// Compositor ID.
        #[arg(value_name = "ID")]
        wm_id: String,
        /// Full Compositor command line.
        #[arg(value_name = "args")]
        wm_cmdline: Vec<OsString>,
    },
    /// Waits for a PID to exit (for wayland-session-bindpid@.service).
    #[command(
        long_about = "Exits successfully when a process by given PID ends, or if it does not exist.",
        after_help = "Used in wayland-session-bindpid@.service as a shim for waitpid if it is unavailable."
    )]
    Waitpid {
        /// PID to wait for
        #[arg(value_name = "PID")]
        pid: i64,
    },
    /// Waits for WAYLAND_DISPLAY and optionally other vars (for wayland-session-waitenv.service, wayland-session@.target).
    #[command(
        long_about = "Exits successfully when WAYLAND_DISPLAY (and optionally other vars) appear in systemd user manager activation environment. Optional vars are read from command line and whitespace-separated UWSM_WAIT_VARNAMES var.",
        after_help = "Used in wayland-session-waitenv.service to delay activation of wayland-session@.target, graphical-session.target."
    )]
    Waitenv {
        /// Names of additional variables to wait for
        #[arg(value_name = "VAR_NAME")]
        env_names: Vec<String>,
    },
    /// Daemon for fast app argument generation.
    #[command(
        long_about = "Receives app arguments from a named pipe, returns shell code",
        after_help = "Receives app arguments via \"${XDG_RUNTIME_DIR}/uwsm-app-daemon-in\" pipe.\nReturns shell code to \"${XDG_RUNTIME_DIR}/uwsm-app-daemon-out\" pipe.\n\nArguments are expected to be \"\\0\"-delimited, leading \"\\0\" are stripped. One command is received per write+close.\n\nThe first argument determines the behavior:\n\n  app   the rest is processed the same as in \"uwsm app\"\n  ping  just \"pong\" is returned\n  stop  daemon is stopped"
    )]
    AppDaemon,
}

/// Parsed command line plus warnings about ignored env presets.
#[derive(Debug)]
pub struct Parsed {
    pub cli: Cli,
    pub warnings: Vec<String>,
}

/// Python's `app -T` pre-filter (`main.py:2007-2040`): with `-T` before any `--`, unknown
/// options after `-T` and before `--` are removed from `args` and returned as
/// `(terminal_requested, terminal_opts, terminal_print_opts)`.
fn extract_terminal_opts(args: &mut Vec<OsString>) -> (bool, Vec<String>, Vec<String>) {
    const KNOWN: [&str; 7] = ["-s", "-t", "-a", "-u", "-d", "-S", "-T"];
    let requested = args.first().is_some_and(|a| a == "app")
        && args[1..]
            .iter()
            .find(|a| *a == "-T" || *a == "--")
            .is_some_and(|a| a == "-T");
    let (mut opts, mut print_opts) = (Vec::new(), Vec::new());
    if !requested {
        return (false, opts, print_opts);
    }
    let mut capture = false;
    let mut kept = Vec::with_capacity(args.len());
    let mut rest = std::mem::take(args).into_iter();
    for arg in rest.by_ref() {
        if !capture && arg == "-T" {
            capture = true;
            kept.push(arg);
            continue;
        }
        if arg == "--" {
            kept.push(arg);
            break;
        }
        let is_opt = arg.as_encoded_bytes().starts_with(b"-") && !KNOWN.iter().any(|k| arg == *k);
        if capture && is_opt {
            let s = arg.to_string_lossy().into_owned();
            if s.starts_with("--print-") {
                print_opts.push(s);
            } else {
                opts.push(s);
            }
        } else {
            kept.push(arg);
        }
    }
    kept.extend(rest);
    *args = kept;
    (true, opts, print_opts)
}

/// argparse behavior clap lacks by default: a repeated option takes its last value, and
/// positionals accept values like `-1` (no option looks like a negative number).
fn argparse_like(cmd: clap::Command) -> clap::Command {
    let positionals: Vec<_> = cmd.get_positionals().map(|a| a.get_id().clone()).collect();
    let subcommands: Vec<_> = cmd
        .get_subcommands()
        .map(|s| s.get_name().to_string())
        .collect();
    let mut cmd = cmd.args_override_self(true);
    for id in positionals {
        cmd = cmd.mut_arg(id, |a| a.allow_negative_numbers(true));
    }
    for name in subcommands {
        cmd = cmd.mut_subcommand(name, argparse_like);
    }
    cmd
}

struct EnvDefaults {
    unit_rung: UnitRung,
    tweaks: bool,
    app_unit_type: AppUnitType,
}

/// Env-preset defaults, read in python's order whatever the subcommand.
fn env_defaults(env: &impl Fn(&str) -> Option<String>, warnings: &mut Vec<String>) -> EnvDefaults {
    let unit_rung = match env("UWSM_UNIT_RUNG").as_deref() {
        None | Some("run") => UnitRung::Run,
        Some("home") => UnitRung::Home,
        Some(other) => {
            warnings.push(format!(
                r#"invalid UWSM_UNIT_RUNG value "{other}" ignored and set to "run"."#
            ));
            UnitRung::Run
        }
    };
    let tweaks = match env("UWSM_TWEAKS") {
        None => true,
        Some(raw) => str2bool(&raw).unwrap_or_else(|| {
            warnings.push(format!(
                r#"Expected boolean value from UWSM_TWEAKS, got "{raw}", ignored and set to True."#
            ));
            true
        }),
    };
    let app_unit_type = match env("UWSM_APP_UNIT_TYPE").as_deref() {
        None | Some("scope") => AppUnitType::Scope,
        Some("service") => AppUnitType::Service,
        Some(other) => {
            warnings.push(format!(
                r#"invalid UWSM_APP_UNIT_TYPE value "{other}" ignored and set to "scope"."#
            ));
            AppUnitType::Scope
        }
    };
    EnvDefaults {
        unit_rung,
        tweaks,
        app_unit_type,
    }
}

/// Parses `args` (without the program name). Env presets are read through `env`.
///
/// # Errors
/// Usage errors (exit code 2) and help/version requests (exit code 0), as clap errors.
pub fn parse_args(
    mut args: Vec<OsString>,
    env: impl Fn(&str) -> Option<String>,
) -> Result<Parsed, clap::Error> {
    let mut warnings = Vec::new();
    let defaults = env_defaults(&env, &mut warnings);
    let (terminal_requested, terminal_opts, terminal_print_opts) = extract_terminal_opts(&mut args);

    let mut cmd = argparse_like(Cli::command()).arg(
        Arg::new("version")
            .short('v')
            .long("version")
            .action(ArgAction::Version)
            .help("print version and exit"),
    );
    if terminal_requested {
        cmd = cmd.mut_subcommand("app", |app| app.mut_arg("cmdline", |a| a.required(false)));
    }
    let matches =
        cmd.try_get_matches_from(std::iter::once(OsString::from(BIN_NAME)).chain(args))?;
    let mut cli = Cli::from_arg_matches(&matches)?;

    match &mut cli.command {
        Command::Start(a) => {
            a.unit_rung = a.unit_rung_arg.unwrap_or(defaults.unit_rung);
            a.tweaks = if a.no_tweaks {
                false
            } else {
                a.force_tweaks || defaults.tweaks
            };
        }
        Command::Stop(a) => {
            a.unit_rung = a.unit_rung_arg.unwrap_or(defaults.unit_rung);
            a.remove_units = match a.remove_units_arg.take() {
                None => RemoveUnits::No,
                Some(None) => RemoveUnits::All,
                Some(Some(marks)) => RemoveUnits::Only(marks),
            };
        }
        Command::App(a) => {
            a.app_unit_type = a.app_unit_type_arg.unwrap_or(defaults.app_unit_type);
            a.terminal_opts = terminal_opts;
            a.terminal_print_opts = terminal_print_opts;
        }
        _ => {}
    }
    Ok(Parsed { cli, warnings })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::collections::HashMap;

    fn os(v: &[OsString]) -> Vec<String> {
        v.iter().map(|s| s.to_string_lossy().into_owned()).collect()
    }

    fn meta(m: &WmMeta, ns: &mut serde_json::Map<String, Value>) {
        ns.insert("desktop_names".into(), json!(m.desktop_names));
        ns.insert(
            "desktop_names_exclusive".into(),
            json!(m.desktop_names_exclusive),
        );
        ns.insert("wm_name".into(), json!(m.wm_name));
        ns.insert("wm_comment".into(), json!(m.wm_comment));
    }

    fn namespace(cli: &Cli) -> Value {
        let mut ns = serde_json::Map::new();
        let mut put = |k: &str, v: Value| {
            ns.insert(k.to_string(), v);
        };
        match &cli.command {
            Command::Select => put("mode", json!("select")),
            Command::Start(a) => {
                put("mode", json!("start"));
                put("wm_cmdline", json!(os(&a.wm_cmdline)));
                put("unit_rung", json!(a.unit_rung.as_str()));
                put("tweaks", json!(a.tweaks));
                put("hardcode", json!(a.hardcode));
                put("gst_warn_seconds", json!(a.gst_warn_seconds));
                put("gst_abort_seconds", json!(a.gst_abort_seconds));
                put("only_generate", json!(a.only_generate));
                put("dry_run", json!(a.dry_run));
                meta(&a.meta, &mut ns);
            }
            Command::Stop(a) => {
                put("mode", json!("stop"));
                put(
                    "remove_units",
                    match &a.remove_units {
                        RemoveUnits::No => json!(false),
                        RemoveUnits::All => Value::Null,
                        RemoveUnits::Only(s) => json!(s),
                    },
                );
                put("unit_rung", json!(a.unit_rung.as_str()));
                put("dry_run", json!(a.dry_run));
            }
            Command::Finalize { env_names } => {
                put("mode", json!("finalize"));
                put("env_names", json!(env_names));
            }
            Command::App(a) => {
                put("mode", json!("app"));
                put("cmdline", json!(os(&a.cmdline)));
                put("slice_name", json!(a.slice_name));
                put("app_unit_type", json!(a.app_unit_type.as_str()));
                put("app_name", json!(a.app_name));
                put("unit_name", json!(a.unit_name));
                put("unit_description", json!(a.unit_description));
                put("unit_properties", json!(a.unit_properties));
                put("silent", json!(a.silent.map(Silent::as_str)));
                put("terminal", json!(a.terminal));
            }
            Command::Check(c) => {
                put("mode", json!("check"));
                match c {
                    CheckCommand::IsActive { wm, verbose } => {
                        put("checker", json!("is-active"));
                        put("wm", json!(wm));
                        put("verbose", json!(verbose));
                    }
                    CheckCommand::MayStart(m) => {
                        put("checker", json!("may-start"));
                        put("vtnr", json!(m.vtnr));
                        put("verbose", json!(m.verbose));
                        put("quiet", json!(m.quiet));
                        put("nologin", json!(m.nologin));
                        put("allow_remote", json!(m.allow_remote));
                        put("gst_seconds", json!(m.gst_seconds));
                    }
                }
            }
            Command::Aux(a) => {
                put("mode", json!("aux"));
                match a {
                    AuxCommand::PrepareEnv {
                        wm_id,
                        wm_cmdline,
                        meta: m,
                    } => {
                        put("aux_action", json!("prepare-env"));
                        put("wm_id", json!(wm_id));
                        put("wm_cmdline", json!(os(wm_cmdline)));
                        meta(m, &mut ns);
                    }
                    AuxCommand::CleanupEnv => put("aux_action", json!("cleanup-env")),
                    AuxCommand::Exec { wm_id, wm_cmdline } => {
                        put("aux_action", json!("exec"));
                        put("wm_id", json!(wm_id));
                        put("wm_cmdline", json!(os(wm_cmdline)));
                    }
                    AuxCommand::Waitpid { pid } => {
                        put("aux_action", json!("waitpid"));
                        put("pid", json!(pid));
                    }
                    AuxCommand::Waitenv { env_names } => {
                        put("aux_action", json!("waitenv"));
                        put("env_names", json!(env_names));
                    }
                    AuxCommand::AppDaemon => put("aux_action", json!("app-daemon")),
                }
            }
        }
        Value::Object(ns)
    }

    fn parse(argv: &[String], env: &HashMap<String, String>) -> Result<Parsed, clap::Error> {
        parse_args(argv.iter().map(OsString::from).collect(), |k| {
            env.get(k).cloned()
        })
    }

    #[derive(serde::Deserialize)]
    struct Case {
        argv: Vec<String>,
        env: HashMap<String, String>,
        exit: Option<i32>,
        parsed: Option<Value>,
        terminal_opts: Option<Vec<String>>,
        terminal_print_opts: Option<Vec<String>>,
    }

    #[test]
    fn argv_fixtures_match() {
        let cases: Vec<Case> =
            serde_json::from_str(include_str!("../tests/parity/fixtures/argv.json")).unwrap();
        let mut failures = Vec::new();
        for case in &cases {
            let got = parse(&case.argv, &case.env);
            let ok = match (&got, case.exit, &case.parsed) {
                (Err(e), Some(code), _) => e.exit_code() == code,
                (Ok(p), None, Some(want)) => {
                    let terminal = match &p.cli.command {
                        Command::App(a) => (a.terminal_opts.clone(), a.terminal_print_opts.clone()),
                        _ => (Vec::new(), Vec::new()),
                    };
                    namespace(&p.cli) == *want
                        && Some(&terminal.0) == case.terminal_opts.as_ref()
                        && Some(&terminal.1) == case.terminal_print_opts.as_ref()
                }
                _ => false,
            };
            if !ok {
                let got = match &got {
                    Ok(p) => namespace(&p.cli).to_string(),
                    Err(e) => format!("exit {}: {}", e.exit_code(), e.kind()),
                };
                failures.push(format!(
                    "{:?} {:?}\n  want {:?} {:?}\n  got  {got}",
                    case.argv, case.env, case.exit, case.parsed
                ));
            }
        }
        assert!(
            failures.is_empty(),
            "{} of {} cases differ:\n{}",
            failures.len(),
            cases.len(),
            failures.join("\n")
        );
    }

    #[test]
    fn interleaved_positionals_are_accepted_d002() {
        let argv: Vec<String> = ["app", "firefox", "-a", "x", "url"]
            .map(String::from)
            .into();
        let parsed = parse(&argv, &HashMap::new()).unwrap();
        let Command::App(a) = parsed.cli.command else {
            panic!("not app")
        };
        assert_eq!(
            (os(&a.cmdline), a.app_name.as_str()),
            (vec!["firefox".to_string(), "url".to_string()], "x")
        );
    }

    #[test]
    fn invalid_env_defaults_warn() {
        for (argv, key, val, want) in [
            (
                vec!["start", "x"],
                "UWSM_UNIT_RUNG",
                "bogus",
                r#"invalid UWSM_UNIT_RUNG value "bogus" ignored and set to "run"."#,
            ),
            (
                vec!["start", "x"],
                "UWSM_TWEAKS",
                "maybe",
                r#"Expected boolean value from UWSM_TWEAKS, got "maybe", ignored and set to True."#,
            ),
            (
                vec!["app", "x"],
                "UWSM_APP_UNIT_TYPE",
                "x",
                r#"invalid UWSM_APP_UNIT_TYPE value "x" ignored and set to "scope"."#,
            ),
        ] {
            let argv: Vec<String> = argv.into_iter().map(String::from).collect();
            let env = HashMap::from([(key.to_string(), val.to_string())]);
            assert_eq!(parse(&argv, &env).unwrap().warnings, [want]);
        }
    }
}
