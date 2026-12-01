//! systemd unit drop-ins: generation, writing, removal; activation environment and unit state.

use std::fmt::Write as _;

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::cli::UnitRung;
use crate::comp::Compositor;
use crate::config::{BIN_NAME, BIN_PATH};
use crate::dbus::{DbusError, SystemdManager, UnitStatus};
use crate::env::Env;
use crate::escape::simple_systemd_escape;
use crate::misc::shlex_join;
use crate::misc::{py_normpath, py_strip};
use crate::output;
use crate::validate::is_unit_ext;
use crate::xdg;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UnitOp {
    Update { unit: String, data: String },
    Remove { unit: String },
}

/// `UWSM_WAIT_VARNAMES_TIMEOUT` or 30.
pub fn get_waitenv_timeout(env: impl Fn(&str) -> Option<String>) -> u64 {
    const DEFAULT: u64 = 30;
    let Some(raw) = env("UWSM_WAIT_VARNAMES_TIMEOUT") else {
        return DEFAULT;
    };
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        output::warning(format_args!(
            "Expected integer value from UWSM_WAIT_VARNAMES_TIMEOUT var, got: {raw}"
        ));
        return DEFAULT;
    }
    let n = raw.bytes().fold(0u64, |n, b| {
        n.saturating_mul(10).saturating_add(u64::from(b - b'0'))
    });
    if n < 1 {
        output::warning(format_args!(
            "Expected positive value from UWSM_WAIT_VARNAMES_TIMEOUT var, got: {n}"
        ));
        return DEFAULT;
    }
    n
}

fn header(mark: &str) -> String {
    format!("# injected by {BIN_NAME}, do not edit\n[Unit]\nX-UWSMMark={mark}\n")
}

fn exec_block<S: AsRef<str>>(args: &[S]) -> String {
    // written unindented, also for multi-line args (D-022)
    format!("[Service]\nExecStart=\nExecStart={}\n", shlex_join(args))
}

/// Drop-in ops for the compositor units, in python's order.
#[must_use]
pub fn dropin_ops(comp: &Compositor, waitenv_timeout: u64) -> Vec<UnitOp> {
    let mut ops = Vec::with_capacity(4);
    for unit in [
        "wayland-wm@.service.d/50_timeout.conf",
        "wayland-session-waitenv.service.d/50_timeout.conf",
    ] {
        ops.push(if waitenv_timeout == 30 {
            UnitOp::Remove {
                unit: unit.to_owned(),
            }
        } else {
            UnitOp::Update {
                unit: unit.to_owned(),
                data: format!(
                    "{}[Service]\nTimeoutStartSec={waitenv_timeout}\n",
                    header("generic")
                ),
            }
        });
    }
    let abs = comp.cmdline.first().is_some_and(|a| a.starts_with('/'));
    let head = header(&comp.id);
    let (mut preloader, mut service) = (head.clone(), head.clone());
    let name = comp.name.as_deref().unwrap_or_default();
    let description = comp.description.as_deref().unwrap_or_default();
    if !name.is_empty() || !description.is_empty() {
        let first = if name.is_empty() {
            comp.bin_name.as_str()
        } else {
            name
        };
        let sub = [first, description]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(preloader, "Description=Environment preloader for {sub}");
        let _ = writeln!(service, "Description=Main service for {sub}");
    }
    let mut pre_args: Vec<String> = Vec::new();
    if comp.cli_desktop_names_exclusive {
        pre_args.extend(["-eD".to_owned(), comp.cli_desktop_names.join(":")]);
    } else if comp.desktop_names != [comp.bin_name.clone()] {
        pre_args.extend(["-D".to_owned(), comp.desktop_names.join(":")]);
    }
    if !pre_args.is_empty() || abs {
        pre_args.extend(["--".to_owned(), "%I".to_owned()]);
        if abs {
            pre_args.push(comp.cmdline[0].clone());
        }
        let mut full = vec![
            BIN_PATH.to_owned(),
            "aux".to_owned(),
            "prepare-env".to_owned(),
        ];
        full.extend(pre_args);
        preloader.push_str(&exec_block(&full));
    }
    let svc_args: Vec<String> = if abs {
        comp.cmdline.clone()
    } else if comp.cli_args.is_empty() {
        Vec::new()
    } else {
        std::iter::once(String::new())
            .chain(comp.cli_args.iter().cloned())
            .collect()
    };
    if !svc_args.is_empty() {
        let mut full: Vec<String> = [BIN_PATH, "aux", "exec", "--", "%I"]
            .map(str::to_owned)
            .to_vec();
        full.extend(svc_args);
        service.push_str(&exec_block(&full));
    }
    for (kind, data) in [("wayland-wm-env", preloader), ("wayland-wm", service)] {
        let unit = format!("{kind}@{}.service.d/50_custom.conf", comp.id_unit_string);
        ops.push(if data.len() > head.len() {
            UnitOp::Update { unit, data }
        } else {
            UnitOp::Remove { unit }
        });
    }
    ops
}

