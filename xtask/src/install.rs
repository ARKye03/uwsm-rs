//! `cargo xtask install`: meson-equivalent install layout.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use clap::Args;

use crate::render::render;

#[derive(Args)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one flag per meson feature option"
)]
pub struct InstallOpts {
    #[arg(long, default_value = "/usr")]
    pub prefix: PathBuf,
    /// Staging root prepended to every installed path
    #[arg(long, default_value = "/")]
    pub destdir: PathBuf,
    #[arg(long, default_value = "bin")]
    pub bindir: PathBuf,
    #[arg(long, default_value = "libexec")]
    pub libexecdir: PathBuf,
    #[arg(long, default_value = "share")]
    pub datadir: PathBuf,
    #[arg(long, default_value = "share/man")]
    pub mandir: PathBuf,
    /// Default: <prefix>/<datadir>/doc/uwsm
    #[arg(long)]
    pub docdir: Option<PathBuf>,
    /// Default: <prefix>/<datadir>/licenses/uwsm
    #[arg(long)]
    pub licensedir: Option<PathBuf>,
    #[arg(long, default_value = "example-units")]
    pub doc_examples_subdir: PathBuf,
    #[arg(long, default_value = "sh")]
    pub sh_bin: String,
    #[arg(long, default_value = "whiptail")]
    pub whiptail_bin: String,
    #[arg(long, default_value = "waitpid")]
    pub waitpid_bin: String,
    /// Resolve *-bin values that are not paths via PATH
    #[arg(long)]
    pub canonicalize_bins: bool,
    #[arg(long)]
    pub uuctl: bool,
    #[arg(long)]
    pub fumon: bool,
    #[arg(long)]
    pub ttyautolock: bool,
    #[arg(long)]
    pub wait_tray: bool,
    #[arg(long)]
    pub uwsm_app: bool,
    #[arg(long)]
    pub ttyautolock_preset: bool,
    #[arg(long)]
    pub no_man_pages: bool,
    #[arg(long)]
    pub no_fumon_preset: bool,
}

pub enum Source {
    Copy(PathBuf),
    /// Rendered template content
    Rendered(String),
    Built(PathBuf),
    Symlink(PathBuf),
}

pub struct Item {
    pub source: Source,
    /// Absolute, without destdir
    pub dest: PathBuf,
    /// `None` keeps the source file's mode
    pub mode: Option<u32>,
}

const STATIC_UNITS: [&str; 8] = [
    "app-graphical.slice",
    "background-graphical.slice",
    "session-graphical.slice",
    "wayland-session-envelope@.target",
    "wayland-session-pre@.target",
    "wayland-session-shutdown.target",
    "wayland-session@.target",
    "wayland-session-xdg-autostart@.target",
];

const TEMPLATED_UNITS: [&str; 5] = [
    "wayland-session-bindpid@.service",
    "wayland-session-waitenv.service",
    "wayland-wm-app-daemon.service",
    "wayland-wm-env@.service",
    "wayland-wm@.service",
];

pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

pub fn target_dir() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| repo_root().join("target"), PathBuf::from)
}

fn under(prefix: &Path, dir: &Path) -> PathBuf {
    prefix.join(dir)
}

impl InstallOpts {
    fn bindir(&self) -> PathBuf {
        under(&self.prefix, &self.bindir)
    }
    fn datadir(&self) -> PathBuf {
        under(&self.prefix, &self.datadir)
    }
    fn docdir(&self) -> PathBuf {
        self.docdir
            .clone()
            .unwrap_or_else(|| self.datadir().join("doc/uwsm"))
    }
    fn licensedir(&self) -> PathBuf {
        self.licensedir
            .clone()
            .unwrap_or_else(|| self.datadir().join("licenses/uwsm"))
    }
}

/// Man page sources (`man/<name>.scd`) to build, in install order.
pub fn man_pages(opts: &InstallOpts) -> Vec<&'static str> {
    if opts.no_man_pages {
        return Vec::new();
    }
    let mut pages = vec!["uwsm.1", "uwsm-app.1", "uwsm-plugins.3"];
    for (on, page) in [
        (opts.fumon, "fumon.1"),
        (opts.uuctl, "uuctl.1"),
        (opts.ttyautolock, "ttyautolock.1"),
    ] {
        if on {
            pages.push(page);
        }
    }
    pages
}

