#![expect(
    clippy::unwrap_used,
    reason = "test helper outside #[test]; a spawn failure should fail the test"
)]

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::process::{Command, Output};

fn uwsm<I: IntoIterator<Item = S>, S: AsRef<OsStr>>(args: I) -> Output {
    Command::new(env!("CARGO_BIN_EXE_uwsm"))
        .args(args)
        .env_remove("UWSM_UNIT_RUNG")
        .env_remove("UWSM_TWEAKS")
        .env_remove("UWSM_APP_UNIT_TYPE")
        .output()
        .unwrap()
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
    let out = uwsm(["check", "is-active"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("not yet ported"));
}

#[test]
fn non_utf8_app_arg_is_accepted() {
    let out = uwsm([OsStr::new("app"), OsStr::from_bytes(b"caf\xe9.txt")]);
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn invalid_env_preset_warns_on_stderr() {
    let out = Command::new(env!("CARGO_BIN_EXE_uwsm"))
        .args(["check", "is-active"])
        .env("UWSM_UNIT_RUNG", "bogus")
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains(r#"Warning: invalid UWSM_UNIT_RUNG value "bogus""#)
    );
}