/// The three tweak drop-ins.
#[must_use]
pub fn tweak_ops() -> Vec<UnitOp> {
    let h = header("tweaks");
    [
        (
            "app-@autostart.service.d/slice-tweak.conf",
            format!("{h}# make autostart apps stoppable/restartable by target\nPartOf=xdg-desktop-autostart.target\nAfter=xdg-desktop-autostart.target\n[Service]\n# also put them in special graphical app slice\nSlice=app-graphical.slice\nEnvironmentFile=-%t/{BIN_NAME}/env_session.conf\n"),
        ),
        (
            "app-flatpak-.scope.d/order-tweak.conf",
            format!("{h}# terminate with session properly\nPartOf=graphical-session.target\nAfter=graphical-session.target\n[Scope]\n# also put them in special graphical app slice\nSlice=app-graphical.slice\n"),
        ),
        (
            "plasma-xdg-desktop-portal-kde.service.d/order-tweak.conf",
            format!("{h}After=graphical-session.target\n"),
        ),
    ]
    .into_iter()
    .map(|(unit, data)| UnitOp::Update { unit: unit.to_owned(), data })
    .collect()
}

#[derive(Debug, thiserror::Error)]
pub enum UnitError {
    #[error("Passed absolute path to get_unit_path")]
    AbsolutePath,
    #[error("Fatal: empty or undefined XDG_RUNTIME_DIR!")]
    NoRuntimeDir,
    #[error("Path \"{}\" is not valid UTF-8", .0.display())]
    NonUtf8Path(PathBuf),
    #[error("Trying to update unit with unsupported extension {ext}: {unit}")]
    UpdateExtension { ext: String, unit: String },
    #[error("Trying to remove unit with unsupported extension {0}")]
    RemoveExtension(String),
    #[error("Only single subdir supported for relative unit, got {count} ({unit})")]
    TooManySubdirs { count: usize, unit: String },
    #[error("Can only query for states: active, activating or inactive, deactivating")]
    BadStates,
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Dbus(#[from] DbusError),
}

/// Unit file state of one command: rung roots, dry run, and whether anything changed.
#[derive(Debug)]
pub struct UnitsState {
    pub changed: bool,
    pub dry_run: bool,
    runtime_dir: Option<PathBuf>,
    config_home: PathBuf,
}

fn ext_of(unit: &str) -> String {
    unit.rsplit('.').next().unwrap_or(unit).to_owned()
}

fn norm(s: &str) -> String {
    py_normpath(OsStr::new(s)).to_string_lossy().into_owned()
}

impl UnitsState {
    #[must_use]
    pub fn new(dry_run: bool) -> Self {
        Self::with_dirs(
            dry_run,
            xdg::runtime_dir().ok(),
            xdg::base_dirs().config_home.clone(),
        )
    }

    #[must_use]
    pub fn with_dirs(dry_run: bool, runtime_dir: Option<PathBuf>, config_home: PathBuf) -> Self {
        Self {
            changed: false,
            dry_run,
            runtime_dir,
            config_home,
        }
    }

    /// (rung unit dir, normalized unit subpath).
    ///
    /// # Errors
    /// Absolute unit, no runtime dir, non-UTF-8 root.
    pub fn get_unit_path(
        &self,
        unit: &str,
        rung: UnitRung,
    ) -> Result<(PathBuf, String), UnitError> {
        if unit.starts_with('/') {
            return Err(UnitError::AbsolutePath);
        }
        let root = match rung {
            UnitRung::Run => self
                .runtime_dir
                .as_ref()
                .filter(|p| !p.as_os_str().is_empty())
                .ok_or(UnitError::NoRuntimeDir)?,
            UnitRung::Home => &self.config_home,
        };
        let root = root
            .to_str()
            .ok_or_else(|| UnitError::NonUtf8Path(root.clone()))?;
        Ok((
            PathBuf::from(norm(&format!("{root}/systemd/user"))),
            norm(unit),
        ))
    }

    fn resolve(&self, unit: &str, rung: UnitRung) -> Result<(PathBuf, String), UnitError> {
        if unit.starts_with('/') {
            return Ok((PathBuf::from("/"), norm(unit)));
        }
        let count = unit.matches('/').count();
        if count > 1 {
            return Err(UnitError::TooManySubdirs {
                count,
                unit: unit.to_owned(),
            });
        }
        self.get_unit_path(unit, rung)
    }