/// Resolves a non-path binary name through `path`; paths are returned unchanged.
pub fn canonicalize_bin(name: &str, required: bool, path: &OsStr) -> Result<String> {
    if name.contains('/') {
        return Ok(name.to_string());
    }
    let found = std::env::split_paths(path)
        .map(|dir| dir.join(name))
        .find(|p| {
            fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        });
    match found {
        Some(p) => Ok(p.display().to_string()),
        None if required => bail!("required binary {name} not found in PATH"),
        None => Ok(name.to_string()),
    }
}

pub fn template_vars(opts: &InstallOpts) -> Result<BTreeMap<&'static str, String>> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let bin = |name: &str, required: bool| -> Result<String> {
        if opts.canonicalize_bins {
            canonicalize_bin(name, required, &path)
        } else {
            Ok(name.to_string())
        }
    };
    let preset = |on: bool| if on { "enable" } else { "disable" }.to_string();
    Ok(BTreeMap::from([
        ("PROJECT_NAME", "uwsm".to_string()),
        ("PROJECT_VERSION", env!("CARGO_PKG_VERSION").to_string()),
        ("BIN_NAME", "uwsm".to_string()),
        ("BIN_PATH", opts.bindir().join("uwsm").display().to_string()),
        ("SH_BIN", bin(&opts.sh_bin, true)?),
        ("WAITPID_BIN", bin(&opts.waitpid_bin, false)?),
        ("WHIPTAIL_BIN", bin(&opts.whiptail_bin, false)?),
        (
            "PKG_DATA_DIR",
            opts.datadir().join("uwsm").display().to_string(),
        ),
        (
            "PKG_LIBEXEC_DIR",
            under(&opts.prefix, &opts.libexecdir)
                .join("uwsm")
                .display()
                .to_string(),
        ),
        ("FUMON_PRESET", preset(!opts.no_fumon_preset)),
        ("TTYAUTOLOCK_PRESET", preset(opts.ttyautolock_preset)),
    ]))
}

fn copy(src: PathBuf, dest: PathBuf, mode: Option<u32>) -> Item {
    Item {
        source: Source::Copy(src),
        dest,
        mode,
    }
}

