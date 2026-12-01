#![expect(
    clippy::unwrap_used,
    reason = "test helper outside #[test]; a spawn failure should fail the test"
)]

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::process::{Command, Output};

const CLEARED: [&str; 7] = [
    "UWSM_UNIT_RUNG",
    "UWSM_TWEAKS",
    "UWSM_APP_UNIT_TYPE",
    "DEBUG",
    "UWSM_DEBUG",
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_RUNTIME_DIR",
];

fn uwsm_with<I: IntoIterator<Item = S>, S: AsRef<OsStr>>(args: I, env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_uwsm"));
    cmd.args(args);
    for k in CLEARED {
        cmd.env_remove(k);
    }
    cmd.envs(env.iter().copied()).output().unwrap()
}

fn uwsm<I: IntoIterator<Item = S>, S: AsRef<OsStr>>(args: I) -> Output {
    uwsm_with(args, &[])
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn version_prints_name_and_version() {
    let out = uwsm(["-v"]);
    assert_eq!(
        (
            String::from_utf8_lossy(&out.stdout).as_ref(),
            out.status.code()
        ),
        ("uwsm 0.28.0\n", Some(0))
    );
}

#[test]
fn missing_subcommand_exits_2() {
    assert_eq!(uwsm::<[&str; 0], &str>([]).status.code(), Some(2));
}

#[test]
fn parsed_command_exits_1_not_ported() {
    let out = uwsm(["app", "uwsm-smoke-no-such-cmd"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("not yet ported"));
}

#[test]
fn non_utf8_app_arg_is_accepted() {
    let out = uwsm([OsStr::new("app"), OsStr::from_bytes(b"caf\xe9.txt")]);
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn invalid_env_preset_warns_on_stdout() {
    let out = uwsm_with(["check", "is-active"], &[("UWSM_UNIT_RUNG", "bogus")]);
    assert!(
        text(&out.stdout)
            .contains(r#"invalid UWSM_UNIT_RUNG value "bogus" ignored and set to "run"."#),
        "{out:?}"
    );
    assert!(!text(&out.stderr).contains("Warning:"));
}

#[test]
fn invalid_debug_value_warns_first() {
    let out = uwsm_with(["check", "is-active"], &[("DEBUG", "maybe")]);
    assert_eq!(
        text(&out.stdout).lines().next(),
        Some(
            r#"Expected boolean or numeric or empty value for DEBUG, got "maybe", assuming False"#
        )
    );
}

#[test]
fn empty_uwsm_debug_overrides_debug() {
    let out = uwsm_with(
        ["check", "is-active"],
        &[("UWSM_DEBUG", ""), ("DEBUG", "maybe")],
    );
    assert!(!text(&out.stdout).contains("Expected boolean"));
    assert!(!text(&out.stderr).contains("END_DEBUG"));
}

#[test]
fn debug_prints_parsed_args() {
    let out = uwsm_with(["check", "is-active"], &[("DEBUG", "1")]);
    let err = text(&out.stderr);
    assert!(
        err.contains("DEBUG src/main.rs:") && err.contains("END_DEBUG"),
        "{err}"
    );
}

#[test]
fn closed_output_streams_do_not_panic() {
    let mut cmd = Command::new("sh");
    cmd.args([
        "-c",
        r#""$0" check is-active >&- 2>&-"#,
        env!("CARGO_BIN_EXE_uwsm"),
    ]);
    for k in CLEARED {
        cmd.env_remove(k);
    }
    assert_eq!(cmd.output().unwrap().status.code(), Some(1));
}

#[test]
#[ignore = "needs live session"]
fn live_stage_round_trip() {
    let out = Command::new(env!("CARGO_BIN_EXE_uwsm"))
        .env("__UWSM_AUTOREADY", "leaf")
        .env("__UWSM_AUTOREADY_ID", "bogus")
        .env("__UWSM_AUTOREADY_ID_UNIT_STRING", "bogus")
        .env("UWSM_WAIT_VARNAMES_TIMEOUT", "1")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stdout).contains("Autoready failed:"), "{out:?}");
}