    /// Writes \`data\` to the unit when it differs. Returns whether it changed.
    ///
    /// # Errors
    /// Bad extension or path, I/O.
    pub fn update_unit(
        &mut self,
        unit: &str,
        data: &str,
        rung: UnitRung,
    ) -> Result<bool, UnitError> {
        if !is_unit_ext(unit) {
            return Err(UnitError::UpdateExtension {
                ext: ext_of(unit),
                unit: unit.to_owned(),
            });
        }
        let (unit_dir, unit) = self.resolve(unit, rung)?;
        let rung = rung.as_str();
        let path = unit_dir.join(&unit);
        if !unit_dir.is_dir() {
            if !self.dry_run {
                // missing parents are created too (D-023)
                fs::create_dir_all(&unit_dir)?;
                output::ok(format_args!("Created dir \"{}/\"", unit_dir.display()));
            } else if !self.changed {
                output::ok(format_args!("Will create dir \"{}/\"", unit_dir.display()));
            }
        }
        let mut check = unit_dir.clone();
        let parent = unit.rsplit_once('/').map_or("", |(p, _)| p);
        for part in parent.split('/').filter(|p| !p.is_empty()) {
            check.push(part);
            if !check.is_dir() {
                if self.dry_run {
                    output::ok(format_args!(
                        "Will create unit subdir \"{part}/\" ({rung})."
                    ));
                } else {
                    fs::create_dir(&check)?;
                    output::ok(format_args!("Created unit subdir \"{part}/\" ({rung})."));
                }
            }
        }
        let old = if path.is_file() {
            fs::read_to_string(&path)?
        } else {
            String::new()
        };
        if old == data {
            return Ok(false);
        }
        output::debug(format_args!("for update: {}\n{data}", path.display()));
        let verb = match (self.dry_run, old.is_empty()) {
            (false, false) => "Updated",
            (false, true) => "Created",
            (true, false) => "Will update",
            (true, true) => "Will create",
        };
        if !self.dry_run {
            fs::write(&path, data)?;
        }
        output::ok(format_args!("{verb} \"{unit}\" ({rung})."));
        self.changed = true;
        Ok(true)
    }

    /// Removes the unit file and its subdir when that ends up empty.
    ///
    /// # Errors
    /// Bad extension or path, I/O.
    pub fn remove_unit(&mut self, unit: &str, rung: UnitRung) -> Result<bool, UnitError> {
        if !is_unit_ext(unit) {
            return Err(UnitError::RemoveExtension(ext_of(unit)));
        }
        let (unit_dir, unit) = self.resolve(unit, rung)?;
        let rung = rung.as_str();
        let path = unit_dir.join(&unit);
        let mut change = false;
        if path.is_file() {
            output::debug(format_args!("for removing: {}", path.display()));
            if self.dry_run {
                output::ok(format_args!("Will remove \"{unit}\" ({rung})."));
            } else {
                fs::remove_file(&path)?;
                output::ok(format_args!("Removed \"{unit}\" ({rung})."));
            }
            self.changed = true;
            change = true;
        }
        if let (false, Some((subdir, file_name))) = (unit.starts_with('/'), unit.rsplit_once('/')) {
            let sub_path = unit_dir.join(subdir);
            if sub_path.is_dir() {
                output::debug(format_args!("for removing: {}", sub_path.display()));
                let others = fs::read_dir(&sub_path)?
                    .flatten()
                    .any(|e| e.file_name() != OsStr::new(file_name));
                if others {
                    output::warning(format_args!(
                        "Unit subdir \"{subdir}\" is not empty ({rung})."
                    ));
                } else if self.dry_run {
                    output::ok(format_args!(
                        "Will remove unit subdir \"{subdir}\" ({rung})."
                    ));
                } else {
                    fs::remove_dir(&sub_path)?;
                    output::ok(format_args!("Removed unit subdir \"{subdir}\" ({rung})."));
                }
            }
        }
        Ok(change)
    }

    /// Applies generated ops.
    ///
    /// # Errors
    /// The first failing op.
    pub fn apply(&mut self, ops: &[UnitOp], rung: UnitRung) -> Result<(), UnitError> {
        for op in ops {
            match op {
                UnitOp::Update { unit, data } => self.update_unit(unit, data, rung)?,
                UnitOp::Remove { unit } => self.remove_unit(unit, rung)?,
            };
        }
        Ok(())
    }

    /// # Errors
    /// See \`apply\`.
    pub fn generate_dropins(
        &mut self,
        comp: &Compositor,
        rung: UnitRung,
        waitenv_timeout: u64,
    ) -> Result<(), UnitError> {
        self.apply(&dropin_ops(comp, waitenv_timeout), rung)
    }

    /// # Errors
    /// See \`apply\`.
    pub fn generate_tweaks(&mut self, rung: UnitRung) -> Result<(), UnitError> {
        self.apply(&tweak_ops(), rung)
    }