fn sorted_dir(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut entries = fs::read_dir(dir)
        .with_context(|| format!("reading {}", dir.display()))?
        .map(|e| e.map(|e| e.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    entries.sort();
    Ok(entries)
}

fn script_items(opts: &InstallOpts, bindir: &Path, root: &Path) -> Vec<Item> {
    let mut items = Vec::new();
    let scripts = root.join("scripts");
    for (on, script) in [
        (opts.uuctl, "uuctl"),
        (opts.fumon, "fumon"),
        (opts.ttyautolock, "ttyautolock"),
        (opts.wait_tray, "wait-tray"),
        (opts.uwsm_app, "uwsm-app"),
    ] {
        if on {
            items.push(copy(
                scripts.join(format!("{script}.sh")),
                bindir.join(script),
                Some(0o755),
            ));
        }
    }
    if opts.uuctl {
        items.push(copy(
            scripts.join("uuctl.desktop"),
            opts.datadir().join("applications/uuctl.desktop"),
            Some(0o644),
        ));
    }
    if opts.uwsm_app {
        for link in [
            "uwsm-terminal",
            "uwsm-terminal-service",
            "uwsm-terminal-scope",
        ] {
            items.push(Item {
                source: Source::Symlink(PathBuf::from("uwsm-app")),
                dest: bindir.join(link),
                mode: None,
            });
        }
    }
    items
}

pub fn plan(opts: &InstallOpts, vars: &BTreeMap<&str, String>) -> Result<Vec<Item>> {
    let root = repo_root();
    let bindir = opts.bindir();
    let unitdir = opts.prefix.join("lib/systemd/user");
    let presetdir = opts.prefix.join("lib/systemd/user-preset");
    let libexec = PathBuf::from(&vars["PKG_LIBEXEC_DIR"]);
    let rendered = |src: PathBuf, dest: PathBuf| -> Result<Item> {
        let text =
            fs::read_to_string(&src).with_context(|| format!("reading {}", src.display()))?;
        Ok(Item {
            source: Source::Rendered(render(&text, vars)?),
            dest,
            mode: Some(0o644),
        })
    };

    let mut items = vec![Item {
        source: Source::Built(target_dir().join("release/uwsm")),
        dest: bindir.join("uwsm"),
        mode: Some(0o755),
    }];
    for f in ["prepare-env.sh", "signal-handler.sh"] {
        items.push(copy(
            root.join("uwsm-libexec").join(f),
            libexec.join(f),
            Some(0o755),
        ));
    }
    let plugindir = PathBuf::from(&vars["PKG_DATA_DIR"]).join("plugins");
    for src in sorted_dir(&root.join("uwsm-plugins"))? {
        if let Some(name) = src.file_name() {
            items.push(copy(src.clone(), plugindir.join(name), None));
        }
    }
    for u in STATIC_UNITS {
        items.push(copy(
            root.join("systemd/user").join(u),
            unitdir.join(u),
            Some(0o644),
        ));
    }
    for u in TEMPLATED_UNITS {
        items.push(rendered(
            root.join(format!("systemd/user/{u}.in")),
            unitdir.join(u),
        )?);
    }
    if opts.fumon {
        items.push(copy(
            root.join("systemd/user/fumon.service"),
            unitdir.join("fumon.service"),
            Some(0o644),
        ));
        items.push(rendered(
            root.join("systemd/user-preset/80-fumon.preset.in"),
            presetdir.join("80-fumon.preset"),
        )?);
    }
    if opts.ttyautolock {
        items.push(copy(
            root.join("systemd/user/ttyautolock@.service"),
            unitdir.join("ttyautolock@.service"),
            Some(0o644),
        ));
        items.push(rendered(
            root.join("systemd/user-preset/80-ttyautolock.preset.in"),
            presetdir.join("80-ttyautolock.preset"),
        )?);
    }
    items.extend(script_items(opts, &bindir, &root));
    let mandir = under(&opts.prefix, &opts.mandir);
    for page in man_pages(opts) {
        let section = page.rsplit('.').next().unwrap_or_default();
        items.push(Item {
            source: Source::Built(target_dir().join("man").join(page)),
            dest: mandir.join(format!("man{section}")).join(page),
            mode: Some(0o644),
        });
    }
    let docdir = opts.docdir();
    items.push(copy(
        root.join("README.md"),
        docdir.join("README.md"),
        Some(0o644),
    ));
    for src in sorted_dir(&root.join("example-units"))? {
        if let Some(name) = src.file_name() {
            items.push(copy(
                src.clone(),
                docdir.join(&opts.doc_examples_subdir).join(name),
                None,
            ));
        }
    }
    items.push(copy(
        root.join("LICENSE"),
        opts.licensedir().join("LICENSE"),
        Some(0o644),
    ));
    Ok(items)
}

fn place(destdir: &Path, dest: &Path) -> PathBuf {
    destdir.join(dest.strip_prefix("/").unwrap_or(dest))
}

fn replace_with_symlink(target: &Path, out: &Path) -> Result<()> {
    if fs::symlink_metadata(out).is_ok() {
        fs::remove_file(out)?;
    }
    symlink(target, out).with_context(|| format!("linking {}", out.display()))
}

/// Writes every item under `destdir`, replacing existing files.
pub fn apply(items: &[Item], destdir: &Path) -> Result<()> {
    for item in items {
        let out = place(destdir, &item.dest);
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent)?;
        }
        match &item.source {
            Source::Symlink(target) => {
                replace_with_symlink(target, &out)?;
                continue;
            }
            Source::Copy(src) if fs::symlink_metadata(src)?.is_symlink() => {
                replace_with_symlink(&fs::read_link(src)?, &out)?;
                continue;
            }
            Source::Copy(src) | Source::Built(src) => {
                if fs::symlink_metadata(&out).is_ok() {
                    fs::remove_file(&out)?;
                }
                fs::copy(src, &out).with_context(|| format!("copying {}", src.display()))?;
            }
            Source::Rendered(text) => fs::write(&out, text)?,
        }
        if let Some(mode) = item.mode {
            fs::set_permissions(&out, fs::Permissions::from_mode(mode))?;
        }
    }
    Ok(())
}

fn build_man_pages(opts: &InstallOpts) -> Result<()> {
    let pages = man_pages(opts);
    if pages.is_empty() {
        return Ok(());
    }
    let out_dir = target_dir().join("man");
    fs::create_dir_all(&out_dir)?;
    for page in pages {
        let input = fs::File::open(repo_root().join("man").join(format!("{page}.scd")))?;
        let output = fs::File::create(out_dir.join(page))?;
        let status = match Command::new("scdoc").stdin(input).stdout(output).status() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                bail!("scdoc not found; install it or pass --no-man-pages")
            }
            other => other?,
        };
        if !status.success() {
            bail!("scdoc failed on {page}: {status}");
        }
    }
    Ok(())
}

