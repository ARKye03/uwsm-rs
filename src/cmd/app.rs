//! `uwsm app`: launch commands and desktop entries in systemd scopes or services.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;

use crate::cli::{AppArgs, AppUnitType, Silent};
use crate::dbus::{DbusError, DbusInteractions, Level};
use crate::entry::{
    Context, DesktopEntry, EntryArgs, EntryError, MainArg, Terminal, check_entry_basic,
    entry_action_keys, entry_expand_str, entry_parser_by_ids, find_entries, find_terminal_entry,
    gen_entry_args,
};
use crate::env::SESSION_SPECIFIC;
use crate::escape::simple_systemd_escape;
use crate::misc::{py_normpath, random_hex, sane_split, shlex_join};
use crate::output;
use crate::xdg::which_in;

pub const DESKTOP_ENTRY_VARS: [&str; 13] = [
    "DESKTOP_ENTRY_ID",
    "DESKTOP_ENTRY_PATH",
    "DESKTOP_ENTRY_NAME",
    "DESKTOP_ENTRY_NAME_L",
    "DESKTOP_ENTRY_COMMENT",
    "DESKTOP_ENTRY_COMMENT_L",
    "DESKTOP_ENTRY_GENERICNAME",
    "DESKTOP_ENTRY_GENERICNAME_L",
    "DESKTOP_ENTRY_ICON",
    "DESKTOP_ENTRY_ACTION",
    "DESKTOP_ENTRY_ACTION_NAME",
    "DESKTOP_ENTRY_ACTION_NAME_L",
    "DESKTOP_ENTRY_ACTION_ICON",
];

/// One `systemd-run` argv, or one per instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Launch {
    Single(Vec<OsString>),
    PerInstance(Vec<Vec<OsString>>),
}

/// Inputs of `build` that tests vary.
pub trait AppHost {
    fn var(&self, name: &str) -> Option<String>;
    /// (`DefaultStandardOutput`, `DefaultStandardError`) of the user manager.
    ///
    /// # Errors
    /// D-Bus failures.
    fn default_std_streams(&self) -> Result<(String, String), AppError>;
    fn unit_suffix(&mut self) -> String;
}

#[derive(Debug, Default)]
pub struct ProcessHost;

