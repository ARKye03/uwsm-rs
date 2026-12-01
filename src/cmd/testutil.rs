//! Test seams for commands: scripted host and buses, fixture helpers.

use std::cell::RefCell;
use std::ffi::OsString;
use std::sync::LazyLock;
use std::time::Duration;

use serde_json::{Value, json};
use zbus::zvariant::{OwnedValue, Str};

use super::{Autoready, Host, ProcOutput};
use crate::dbus::SessionEx;
use crate::dbus::fake::{FakeBus, job_with_path, unit};
use crate::env::Env;

pub(crate) struct FakeHost {
    pub(crate) os_env: Env,
    pub(crate) fg_vt: Option<u32>,
    pub(crate) login_uid: Result<u32, String>,
    pub(crate) shell: ProcOutput,
    pub(crate) run_checked_rc: i32,
    pub(crate) mark: String,
    pub(crate) pid: u32,
    pub(crate) calls: RefCell<Vec<Value>>,
}

impl Default for FakeHost {
    fn default() -> Self {
        Self {
            os_env: Env::new(),
            fg_vt: None,
            login_uid: Ok(1000),
            shell: ProcOutput::default(),
            run_checked_rc: 0,
            mark: "0123456789abcdef".to_owned(),
            pid: 4242,
            calls: RefCell::new(Vec::new()),
        }
    }
}

impl Host for FakeHost {
    fn os_env(&self) -> Env {
        self.os_env.clone()
    }
    fn fg_vt(&self) -> Option<u32> {
        self.fg_vt
    }
    fn login_uid(&self) -> Result<u32, String> {
        self.login_uid.clone()
    }
    fn capture(&self, argv: &[OsString], env: &Env) -> std::io::Result<ProcOutput> {
        let argv: Vec<String> = argv
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        self.calls.borrow_mut().push(json!(["capture", argv, env]));
        Ok(ProcOutput {
            status: self.shell.status,
            stdout: self.shell.stdout.clone(),
            stderr: self.shell.stderr.clone(),
        })
    }
    fn run_checked(&self, argv: &[String]) -> Result<(), String> {
        self.calls.borrow_mut().push(json!(["run", argv]));
        if self.run_checked_rc == 0 {
            Ok(())
        } else {
            Err(format!(
                "Command '{}' returned non-zero exit status {}.",
                crate::misc::shlex_join(argv),
                self.run_checked_rc
            ))
        }
    }
    fn random_mark(&self) -> String {
        self.mark.clone()
    }
    fn pid(&self) -> u32 {
        self.pid
    }
    fn monotonic(&self) -> Duration {
        Duration::ZERO
    }
    fn kill_term(&self, pid: u32) -> std::io::Result<()> {
        self.calls
            .borrow_mut()
            .push(json!(["kill", pid, "SIGTERM"]));
        Ok(())
    }
    fn spawn_autoready(&self, spec: &Autoready) -> std::io::Result<()> {
        self.calls.borrow_mut().push(json!(["spawn_autoready", {
            "mainpid": spec.mainpid, "id": spec.id, "id_unit_string": spec.id_unit_string, "env_pre": spec.env_pre,
        }]));
        Ok(())
    }
}

pub(crate) fn owned(v: &Value) -> OwnedValue {
    match v {
        Value::Bool(b) => OwnedValue::from(*b),
        Value::Number(n) => n.as_u64().and_then(|n| u32::try_from(n).ok()).map_or_else(
            || OwnedValue::from(n.as_u64().unwrap_or_default()),
            OwnedValue::from,
        ),
        Value::String(s) => OwnedValue::from(Str::from(s.clone())),
        other => panic!("unsupported fixture value {other}"),
    }
}

fn s(v: &Value) -> String {
    v.as_str().unwrap().to_owned()
}

fn env_of(v: &Value) -> Env {
    v.as_object()
        .map(|m| m.iter().map(|(k, v)| (k.clone(), s(v))).collect())
        .unwrap_or_default()
}

/// Plan 4's fake plus plan 5's fields, from a fixture `script` object.
pub(crate) fn bus_from(script: &Value) -> FakeBus {
    let q = |k: &str| -> Vec<Value> {
        script
            .get(k)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_else(|| vec![json!([])])
    };
    let props = |k: &str| -> std::collections::BTreeMap<(String, String), OwnedValue> {
        script
            .get(k)
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .map(|r| ((s(&r[0]), s(&r[1])), owned(&r[2])))
                    .collect()
            })
            .unwrap_or_default()
    };
    FakeBus {
        units: RefCell::new(
            q("units")
                .iter()
                .map(|r| {
                    r.as_array()
                        .unwrap()
                        .iter()
                        .map(|x| unit(&s(&x[0]), &s(&x[1]), &s(&x[2])))
                        .collect()
                })
                .collect(),
        ),
        jobs: RefCell::new(
            q("jobs")
                .iter()
                .map(|r| {
                    r.as_array()
                        .unwrap()
                        .iter()
                        .map(|x| {
                            job_with_path(
                                &s(&x[0]),
                                &s(&x[1]),
                                x.get(2).and_then(Value::as_str).unwrap_or_default(),
                            )
                        })
                        .collect()
                })
                .collect(),
        ),
        systemd_vars: script.get("systemd_vars").map(env_of).unwrap_or_default(),
        vars_seq: RefCell::new(
            script
                .get("vars_seq")
                .and_then(Value::as_array)
                .map(|a| a.iter().map(env_of).collect())
                .unwrap_or_default(),
        ),
        dbus_unit_id: script
            .get("dbus_unit_id")
            .map_or_else(|| "dbus-broker.service".to_owned(), s),
        stop_job: script.get("stop_job").map(s).unwrap_or_default(),
        unit_props: props("unit_props"),
        session_props: props("session_props"),
        sessions: script
            .get("sessions")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .map(|r| SessionEx {
                        id: s(&r[0]),
                        uid: u32::try_from(r[1].as_u64().unwrap()).unwrap(),
                        user: s(&r[2]),
                        seat: s(&r[3]),
                        leader: u32::try_from(r[4].as_u64().unwrap()).unwrap(),
                        class: s(&r[5]),
                        tty: s(&r[6]),
                        ..SessionEx::default()
                    })
                    .collect()
            })
            .unwrap_or_default(),
        ..FakeBus::default()
    }
}

static SESSION: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../tests/parity/fixtures/session.json")).unwrap()
});

pub(crate) fn session_fixture() -> &'static Value {
    &SESSION
}
