#![expect(
    clippy::unwrap_used,
    reason = "test helpers; a setup failure should fail the test"
)]
#![expect(
    clippy::case_sensitive_file_extension_comparisons,
    reason = "unit names are lowercase by construction"
)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};

const STUB: &str = "#!/bin/sh\nprintf 'arg:%s\\n' \"$@\"\nenv | grep '^DESKTOP_ENTRY_'\necho stub-err >&2\ncase \"$*\" in *fail*) exit 3;; esac\nexit 0\n";

fn exe(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn setup(stub: bool) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    exe(&dir.path().join("bin/okbin"), "#!/bin/sh\n");
    if stub {
        exe(&dir.path().join("bin/systemd-run"), STUB);
        for tool in ["env", "grep"] {
            let host = std::env::split_paths(&std::env::var_os("PATH").unwrap())
                .map(|d| d.join(tool))
                .find(|p| p.is_file())
                .unwrap();
            std::os::unix::fs::symlink(host, dir.path().join("bin").join(tool)).unwrap();
        }
    }
    let apps = dir.path().join("apps/applications");
    fs::create_dir_all(&apps).unwrap();
    fs::write(
        apps.join("f.desktop"),
        "[Desktop Entry]\nType=Application\nName=F\nExec=okbin %f\n",
    )
    .unwrap();
    dir
}

fn uwsm(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let p = |s: &str| dir.join(s).to_str().unwrap().to_owned();
    Command::new(env!("CARGO_BIN_EXE_uwsm"))
        .args(args)
        .env_clear()
        .env("PATH", p("bin"))
        .env("HOME", dir)
        .env("XDG_RUNTIME_DIR", p("run"))
        .env("XDG_DATA_HOME", p("apps"))
        .env("XDG_DATA_DIRS", p("none"))
        .envs(env.iter().copied())
        .output()
        .unwrap()
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn app_execs_systemd_run() {
    let dir = setup(true);
    let out = uwsm(dir.path(), &["app", "okbin", "x y"], &[]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let lines: Vec<String> = text(&out.stdout).lines().map(str::to_owned).collect();
    let unit = lines
        .iter()
        .find(|l| l.starts_with("arg:--unit=app-uwsm-okbin-"))
        .unwrap();
    let hex = unit
        .trim_start_matches("arg:--unit=app-uwsm-okbin-")
        .trim_end_matches(".scope");
    assert!(
        unit.ends_with(".scope") && hex.len() == 8 && hex.bytes().all(|b| b.is_ascii_hexdigit()),
        "{unit}"
    );
    let rest: Vec<&str> = lines
        .iter()
        .filter(|l| !l.starts_with("arg:--unit="))
        .map(String::as_str)
        .collect();
    assert_eq!(
        rest,
        [
            "arg:--user",
            "arg:--scope",
            "arg:--slice=app-graphical.slice",
            "arg:--description=okbin",
            "arg:--quiet",
            "arg:--collect",
            "arg:--same-dir",
            "arg:--",
            "arg:okbin",
            "arg:x y"
        ]
    );
}

#[test]
fn app_drops_desktop_entry_vars() {
    let dir = setup(true);
    let out = uwsm(
        dir.path(),
        &["app", "okbin"],
        &[("DESKTOP_ENTRY_ID", "a.desktop")],
    );
    assert!(
        !text(&out.stdout)
            .lines()
            .any(|l| l.starts_with("DESKTOP_ENTRY_")),
        "{out:?}"
    );
}

#[test]
fn scope_silent_out_drops_stdout() {
    let dir = setup(true);
    let out = uwsm(dir.path(), &["app", "-S", "out", "okbin"], &[]);
    assert_eq!(text(&out.stdout), "");
    assert_eq!(text(&out.stderr), "stub-err\n");
}

#[test]
fn app_error_is_prefixed_and_exits_1() {
    let dir = setup(true);
    let out = uwsm(dir.path(), &["app", "nobin"], &[]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(text(&out.stderr), "<3>Command not found: \"nobin\"\n");
}

#[test]
fn instances_report_each_exit() {
    let dir = setup(true);
    let out = uwsm(dir.path(), &["app", "f.desktop", "/ok", "/fail"], &[]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(
        text(&out.stdout).contains("systemd-run for \"okbin /ok\" returned 0."),
        "{out:?}"
    );
    assert!(
        text(&out.stderr).contains("<3>systemd-run for \"okbin /fail\" returned 3."),
        "{out:?}"
    );
}

#[test]
fn instances_scopes_are_silenced_d043() {
    let dir = setup(true);
    let out = uwsm(
        dir.path(),
        &["app", "-S", "out", "f.desktop", "/a", "/b"],
        &[],
    );
    assert!(
        !text(&out.stdout).lines().any(|l| l.starts_with("arg:")),
        "{out:?}"
    );
}

#[test]
fn missing_systemd_run_exits_1() {
    let dir = setup(false);
    let out = uwsm(dir.path(), &["app", "okbin"], &[]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(
        text(&out.stderr),
        "<3>No such file or directory (os error 2): \"systemd-run\"\n"
    );
}