impl AppHost for ProcessHost {
    fn var(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }
    fn default_std_streams(&self) -> Result<(String, String), AppError> {
        let mut p = DbusInteractions::new(Level::Session)
            .get_systemd_properties(&["DefaultStandardOutput", "DefaultStandardError"])?;
        let mut take = |k: &str| {
            p.remove(k)
                .map(|v| String::try_from(v).unwrap_or_default())
                .unwrap_or_default()
        };
        Ok((take("DefaultStandardOutput"), take("DefaultStandardError")))
    }
    fn unit_suffix(&mut self) -> String {
        random_hex(8)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("Expected systemd unit property assignment, got: \"{0}\"")]
    BadProperty(String),
    #[error("Command not found: \"{0}\"")]
    CommandNotFound(String),
    #[error("Invalid slice name: {0}!")]
    InvalidSlice(String),
    #[error("Only \".{0}\" is supported as unit suffix for {0} unit type")]
    UnitSuffix(&'static str),
    #[error("Unit name is too long ({len} > 255): {name}")]
    UnitNameTooLong { len: usize, name: String },
    #[error("Failed to parse entry \"{id}\" from \"{path}\"!")]
    EntryParse { id: String, path: String },
    #[error("Desktop entry not found: \"{0}\"")]
    EntryNotFound(String),
    #[error("\"Path\" requested by entry \"{id}\" is not a directory: \"{path}\"")]
    WorkdirNotDir { id: String, path: String },
    #[error(transparent)]
    Entry(#[from] EntryError),
    #[error(transparent)]
    Dbus(#[from] DbusError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Everything the plain launch path needs; entries and instances fill it first.
#[derive(Clone, Debug, Default)]
struct Plan {
    cmdline: Vec<OsString>,
    terminal: bool,
    app_name: String,
    unit_name: String,
    description: String,
    props: Vec<String>,
    workdir: Option<String>,
}

fn basename(s: &OsStr) -> String {
    let b = s.as_bytes();
    String::from_utf8_lossy(b.rsplit(|&c| c == b'/').next().unwrap_or_default()).into_owned()
}

/// Cuts an escaped unit-name part to fit `limit` (python `app` Q3): a `\xNN` that
/// doesn't fit ends the part, plain text is cut.
fn cut(part: &str, mut l_check: usize, limit: usize) -> String {
    let b = part.as_bytes();
    let mut frags: Vec<&str> = Vec::new();
    let (mut start, mut i) = (0, 0);
    while i < b.len() {
        if b[i] == b'\\' && b.get(i + 1) == Some(&b'x') && i + 4 <= b.len() {
            frags.push(&part[start..i]);
            frags.push(&part[i..i + 4]);
            i += 4;
            start = i;
        } else {
            i += 1;
        }
    }
    frags.push(&part[start..]);
    let mut out = String::new();
    for f in frags {
        if f.len() + l_check < limit {
            out.push_str(f);
            l_check += f.len();
        } else {
            if !f.starts_with("\\x") {
                out.push_str(&f[..limit.saturating_sub(l_check).min(f.len())]);
            }
            break;
        }
    }
    out
}

fn which_cwd(ctx: &Context, cmd: &OsStr) -> bool {
    let cmd = if cmd.as_bytes().contains(&b'/') {
        ctx.cwd.join(cmd).into_os_string()
    } else {
        cmd.to_owned()
    };
    which_in(&cmd, ctx.path.as_deref()).is_some()
}

/// The terminal part of the argv: terminal Exec, options, execarg (python `app` Q12–Q15).
fn terminal_argv(
    args: &AppArgs,
    ctx: &Context,
    cache: &mut Option<Terminal>,
    cmdline: &mut Vec<OsString>,
    app_name: &mut String,
    description: &mut String,
) -> Result<Vec<String>, AppError> {
    if cache.is_none() {
        *cache = Some(find_terminal_entry(ctx)?);
    }
    let Some(t) = cache.as_ref() else {
        return Ok(Vec::new());
    };
    let e = &t.entry;
    let mut out = entry_action_keys(e, t.entry_action_id.as_deref())?.exec;
    let key = |names: [&str; 2]| {
        names
            .into_iter()
            .find(|k| e.has_key(k))
            .map(|k| e.get(k).to_owned())
    };
    let execarg_raw = [
        "TerminalArgExec",
        "X-TerminalArgExec",
        "ExecArg",
        "X-ExecArg",
    ]
    .into_iter()
    .find(|k| e.has_key(k))
    .map(|k| e.get(k).to_owned())
    .or_else(|| t.default_execargs.get(&t.entry_id).cloned())
    .unwrap_or_else(|| "-e".to_owned());
    let mut execarg: Vec<String> = if execarg_raw.is_empty() {
        Vec::new()
    } else {
        vec![entry_expand_str(&execarg_raw)]
    };
    for opt in &args.terminal_opts {
        let names = if opt.starts_with("--app-id=") {
            ["TerminalArgAppId", "X-TerminalArgAppId"]
        } else if opt.starts_with("--title=") {
            ["TerminalArgTitle", "X-TerminalArgTitle"]
        } else if opt.starts_with("--dir=") {
            ["TerminalArgDir", "X-TerminalArgDir"]
        } else {
            if opt == "--hold"
                && let Some(v) = key(["TerminalArgHold", "X-TerminalArgHold"])
            {
                out.push(v);
            }
            continue;
        };
        let k = key(names).unwrap_or_default();
        let value = opt.split_once('=').map_or("", |(_, v)| v);
        if k.ends_with('=') {
            out.push(format!("{k}{value}"));
        } else if !k.is_empty() {
            out.push(k);
            out.push(value.to_owned());
        }
    }
    if cmdline.len() > 1 {
        let first = cmdline[0].to_string_lossy();
        if (execarg.len() == 1 && first == execarg[0]) || first == "-e" {
            cmdline.remove(0);
        }
    }
    if cmdline.is_empty() || (cmdline.len() == 1 && cmdline[0] == "--") {
        if app_name.is_empty() {
            stem(&t.entry_id).clone_into(app_name);
        }
        if description.is_empty() {
            *description = [
                entry_expand_str(e.name()),
                entry_expand_str(e.generic_name()),
            ]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" - ");
        }
        cmdline.clear();
        execarg.clear();
    }
    out.extend(execarg);
    Ok(out)
}

/// The plain launch path (python `app` after the entry branch).
#[expect(clippy::too_many_lines, reason = "one block per python app step")]
#[expect(
    clippy::case_sensitive_file_extension_comparisons,
    reason = "python str.endswith"
)]
fn plain(
    p: Plan,
    args: &AppArgs,
    silent: Option<Silent>,
    ctx: &Context,
    host: &mut impl AppHost,
    term_cache: &mut Option<Terminal>,
) -> Result<Vec<OsString>, AppError> {
    let Plan {
        mut cmdline,
        terminal,
        mut app_name,
        mut unit_name,
        mut description,
        props,
        workdir,
    } = p;
    let terminal_argv = if terminal {
        terminal_argv(
            args,
            ctx,
            term_cache,
            &mut cmdline,
            &mut app_name,
            &mut description,
        )?
    } else {
        Vec::new()
    };
    if description.is_empty() {
        description = match cmdline.first() {
            Some(first) => {
                if app_name.is_empty() {
                    basename(first)
                } else {
                    app_name.clone()
                }
            }
            None => format!("App launched by {}", crate::config::BIN_NAME),
        };
    }
    if let Some(first) = cmdline.first()
        && !which_cwd(ctx, first)
    {
        return Err(AppError::CommandNotFound(
            first.to_string_lossy().into_owned(),
        ));
    }
    let slice = match args.slice_name.as_str() {
        "a" => "app-graphical.slice".to_owned(),
        "b" => "background-graphical.slice".to_owned(),
        "s" => "session-graphical.slice".to_owned(),
        s if s.ends_with(".slice") => s.to_owned(),
        s => return Err(AppError::InvalidSlice(s.to_owned())),
    };
    let unit_type = args.app_unit_type.as_str();
    if unit_name.is_empty() {
        // an empty XDG_CURRENT_DESKTOP names units after uwsm (D-039)
        let xcd = host
            .var("XDG_CURRENT_DESKTOP")
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "uwsm".to_owned());
        let mut desktop = simple_systemd_escape(
            sane_split(&xcd, ':').first().copied().unwrap_or_default(),
            false,
        );
        let cmd_src = if app_name.is_empty() {
            cmdline.first().map(|c| basename(c)).unwrap_or_default()
        } else {
            app_name.clone()
        };
        let mut cmd = simple_systemd_escape(&cmd_src, false);
        let l_static = 15 + unit_type.len();
        if l_static + desktop.len() > 127 {
            desktop = cut(&desktop, l_static, 127);
        }
        if l_static + desktop.len() + cmd.len() > 255 {
            cmd = cut(&cmd, l_static + desktop.len(), 255);
        }
        let suffix = host.unit_suffix();
        unit_name = if unit_type == "scope" {
            format!("app-{desktop}-{cmd}-{suffix}.scope")
        } else {
            format!("app-{desktop}-{cmd}@{suffix}.service")
        };
    } else {
        if !unit_name.ends_with(&format!(".{unit_type}")) {
            return Err(AppError::UnitSuffix(unit_type));
        }
        let len = unit_name.chars().count();
        if len > 255 {
            return Err(AppError::UnitNameTooLong {
                len,
                name: unit_name,
            });
        }
    }
    let mut run: Vec<OsString> = vec!["systemd-run".into(), "--user".into()];
    if unit_type == "scope" {
        run.push("--scope".into());
    } else {
        run.push("--property=Type=exec".into());
        run.push("--property=ExitType=cgroup".into());
        for var in SESSION_SPECIFIC {
            if let Some(v) = host.var(var).filter(|v| !v.is_empty()) {
                run.push(format!("--setenv={var}={v}").into());
            }
        }
        match silent {
            Some(Silent::Out) => {
                run.push("--property=StandardOutput=null".into());
                let (out, err) = host.default_std_streams()?;
                if err == "inherit" {
                    run.push(format!("--property=StandardError={out}").into());
                }
            }
            Some(Silent::Err) => run.push("--property=StandardError=null".into()),
            Some(Silent::Both) => {
                run.push("--property=StandardOutput=null".into());
                run.push("--property=StandardError=null".into());
            }
            None => {}
        }
    }
    run.extend(props.iter().map(|p| format!("--property={p}").into()));
    run.push(format!("--slice={slice}").into());
    run.push(format!("--unit={unit_name}").into());
    run.push(format!("--description={description}").into());
    run.push("--quiet".into());
    run.push("--collect".into());
    run.push(
        workdir
            .map_or_else(
                || "--same-dir".to_owned(),
                |w| format!("--working-directory={w}"),
            )
            .into(),
    );
    run.push("--".into());
    run.extend(terminal_argv.into_iter().map(OsString::from));
    run.extend(cmdline);
    Ok(run)
}