    /// Removes unit files marked \`X-UWSMMark=\` (any, or only the given marks).
    ///
    /// # Errors
    /// No runtime dir, or the first failing removal.
    pub fn remove_units(&mut self, only: Option<&[&str]>, rung: UnitRung) -> Result<(), UnitError> {
        let only = only.filter(|o| !o.is_empty());
        let marks: Vec<String> = only
            .unwrap_or_default()
            .iter()
            .filter(|m| !py_strip(m).is_empty())
            .map(|m| format!("X-UWSMMark={}", py_strip(m)))
            .collect();
        let (check_dir, _) = self.get_unit_path("", rung)?;
        let mut dirs: Vec<(PathBuf, Vec<OsString>)> = Vec::new();
        walk_units(&check_dir, &mut dirs);
        dirs.sort_by(|a, b| a.0.as_os_str().as_bytes().cmp(b.0.as_os_str().as_bytes()));
        let prefix = format!("{}/", check_dir.to_string_lossy().trim_end_matches('/'));
        let mut found = Vec::new();
        for (dir, mut files) in dirs {
            files.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
            for name in files {
                let path = dir.join(&name);
                if !path.is_file() {
                    continue;
                }
                let Ok(text) = fs::read_to_string(&path) else {
                    continue;
                };
                let text = text.replace("\r\n", "\n").replace('\r', "\n");
                let hit = text.split('\n').map(py_strip).any(|l| match only {
                    None => l.starts_with("X-UWSMMark="),
                    Some(_) => marks.iter().any(|m| m == l),
                });
                if hit && let Some(rel) = path.to_str().and_then(|p| p.strip_prefix(&prefix)) {
                    found.push(rel.to_owned());
                }
            }
        }
        for rel in found {
            self.remove_unit(&rel, rung)?;
        }
        Ok(())
    }
}

/// \`os.walk(dir)\` without following symlinked dirs: (dir, non-dir entries) for every real dir.
fn walk_units(dir: &Path, out: &mut Vec<(PathBuf, Vec<OsString>)>) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    let mut files = Vec::new();
    let mut subdirs = Vec::new();
    for e in rd.flatten() {
        let p = e.path();
        if fs::metadata(&p).is_ok_and(|m| m.is_dir()) {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                subdirs.push(p);
            }
        } else {
            files.push(e.file_name());
        }
    }
    out.push((dir.to_owned(), files));
    for d in subdirs {
        walk_units(&d, out);
    }
}

const GENERIC_UNITS: [&str; 5] = [
    "graphical-session-pre.target",
    "wayland-session-pre@*.target",
    "graphical-session.target",
    "wayland-session@*.target",
    "wayland-wm@*.service",
];

impl UnitsState {
    /// Reloads the systemd user manager (or says it would) and resets `changed`.
    ///
    /// # Errors
    /// D-Bus failures.
    pub fn reload_systemd(&mut self, bus: &impl SystemdManager) -> Result<(), UnitError> {
        if self.dry_run {
            output::normal("Will reload systemd user manager.");
        } else {
            output::normal("Reloading systemd user manager.");
            bus.reload_systemd()?;
            let jobs = bus.list_systemd_jobs()?;
            output::debug(format_args!("current systemd jobs {jobs:?}"));
        }
        self.changed = false;
        Ok(())
    }
}

fn dbus_is_broker(bus: &impl SystemdManager) -> Result<bool, UnitError> {
    let id = bus.get_unit_property("dbus.service", "Id", false)?;
    Ok(String::try_from(id).is_ok_and(|s| s == "dbus-broker.service"))
}

/// Exports `vars` to the systemd activation environment (and dbus-daemon's when needed).
///
/// # Errors
/// D-Bus failures.
pub fn set_systemd_vars(
    bus: &impl SystemdManager,
    vars: &Env,
    dbus_only: bool,
    verbose: bool,
) -> Result<(), UnitError> {
    let existing = bus.get_systemd_vars()?;
    let mut list: Vec<String> = Vec::new();
    for (k, v) in vars {
        match existing.get(k) {
            Some(e) if e == v => {
                if verbose {
                    list.push(format!("{k} (already set)"));
                }
            }
            Some(_) => list.push(format!("{k} (updating)")),
            None => list.push(k.clone()),
        }
    }
    if list.is_empty() && !verbose {
        list.push("(All already set)".to_owned());
    }
    output::normal(format_args!(
        "Exporting variables to systemd user manager:\n  {}",
        list.join("\n  ")
    ));
    if !dbus_only {
        bus.set_systemd_vars(vars)?;
    }
    if !dbus_is_broker(bus)? {
        output::normal(if dbus_only {
            "Exporting vars to dbus environment (consider switching to dbus-broker)"
        } else {
            "Also exporting vars to dbus environment (consider switching to dbus-broker)"
        });
        bus.set_dbus_vars(vars)?;
    }
    Ok(())
}