/// Release build with paths baked in. `--target-dir` pins where the binary lands, so a
/// cargo config `build.target-dir` can't leave a stale binary at the path `plan` installs.
pub fn release_build(vars: &BTreeMap<&str, String>) -> Command {
    let mut cmd = Command::new(env!("CARGO"));
    cmd.args([
        "build",
        "--release",
        "--locked",
        "-p",
        "uwsm",
        "--target-dir",
    ])
    .arg(target_dir())
    .env("UWSM_BIN_PATH", &vars["BIN_PATH"])
    .env("UWSM_SH_BIN", &vars["SH_BIN"])
    .env("UWSM_WAITPID_BIN", &vars["WAITPID_BIN"])
    .env("UWSM_WHIPTAIL_BIN", &vars["WHIPTAIL_BIN"])
    .env("UWSM_PKG_LIBEXEC_DIR", &vars["PKG_LIBEXEC_DIR"]);
    cmd
}

pub fn install(opts: &InstallOpts) -> Result<()> {
    let vars = template_vars(opts)?;
    let status = release_build(&vars).status()?;
    if !status.success() {
        bail!("cargo build failed: {status}");
    }
    build_man_pages(opts)?;
    apply(&plan(opts, &vars)?, &opts.destdir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct T {
        #[command(flatten)]
        opts: InstallOpts,
    }

    fn opts(args: &[&str]) -> InstallOpts {
        T::parse_from(std::iter::once("t").chain(args.iter().copied())).opts
    }

    fn dests(o: &InstallOpts) -> Vec<String> {
        plan(o, &template_vars(o).unwrap())
            .unwrap()
            .into_iter()
            .map(|i| i.dest.display().to_string())
            .collect()
    }

    #[test]
    fn plan_default_has_core_files_only() {
        let d = dests(&opts(&[]));
        for want in [
            "/usr/bin/uwsm",
            "/usr/libexec/uwsm/prepare-env.sh",
            "/usr/lib/systemd/user/wayland-wm@.service",
        ] {
            assert!(d.iter().any(|x| x == want), "missing {want}");
        }
        for unwanted in ["/usr/bin/uuctl", "/usr/lib/systemd/user/fumon.service"] {
            assert!(!d.iter().any(|x| x == unwanted), "unexpected {unwanted}");
        }
    }

    #[test]
    fn plan_arch_libexecdir_moves_libexec_and_bin_path_var() {
        let o = opts(&["--libexecdir", "lib"]);
        assert!(
            dests(&o)
                .iter()
                .any(|x| x == "/usr/lib/uwsm/prepare-env.sh")
        );
        assert_eq!(
            template_vars(&o).unwrap()["PKG_LIBEXEC_DIR"],
            "/usr/lib/uwsm"
        );
    }

    #[test]
    fn plan_uwsm_app_adds_three_symlinks() {
        let o = opts(&["--uwsm-app"]);
        let links: Vec<_> = plan(&o, &template_vars(&o).unwrap())
            .unwrap()
            .into_iter()
            .filter(|i| matches!(&i.source, Source::Symlink(t) if t == Path::new("uwsm-app")))
            .map(|i| i.dest.display().to_string())
            .collect();
        assert_eq!(
            links,
            [
                "/usr/bin/uwsm-terminal",
                "/usr/bin/uwsm-terminal-service",
                "/usr/bin/uwsm-terminal-scope"
            ]
        );
    }

    #[test]
    fn canonicalize_bin_errors_when_required_missing() {
        assert!(canonicalize_bin("no-such-bin-xyz", true, OsStr::new("/nonexistent")).is_err());
    }

    #[test]
    fn canonicalize_bin_keeps_name_when_optional_missing() {
        assert_eq!(
            canonicalize_bin("waitpid", false, OsStr::new("/nonexistent")).unwrap(),
            "waitpid"
        );
    }

    #[test]
    fn release_build_targets_the_dir_install_reads_from() {
        let o = opts(&[]);
        let cmd = release_build(&template_vars(&o).unwrap());
        let args: Vec<_> = cmd.get_args().collect();
        let at = args
            .iter()
            .position(|a| *a == "--target-dir")
            .expect("--target-dir passed");
        assert_eq!(args[at + 1], target_dir().as_os_str());
    }

    #[test]
    fn apply_writes_rendered_unit_with_mode_644() {
        let o = opts(&[]);
        let items: Vec<_> = plan(&o, &template_vars(&o).unwrap())
            .unwrap()
            .into_iter()
            .filter(|i| i.dest.ends_with("wayland-wm@.service"))
            .collect();
        let dir = tempfile::tempdir().unwrap();
        apply(&items, dir.path()).unwrap();
        let path = dir.path().join("usr/lib/systemd/user/wayland-wm@.service");
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("ExecStart=/usr/bin/uwsm aux exec -- %I")
        );
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o644);
    }
}