/// Turns parsed `app` arguments into the final `systemd-run` argv (python
/// `app(..., return_cmdline=True)`).
///
/// # Errors
/// See `AppError`.
pub fn build(
    args: &AppArgs,
    silent: Option<Silent>,
    ctx: &Context,
    host: &mut impl AppHost,
) -> Result<Launch, AppError> {
    let props: Vec<String> = args.unit_properties.clone().unwrap_or_default();
    if let Some(bad) = props.iter().find(|p| !p.contains('=')) {
        return Err(AppError::BadProperty(bad.clone()));
    }
    let main_arg = MainArg::parse(ctx, args.cmdline.first().map(OsString::as_os_str))?;
    if main_arg.path.is_some() {
        main_arg.check_path(ctx)?;
    }
    let mut plan = Plan {
        cmdline: args.cmdline.clone(),
        terminal: args.terminal,
        app_name: args.app_name.clone(),
        unit_name: args.unit_name.clone(),
        description: args.unit_description.clone(),
        props,
        workdir: None,
    };
    if main_arg.entry_id.is_some() {
        return entry_launch(&main_arg, plan, args, silent, ctx, host);
    }
    let var = |k: &str| host.var(k).filter(|v| !v.is_empty());
    if plan.app_name.is_empty()
        && let Some(id) = var("DESKTOP_ENTRY_ID")
    {
        id.strip_suffix(".desktop")
            .unwrap_or(&id)
            .clone_into(&mut plan.app_name);
    }
    if let Some(path) = var("DESKTOP_ENTRY_PATH") {
        let abs = py_normpath(ctx.cwd.join(&path).as_os_str());
        plan.props
            .push(format!("SourcePath={}", abs.to_string_lossy()));
    }
    if plan.description.is_empty() {
        let name = var("DESKTOP_ENTRY_NAME_L").or_else(|| var("DESKTOP_ENTRY_NAME"));
        let generic =
            var("DESKTOP_ENTRY_GENERICNAME_L").or_else(|| var("DESKTOP_ENTRY_GENERICNAME"));
        plan.description = [name, generic]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" - ");
    }
    Ok(Launch::Single(plain(
        plan, args, silent, ctx, host, &mut None,
    )?))
}