/// Removes `names` from the systemd activation environment (emptying them for dbus-daemon).
///
/// # Errors
/// D-Bus failures.
pub fn unset_systemd_vars(
    bus: &impl SystemdManager,
    names: &BTreeSet<String>,
) -> Result<(), UnitError> {
    let list: Vec<&str> = names.iter().map(String::as_str).collect();
    output::normal(format_args!(
        "Removing variables from systemd user manager:\n  {}",
        list.join("\n  ")
    ));
    if !dbus_is_broker(bus)? {
        output::normal(
            "Also writing empty values to dbus environment (consider switching to dbus-broker)",
        );
        let empty: Env = names.iter().map(|n| (n.clone(), String::new())).collect();
        bus.set_dbus_vars(&empty)?;
    }
    bus.unset_systemd_vars(&list)?;
    Ok(())
}

/// Waits up to `timeout` seconds while a start/stop job for `unit` is queued, then reports whether
/// it is in `states`.
///
/// # Errors
/// Unsupported state set, D-Bus failures.
pub fn wait_for_unit(
    bus: &impl SystemdManager,
    unit: &str,
    timeout: i64,
    states: &[&str],
    quiet: bool,
) -> Result<bool, UnitError> {
    let set: BTreeSet<&str> = states.iter().copied().collect();
    let valid: [&[&str]; 6] = [
        &["active", "activating"],
        &["active"],
        &["activating"],
        &["deactivating", "inactive"],
        &["inactive"],
        &["deactivating"],
    ];
    if !valid.iter().any(|v| set == v.iter().copied().collect()) {
        return Err(UnitError::BadStates);
    }
    if !bus.list_units_by_patterns(states, &[unit])?.is_empty() {
        return Ok(true);
    }
    if timeout == 0 {
        return Ok(false);
    }
    let job_type = if set.contains("active") || set.contains("activating") {
        "start"
    } else {
        "stop"
    };
    let mut seen = false;
    let mut spacer = "";
    let mut attempt = timeout;
    while attempt >= 0 {
        let jobs = bus.list_systemd_jobs()?;
        if !jobs
            .iter()
            .any(|j| j.unit == unit && j.job_type == job_type)
        {
            break;
        }
        seen = true;
        if !quiet {
            if attempt == timeout {
                output::normal(format_args!(
                    "{unit} is queued for start, waiting for {timeout}s..."
                ));
            } else if attempt % 10 == 0 || attempt == 15 || attempt < 10 {
                output::normal_end(format_args!("{spacer}{attempt}"), "");
                spacer = " ";
            }
        }
        if attempt != 0 {
            bus.sleep(Duration::from_secs(1));
        }
        attempt -= 1;
    }
    if !quiet && seen {
        output::normal("");
    }
    if bus.list_units_by_patterns(states, &[unit])?.is_empty() {
        if !quiet && seen {
            output::warning("Timed out.");
        }
        return Ok(false);
    }
    Ok(true)
}

/// Name of the running compositor unit, `""` if none. Several warn and give the first (D-025).
///
/// # Errors
/// D-Bus failures.
pub fn get_active_wm_unit(
    bus: &impl SystemdManager,
    active: bool,
    activating: bool,
) -> Result<String, UnitError> {
    let mut states = Vec::new();
    if active {
        states.push("active");
    }
    if activating {
        states.push("activating");
    }
    let units = bus.list_units_by_patterns(&states, &["wayland-wm@*.service"])?;
    if units.len() > 1 {
        let names: Vec<&str> = units.iter().map(|u| u.name.as_str()).collect();
        output::warning(format_args!(
            "Got more than 1 active wayland-wm@*.service: {}",
            names.join(", ")
        ));
    }
    Ok(units.into_iter().next().map(|u| u.name).unwrap_or_default())
}

