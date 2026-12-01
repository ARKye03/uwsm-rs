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
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

struct Daemon {
    dir: tempfile::TempDir,
    child: Child,
}

fn exe(path: &Path, content: &str) {
    fs::write(path, content).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn path_var(dir: &Path) -> String {
    format!("{}:/usr/bin:/bin", dir.join("bin").display())
}

fn run_dir(dir: &Path) -> PathBuf {
    dir.join("run")
}

fn start() -> Daemon {
    let dir = tempfile::tempdir().unwrap();
    let (bin, run) = (dir.path().join("bin"), run_dir(dir.path()));
    fs::create_dir(&bin).unwrap();
    fs::create_dir(&run).unwrap();
    fs::set_permissions(&run, fs::Permissions::from_mode(0o700)).unwrap();
    for stub in ["systemctl", "notify-send", "okbin"] {
        exe(&bin.join(stub), "#!/bin/sh\nexit 0\n");
    }
    exe(
        &bin.join("systemd-run"),
        "#!/bin/sh\nprintf 'arg:%s\\n' \"$@\"\n",
    );
    let child = Command::new(env!("CARGO_BIN_EXE_uwsm"))
        .args(["aux", "app-daemon"])
        .env_clear()
        .env("PATH", path_var(dir.path()))
        .env("XDG_RUNTIME_DIR", &run)
        .env("HOME", dir.path())
        .env("XDG_CURRENT_DESKTOP", "test")
        .env("MANAGERPID", std::process::id().to_string())
        .stdout(fs::File::create(dir.path().join("out")).unwrap())
        .stderr(fs::File::create(dir.path().join("err")).unwrap())
        .spawn()
        .unwrap();
    let mut d = Daemon { dir, child };
    let deadline = Instant::now() + Duration::from_secs(5);
    while !(run.join("uwsm-app-daemon-in").exists() && run.join("uwsm-app-daemon-out").exists()) {
        if Instant::now() > deadline || d.child.try_wait().unwrap().is_some() {
            d.child.kill().ok();
            panic!("daemon did not create its fifos: {}", log(&d, "err"));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    d
}

fn log(d: &Daemon, name: &str) -> String {
    fs::read_to_string(d.dir.path().join(name)).unwrap_or_default()
}

fn client(d: &Daemon, args: &[&str]) -> Output {
    Command::new("sh")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/uwsm-app.sh"))
        .args(args)
        .env_clear()
        .env("PATH", path_var(d.dir.path()))
        .env("XDG_RUNTIME_DIR", run_dir(d.dir.path()))
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn wait_exit(d: &mut Daemon) -> Option<i32> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(s) = d.child.try_wait().unwrap() {
            return s.code();
        }
        if Instant::now() > deadline {
            d.child.kill().ok();
            d.child.wait().ok();
            panic!("daemon did not exit");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn stop(mut d: Daemon) {
    client(&d, &["stop"]);
    wait_exit(&mut d);
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn client_ping_gets_pong() {
    let d = start();
    let out = client(&d, &["ping"]);
    stop(d);
    assert_eq!(text(&out.stdout), "pong\n");
    assert_eq!(out.status.code(), Some(0));
}

#[test]
fn client_round_trip_execs_systemd_run() {
    let d = start();
    let out = client(&d, &["okbin", "x y"]);
    stop(d);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let lines: Vec<String> = text(&out.stdout).lines().map(str::to_owned).collect();
    let unit = lines
        .iter()
        .find(|l| l.starts_with("arg:--unit=app-test-okbin-"))
        .unwrap();
    let hex = unit
        .trim_start_matches("arg:--unit=app-test-okbin-")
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
fn client_round_trip_keeps_hostile_args() {
    let d = start();
    let out = client(&d, &["okbin", "it's", "$HOME", "", "*", "a\nb"]);
    stop(d);
    let stdout = text(&out.stdout);
    let tail: Vec<&str> = stdout.lines().skip_while(|l| *l != "arg:--").collect();
    assert_eq!(
        tail,
        [
            "arg:--",
            "arg:okbin",
            "arg:it's",
            "arg:$HOME",
            "arg:",
            "arg:*",
            "arg:a",
            "b"
        ],
        "{out:?}"
    );
}

#[test]
fn client_gets_app_error() {
    let d = start();
    let out = client(&d, &["nobin"]);
    stop(d);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(text(&out.stderr), "Error: Command not found: \"nobin\"\n");
}

#[test]
fn client_gets_invalid_arguments() {
    let d = start();
    let out = client(&d, &["-t", "bogus", "okbin"]);
    stop(d);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(text(&out.stderr), "Invalid arguments: app -t bogus okbin\n");
}

#[test]
fn client_stop_ends_daemon() {
    let mut d = start();
    let out = client(&d, &["stop"]);
    assert_eq!(text(&out.stdout), "Stopping app daemon.\n");
    assert_eq!(wait_exit(&mut d), Some(0));
    assert!(log(&d, "out").contains("Exiting."), "{}", log(&d, "out"));
    assert!(
        log(&d, "err").starts_with("Launching app daemon"),
        "{}",
        log(&d, "err")
    );
}

#[test]
fn sigterm_stops_daemon_cleanly() {
    let mut d = start();
    let pid = d.child.id().to_string();
    Command::new("kill").args(["-TERM", &pid]).status().unwrap();
    assert_eq!(wait_exit(&mut d), Some(0));
    assert!(
        log(&d, "out").contains("Received signal 15, stopping app daemon..."),
        "{}",
        log(&d, "out")
    );
}