fn exec_error(e: &std::io::Error, program: &OsStr) -> anyhow::Error {
    anyhow::anyhow!("{e}: \"{}\"", program.to_string_lossy())
}

fn command(argv: &[OsString], scope_silent: Option<Silent>) -> std::process::Command {
    use std::process::Stdio;
    let mut cmd = std::process::Command::new(&argv[0]);
    cmd.args(&argv[1..]);
    for v in DESKTOP_ENTRY_VARS {
        cmd.env_remove(v);
    }
    if let Some(s) = scope_silent {
        if matches!(s, Silent::Out | Silent::Both) {
            output::debug("silencing scope stdout");
            cmd.stdout(Stdio::null());
        }
        if matches!(s, Silent::Err | Silent::Both) {
            output::debug("silencing scope stderr");
            cmd.stderr(Stdio::null());
        }
    }
    cmd
}

/// Runs `uwsm app`: execs `systemd-run`, or spawns one per instance and reports each exit.
///
/// # Errors
/// Launch planning failures and spawn/exec errors.
pub fn run(args: &AppArgs) -> anyhow::Result<u8> {
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    output::set_prefix(true);
    let scope_silent = args
        .silent
        .filter(|_| args.app_unit_type == AppUnitType::Scope);
    match build(args, args.silent, &Context::current(), &mut ProcessHost)? {
        Launch::Single(line) => Err(exec_error(&command(&line, scope_silent).exec(), &line[0])),
        Launch::PerInstance(launches) => {
            let mut children = Vec::new();
            for line in &launches {
                children.push(Some(
                    command(line, scope_silent)
                        .spawn()
                        .map_err(|e| exec_error(&e, &line[0]))?,
                ));
            }
            let mut failed = false;
            while children.iter().any(Option::is_some) {
                for (slot, line) in children.iter_mut().zip(&launches) {
                    let Some(child) = slot else { continue };
                    let Some(status) = child.try_wait()? else {
                        continue;
                    };
                    *slot = None;
                    let rc = status
                        .code()
                        .unwrap_or_else(|| -status.signal().unwrap_or(0));
                    let cmdline: Vec<String> = line
                        .iter()
                        .skip_while(|a| *a != "--")
                        .skip(1)
                        .map(|a| a.to_string_lossy().into_owned())
                        .collect();
                    let msg = format!(
                        "systemd-run for \"{}\" returned {rc}.",
                        shlex_join(&cmdline)
                    );
                    if rc == 0 {
                        output::normal(msg);
                    } else {
                        failed = true;
                        output::error_notify(msg);
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Ok(u8::from(failed))
        }
    }
}

/// python `os.path.splitext(s)[0]`
fn stem(s: &str) -> &str {
    match s.rsplit_once('.') {
        Some((head, _)) if !head.trim_start_matches('.').is_empty() => head,
        _ => s,
    }
}

/// The desktop entry branch; instances share everything but their arguments and skip the
/// `DESKTOP_ENTRY_*` block (D-041).
fn entry_launch(
    main_arg: &MainArg,
    mut plan: Plan,
    args: &AppArgs,
    silent: Option<Silent>,
    ctx: &Context,
    host: &mut impl AppHost,
) -> Result<Launch, AppError> {
    let mut term_cache: Option<Terminal> = None;
    let id = main_arg.entry_id.clone().unwrap_or_default();
    let action = main_arg.entry_action.as_deref();
    let entry = if let Some(path) = &main_arg.path {
        let e = DesktopEntry::load(path, &ctx.langs).map_err(|_| AppError::EntryParse {
            id: id.clone(),
            path: path.display().to_string(),
        })?;
        check_entry_basic(ctx, &e, action)?;
        e
    } else {
        find_entries(ctx, "applications", None, &[], |eid, p| {
            entry_parser_by_ids(ctx, eid, p, &id, action)
        })?
        .into_iter()
        .next()
        .ok_or_else(|| {
            AppError::EntryNotFound(
                args.cmdline
                    .first()
                    .map(|c| c.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            )
        })?
    };
    let source = py_normpath(ctx.cwd.join(entry.filename()).as_os_str());
    plan.props
        .push(format!("SourcePath={}", source.to_string_lossy()));
    if entry.terminal() {
        plan.terminal = true;
    }
    let workdir = entry.path();
    if !workdir.is_empty() {
        if !ctx.cwd.join(workdir).is_dir() {
            return Err(AppError::WorkdirNotDir {
                id,
                path: workdir.to_owned(),
            });
        }
        plan.workdir = Some(workdir.to_owned());
    }
    if plan.app_name.is_empty() {
        stem(&id).clone_into(&mut plan.app_name);
    }
    if plan.description.is_empty() {
        let name = entry_expand_str(entry.name());
        let generic = entry_expand_str(entry.generic_name());
        plan.description = if !generic.is_empty() && generic != name {
            format!("{name} - {generic}")
        } else {
            name
        };
    }
    let (cmd, entry_args) = gen_entry_args(
        &entry,
        args.cmdline.get(1..).unwrap_or_default(),
        action,
        &ctx.cwd,
    )?;
    match entry_args {
        EntryArgs::Single(rest) => {
            plan.cmdline = std::iter::once(OsString::from(cmd)).chain(rest).collect();
            Ok(Launch::Single(plain(
                plan,
                args,
                silent,
                ctx,
                host,
                &mut term_cache,
            )?))
        }
        EntryArgs::PerInstance(instances) => {
            if !plan.unit_name.is_empty() {
                let base = entry
                    .filename()
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                output::warning(format_args!(
                    "Dropping unit name \"{}\" because entry \"{base}\" requires multiple instances for given arguments.",
                    plan.unit_name
                ));
                plan.unit_name.clear();
            }
            let mut out = Vec::with_capacity(instances.len());
            for inst in instances {
                let mut p = plan.clone();
                p.cmdline = std::iter::once(OsString::from(cmd.clone()))
                    .chain(inst)
                    .collect();
                out.push(plain(p, args, silent, ctx, host, &mut term_cache)?);
            }
            Ok(Launch::PerInstance(out))
        }
    }
}

#[cfg(test)]
pub(crate) struct FakeAppHost {
    pub(crate) env: std::collections::BTreeMap<String, String>,
    pub(crate) streams: (String, String),
}

#[cfg(test)]
impl AppHost for FakeAppHost {
    fn var(&self, name: &str) -> Option<String> {
        self.env.get(name).cloned()
    }
    fn default_std_streams(&self) -> Result<(String, String), AppError> {
        Ok(self.streams.clone())
    }
    fn unit_suffix(&mut self) -> String {
        "deadbeef".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Command, parse_args};
    use crate::entry::testutil::{build_tree, sub_root};
    use crate::output::capture;
    use serde_json::{Value, json};
    use std::collections::BTreeMap;
    use std::sync::LazyLock;

    static FIXTURE: LazyLock<Value> = LazyLock::new(|| {
        serde_json::from_str(include_str!("../../tests/parity/fixtures/app.json")).unwrap()
    });

    fn lossy(v: &[OsString], rs: &str) -> Vec<String> {
        v.iter()
            .map(|a| a.to_string_lossy().replace(rs, "$ROOT"))
            .collect()
    }

    pub(crate) fn case_env(case: &Value, root: &std::path::Path) -> BTreeMap<String, String> {
        let mut env: BTreeMap<String, String> = FIXTURE["base_env"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), sub_root(v.as_str().unwrap(), root)))
            .collect();
        for (k, v) in case["env"].as_object().unwrap() {
            match v.as_str() {
                Some(s) => env.insert(k.clone(), sub_root(s, root)),
                None => env.remove(k),
            };
        }
        env
    }

    fn check_group(group: &str) {
        let mut bad = Vec::new();
        for case in FIXTURE["cases"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["group"] == group)
        {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            build_tree(root, &FIXTURE["tree"]);
            if let Some(files) = case.get("files") {
                build_tree(root, files);
            }
            let env = case_env(case, root);
            let ctx = Context::from_env(|k| env.get(k).map(OsString::from), root.join("cwd"));
            let streams =
                case.get("std_streams")
                    .map_or(("journal".to_owned(), "inherit".to_owned()), |s| {
                        (
                            s[0].as_str().unwrap().to_owned(),
                            s[1].as_str().unwrap().to_owned(),
                        )
                    });
            let mut host = FakeAppHost {
                env: env.clone(),
                streams,
            };
            let argv: Vec<OsString> = std::iter::once("app".to_owned())
                .chain(
                    case["argv"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|a| sub_root(a.as_str().unwrap(), root)),
                )
                .map(OsString::from)
                .collect();
            let rs = root.to_str().unwrap();
            let (got, c) = capture(|| {
                let parsed = parse_args(argv, |k| env.get(k).cloned()).unwrap();
                let Command::App(a) = parsed.cli.command else {
                    unreachable!()
                };
                match build(&a, a.silent, &ctx, &mut host) {
                    Ok(Launch::Single(v)) => json!({"args": lossy(&v, rs)}),
                    Ok(Launch::PerInstance(v)) => {
                        json!({"instances": v.iter().map(|i| lossy(i, rs)).collect::<Vec<_>>()})
                    }
                    Err(e) => json!({"error": e.to_string().replace(rs, "$ROOT")}),
                }
            });
            if got != case["result"]
                || c.stdout.replace(rs, "$ROOT") != case["stdout"].as_str().unwrap()
            {
                bad.push(format!("{}: got {got} stdout {:?}", case["name"], c.stdout));
            }
        }
        assert!(bad.is_empty(), "mismatches:\n{}", bad.join("\n"));
    }

    #[test]
    fn app_basic_fixtures_match() {
        check_group("basic");
    }

    #[test]
    fn app_entry_fixtures_match() {
        check_group("entry");
    }

    #[test]
    fn app_terminal_fixtures_match() {
        check_group("terminal");
    }

    #[test]
    fn non_utf8_command_gets_lossy_unit_name_d040() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let name = OsStr::from_bytes(b"caf\xe9");
        let exe = dir.path().join(name);
        std::fs::write(&exe, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let ctx = Context::from_env(
            |k| (k == "PATH").then(|| dir.path().as_os_str().to_owned()),
            dir.path().to_owned(),
        );
        let parsed = parse_args(vec!["app".into(), name.to_owned()], |_| None).unwrap();
        let Command::App(a) = parsed.cli.command else {
            unreachable!()
        };
        let mut host = FakeAppHost {
            env: BTreeMap::new(),
            streams: (String::new(), String::new()),
        };
        let Launch::Single(v) = build(&a, None, &ctx, &mut host).unwrap() else {
            panic!()
        };
        assert!(
            v.contains(&OsString::from(
                "--unit=app-uwsm-caf\\xef\\xbf\\xbd-deadbeef.scope"
            )),
            "{v:?}"
        );
        assert_eq!(v.last().unwrap(), name);
    }
}