/// Compositor ID from a `wayland-wm@ID.service` unit name, systemd-unescaped (D-024).
#[must_use]
pub fn extract_wm_id(unit_id: &str) -> String {
    let spec = unit_id.split_once('@').map_or(unit_id, |(_, s)| s);
    let spec = spec.strip_suffix(".service").unwrap_or(spec).as_bytes();
    let mut out = Vec::with_capacity(spec.len());
    let mut i = 0;
    while i < spec.len() {
        if spec[i] == b'\\'
            && spec.get(i + 1) == Some(&b'x')
            && let Some(Ok(b)) = spec
                .get(i + 2..i + 4)
                .map(|h| u8::from_str_radix(&String::from_utf8_lossy(h), 16))
        {
            out.push(b);
            i += 4;
        } else {
            out.push(spec[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn print_units(units: &[&UnitStatus], indent: &str) {
    for u in units {
        output::normal(format_args!("{indent}{} ({})", u.name, u.description));
    }
}

/// Whether the session (or a given compositor) is active.
///
/// # Errors
/// D-Bus failures.
pub fn is_active(
    bus: &impl SystemdManager,
    check_wm_id: &str,
    verbose: bool,
    verbose_active: bool,
) -> Result<bool, UnitError> {
    let escaped;
    let patterns: Vec<&str> = match check_wm_id {
        "compositor-only" => vec!["wayland-wm@*.service"],
        "" => GENERIC_UNITS.to_vec(),
        id => {
            escaped = format!("wayland-wm@{}.service", simple_systemd_escape(id, false));
            vec![escaped.as_str()]
        }
    };
    let split = |units: &[UnitStatus]| -> (Vec<UnitStatus>, Vec<UnitStatus>) {
        units
            .iter()
            .cloned()
            .partition(|u| matches!(u.active_state.as_str(), "active" | "activating"))
    };
    let units = bus.list_units_by_patterns(&[], &patterns)?;
    let (active, inactive) = split(&units);
    if !active.is_empty() {
        if verbose || verbose_active {
            output::normal(format_args!(
                "Matched {} units, {} active:",
                units.len(),
                active.len()
            ));
            print_units(&active.iter().collect::<Vec<_>>(), "  ");
        }
        if verbose && !inactive.is_empty() {
            output::normal(format_args!("{} inactive:", inactive.len()));
            print_units(&inactive.iter().collect::<Vec<_>>(), "  ");
        }
        return Ok(true);
    }
    if !verbose {
        return Ok(false);
    }
    let units = bus.list_units_by_patterns(&[], &GENERIC_UNITS)?;
    let (active, inactive) = split(&units);
    output::normal("No units matched. Listing other relevant units:");
    if !active.is_empty() {
        output::normal(format_args!("  {} active:", active.len()));
        print_units(&active.iter().collect::<Vec<_>>(), "    ");
    }
    if !inactive.is_empty() {
        output::normal(format_args!("  {} inactive:", inactive.len()));
        print_units(&inactive.iter().collect::<Vec<_>>(), "    ");
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::capture;
    use serde_json::{Value, json};

    fn fixture() -> Value {
        serde_json::from_str(include_str!("../tests/parity/fixtures/units.json")).unwrap()
    }

    pub(crate) fn comp_from(v: &Value) -> Compositor {
        let s = |k: &str| v[k].as_str().unwrap().to_owned();
        let o = |k: &str| v[k].as_str().map(str::to_owned);
        let l = |k: &str| {
            v[k].as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_str().unwrap().to_owned())
                .collect()
        };
        Compositor {
            cmdline: l("cmdline"),
            cli_args: l("cli_args"),
            id: s("id"),
            id_unit_string: s("id_unit_string"),
            bin_name: s("bin_name"),
            bin_id: s("bin_id"),
            desktop_names: l("desktop_names"),
            cli_desktop_names: l("cli_desktop_names"),
            cli_desktop_names_exclusive: v["cli_desktop_names_exclusive"].as_bool().unwrap(),
            name: o("name"),
            cli_name: o("cli_name"),
            description: o("description"),
            cli_description: o("cli_description"),
        }
    }

    fn ops_json(ops: &[UnitOp]) -> Value {
        ops.iter()
            .map(|op| match op {
                UnitOp::Update { unit, data } => json!(["update", unit, data]),
                UnitOp::Remove { unit } => json!(["remove", unit]),
            })
            .collect()
    }

    #[test]
    fn ops_fixtures_match() {
        let f = fixture();
        let mut bad = Vec::new();
        for case in f["ops"].as_array().unwrap() {
            let t = case["timeout_env"].as_str().map(str::to_owned);
            let (ops, c) = capture(|| {
                if case.get("tweaks").is_some() {
                    return tweak_ops();
                }
                let comp = comp_from(&f["comps"][case["comp"].as_str().unwrap()]);
                let timeout = get_waitenv_timeout(|k| {
                    (k == "UWSM_WAIT_VARNAMES_TIMEOUT")
                        .then(|| t.clone())
                        .flatten()
                });
                dropin_ops(&comp, timeout)
            });
            if ops_json(&ops) != case["ops"] || c.stdout != case["stdout"].as_str().unwrap() {
                bad.push(format!("{} {:?}: got {}", case["comp"], t, ops_json(&ops)));
            }
        }
        assert!(bad.is_empty(), "mismatches:\n{}", bad.join("\n"));
    }

    #[test]
    fn waitenv_timeout_fixtures_match() {
        for row in fixture()["waitenv_timeout"].as_array().unwrap() {
            let v = row["value"].as_str().map(str::to_owned);
            let (r, c) = capture(|| get_waitenv_timeout(|_| v.clone()));
            assert_eq!(r, row["result"].as_u64().unwrap(), "{row}");
            assert_eq!(c.stdout, row["stdout"].as_str().unwrap(), "{row}");
        }
    }

    #[test]
    fn non_ascii_digit_timeout_warns_and_defaults() {
        let (r, c) = capture(|| get_waitenv_timeout(|_| Some("²".into())));
        assert_eq!(r, 30);
        assert_eq!(
            c.stdout,
            "Expected integer value from UWSM_WAIT_VARNAMES_TIMEOUT var, got: ²\n"
        );
    }

    #[test]
    fn empty_cmdline_does_not_panic() {
        let ops = dropin_ops(
            &Compositor {
                id: "x".into(),
                ..Default::default()
            },
            30,
        );
        assert_eq!(ops.len(), 4);
        // desktop_names [] differ from [bin_name ""], so the preloader gets "-D ''" as in python's logic
        assert!(matches!(&ops[3], UnitOp::Remove { .. }));
    }

    fn build_initial(root: &Path, initial: &Value) {
        let mut items: Vec<(&String, &Value)> = initial.as_object().unwrap().iter().collect();
        items.sort_by_key(|(k, _)| k.as_str());
        for (rel, content) in items {
            let p = root.join(rel);
            match content.as_str() {
                None => fs::create_dir_all(&p).unwrap(),
                Some(c) => {
                    fs::create_dir_all(p.parent().unwrap()).unwrap();
                    fs::write(&p, c).unwrap();
                }
            }
        }
    }

    fn snapshot(root: &Path, base: &Path, out: &mut serde_json::Map<String, Value>) {
        for e in fs::read_dir(root).unwrap().flatten() {
            let p = e.path();
            let rel = p.strip_prefix(base).unwrap().to_str().unwrap().to_owned();
            if e.file_type().unwrap().is_dir() {
                out.insert(rel, Value::Null);
                snapshot(&p, base, out);
            } else {
                out.insert(rel, Value::from(fs::read_to_string(&p).unwrap()));
            }
        }
    }

    fn rung(s: &Value) -> UnitRung {
        if s["rung"] == "home" {
            UnitRung::Home
        } else {
            UnitRung::Run
        }
    }

    #[test]
    fn tree_fixtures_match() {
        let f = fixture();
        let mut bad = Vec::new();
        for case in f["trees"].as_array().unwrap() {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            build_initial(root, &case["initial"]);
            let run = if case["runtime_empty"].as_bool().unwrap() {
                PathBuf::new()
            } else {
                root.join("run")
            };
            let mut st = UnitsState::with_dirs(
                case["dry_run"].as_bool().unwrap(),
                Some(run),
                root.join("home/.config"),
            );
            let (err, c) = capture(|| {
                for s in case["steps"].as_array().unwrap() {
                    let r = match s["fn"].as_str().unwrap() {
                        "dropins" => {
                            let comp = comp_from(&f["comps"][s["comp"].as_str().unwrap()]);
                            let t = s["timeout_env"].as_str().map(str::to_owned);
                            let timeout = get_waitenv_timeout(|_| t.clone());
                            st.generate_dropins(&comp, rung(s), timeout)
                        }
                        "tweaks" => st.generate_tweaks(rung(s)),
                        _ => {
                            let only: Option<Vec<&str>> = s["only"]
                                .as_array()
                                .map(|a| a.iter().map(|x| x.as_str().unwrap()).collect());
                            st.remove_units(only.as_deref(), rung(s))
                        }
                    };
                    if let Err(e) = r {
                        return Some(e.to_string());
                    }
                }
                None
            });
            let rs = root.to_str().unwrap();
            let mut tree = serde_json::Map::new();
            snapshot(root, root, &mut tree);
            let got = json!({
                "tree": tree,
                "stdout": c.stdout.replace(rs, "$ROOT"),
                "changed": st.changed,
                "error": err.map(|e| e.replace(rs, "$ROOT")),
            });
            for k in ["tree", "stdout", "changed", "error"] {
                if got[k] != case[k] {
                    bad.push(format!(
                        "{} {k}: got {} want {}",
                        case["name"], got[k], case[k]
                    ));
                }
            }
        }
        assert!(bad.is_empty(), "mismatches:\n{}", bad.join("\n"));
    }

    fn state(root: &Path) -> UnitsState {
        UnitsState::with_dirs(false, Some(root.join("run")), root.join("home"))
    }

    #[test]
    fn remove_units_skips_non_utf8_file() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("run/systemd/user/a.service");
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, b"X-UWSMMark=x\n\xff").unwrap();
        let mut st = state(dir.path());
        st.remove_units(None, UnitRung::Run).unwrap();
        assert!(p.exists());
        assert!(!st.changed);
    }

    #[test]
    fn get_unit_path_rejects_absolute() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            state(dir.path()).get_unit_path("/x.service", UnitRung::Run),
            Err(UnitError::AbsolutePath)
        ));
    }

    #[test]
    fn update_unit_rejects_two_subdirs() {
        let dir = tempfile::tempdir().unwrap();
        let e = state(dir.path())
            .update_unit("a/b/c.service", "", UnitRung::Run)
            .unwrap_err();
        assert_eq!(
            e.to_string(),
            "Only single subdir supported for relative unit, got 2 (a/b/c.service)"
        );
    }

    #[test]
    fn update_unit_rejects_bad_extension() {
        let dir = tempfile::tempdir().unwrap();
        let e = state(dir.path())
            .update_unit("x.timer", "", UnitRung::Run)
            .unwrap_err();
        assert_eq!(
            e.to_string(),
            "Trying to update unit with unsupported extension timer: x.timer"
        );
    }

    fn fake_from(script: &Value) -> crate::dbus::fake::FakeBus {
        use crate::dbus::fake::{FakeBus, job, unit};
        let q = |k: &str| -> Vec<Value> {
            script
                .get(k)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_else(|| vec![json!([])])
        };
        let s = |v: &Value| v.as_str().unwrap().to_owned();
        FakeBus {
            units: q("units")
                .iter()
                .map(|r| {
                    r.as_array()
                        .unwrap()
                        .iter()
                        .map(|x| unit(&s(&x[0]), &s(&x[1]), &s(&x[2])))
                        .collect()
                })
                .collect::<std::collections::VecDeque<_>>()
                .into(),
            jobs: q("jobs")
                .iter()
                .map(|r| {
                    r.as_array()
                        .unwrap()
                        .iter()
                        .map(|x| job(&s(&x[0]), &s(&x[1])))
                        .collect()
                })
                .collect::<std::collections::VecDeque<_>>()
                .into(),
            systemd_vars: script
                .get("systemd_vars")
                .map(|m| {
                    m.as_object()
                        .unwrap()
                        .iter()
                        .map(|(k, v)| (k.clone(), s(v)))
                        .collect()
                })
                .unwrap_or_default(),
            dbus_unit_id: script
                .get("dbus_unit_id")
                .map_or_else(|| "dbus-broker.service".to_owned(), s),
            ..FakeBus::default()
        }
    }

    #[test]
    fn bus_fixtures_match() {
        let f = fixture();
        let mut bad = Vec::new();
        for case in f["bus"].as_array().unwrap() {
            let bus = fake_from(&case["script"]);
            let a = &case["args"];
            let mut st =
                UnitsState::with_dirs(case["dry_run"].as_bool().unwrap(), None, PathBuf::new());
            st.changed = true;
            let ((result, error), c) = capture(|| {
                let env = |v: &Value| -> Env {
                    v.as_object()
                        .unwrap()
                        .iter()
                        .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_owned()))
                        .collect()
                };
                let strs = |v: &Value| -> Vec<String> {
                    v.as_array()
                        .unwrap()
                        .iter()
                        .map(|x| x.as_str().unwrap().to_owned())
                        .collect()
                };
                let r: Result<Value, UnitError> = match case["fn"].as_str().unwrap() {
                    "reload" => st.reload_systemd(&bus).map(|()| Value::Null),
                    "set" => set_systemd_vars(
                        &bus,
                        &env(&a["vars"]),
                        a["dbus_only"].as_bool().unwrap(),
                        a["verbose"].as_bool().unwrap(),
                    )
                    .map(|()| Value::Null),
                    "unset" => unset_systemd_vars(&bus, &strs(&a["names"]).into_iter().collect())
                        .map(|()| Value::Null),
                    "wait" => {
                        let states = strs(&a["states"]);
                        let states: Vec<&str> = states.iter().map(String::as_str).collect();
                        wait_for_unit(
                            &bus,
                            a["unit"].as_str().unwrap(),
                            a["timeout"].as_i64().unwrap(),
                            &states,
                            a["quiet"].as_bool().unwrap(),
                        )
                        .map(Value::from)
                    }
                    "active_wm" => get_active_wm_unit(
                        &bus,
                        a["active"].as_bool().unwrap(),
                        a["activating"].as_bool().unwrap(),
                    )
                    .map(Value::from),
                    _ => is_active(
                        &bus,
                        a["check_wm_id"].as_str().unwrap(),
                        a["verbose"].as_bool().unwrap(),
                        a["verbose_active"].as_bool().unwrap(),
                    )
                    .map(Value::from),
                };
                match r {
                    Ok(v) => (v, Value::Null),
                    Err(e) => (Value::Null, Value::from(e.to_string())),
                }
            });
            let got = json!({"result": result, "error": error, "stdout": c.stdout, "calls": *bus.calls.borrow(), "changed": st.changed});
            for k in ["result", "error", "stdout", "calls", "changed"] {
                if got[k] != case[k] {
                    bad.push(format!(
                        "{} {k}: got {} want {}",
                        case["name"], got[k], case[k]
                    ));
                }
            }
        }
        assert!(bad.is_empty(), "mismatches:\n{}", bad.join("\n"));
    }

    #[test]
    fn extract_wm_id_fixtures_match() {
        for row in fixture()["extract_wm_id"].as_array().unwrap() {
            assert_eq!(
                extract_wm_id(row[0].as_str().unwrap()),
                row[1].as_str().unwrap(),
                "{row}"
            );
        }
    }
}
