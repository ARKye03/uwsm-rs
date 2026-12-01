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

/// Python's set-order and journal-prefix normalization (`gen_session.py` `normalize`).
pub(crate) fn normalize(text: &str) -> String {
    const SET_HEADERS: [&str; 2] = [
        "Exporting variables to systemd user manager:",
        "Removing variables from systemd user manager:",
    ];
    const SET_MSGS: [&str; 5] = [
        "Expected variables appeared in activation environment:",
        "Still expecting:",
        "Expecting variables to appear in activation environment:",
        "Still waiting for variables in activation environment, nearing timeout:",
        "Timed out waiting for variables in activation environment:",
    ];
    let lines: Vec<String> = text
        .split('\n')
        .map(|l| {
            let b = l.as_bytes();
            if b.len() >= 3 && b[0] == b'<' && (b'0'..=b'7').contains(&b[1]) && b[2] == b'>' {
                l[3..].to_owned()
            } else {
                l.to_owned()
            }
        })
        .collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].clone();
        i += 1;
        if SET_HEADERS.contains(&line.as_str()) {
            out.push(line);
            let j = (i..lines.len())
                .find(|&j| !lines[j].starts_with("  "))
                .unwrap_or(lines.len());
            let mut block = lines[i..j].to_vec();
            block.sort();
            out.extend(block);
            i = j;
        } else if SET_MSGS.contains(&line.as_str()) && i < lines.len() && lines[i].starts_with("  ")
        {
            out.push(line);
            let mut items: Vec<&str> = lines[i][2..].split(", ").collect();
            items.sort_unstable();
            out.push(format!("  {}", items.join(", ")));
            i += 1;
        } else {
            out.push(line);
        }
    }
    out.join("\n")
}

/// One recorded `main()` case set up for Rust: tree, env, buses, host.
pub(crate) struct MainCase {
    pub(crate) dir: tempfile::TempDir,
    pub(crate) env: Vec<(String, String)>,
    pub(crate) session: FakeBus,
    pub(crate) system: FakeBus,
    pub(crate) host: FakeHost,
    pub(crate) dirs: crate::xdg::BaseDirs,
    pub(crate) argv: Vec<OsString>,
}

impl MainCase {
    pub(crate) fn new(case: &Value) -> Self {
        let f = session_fixture();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        crate::entry::testutil::build_tree(root, &f["corpus"]);
        if let Some(t) = case.get("tree") {
            crate::entry::testutil::build_tree(root, t);
        }
        let sub = |s: &str| crate::entry::testutil::sub_root(s, root);
        let mut env: Vec<(String, String)> = f["base_env"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), sub(v.as_str().unwrap())))
            .collect();
        env.push(("MANAGERPID".into(), "4243".into()));
        if let Some(e) = case.get("env").and_then(Value::as_object) {
            for (k, v) in e {
                env.retain(|(ek, _)| ek != k);
                env.push((k.clone(), sub(v.as_str().unwrap())));
            }
        }
        let script = case.get("script").cloned().unwrap_or_else(|| json!({}));
        let session = bus_from(script.get("session").unwrap_or(&json!({})));
        let system = bus_from(script.get("system").unwrap_or(&json!({})));
        let mut host = FakeHost {
            os_env: env.iter().cloned().collect(),
            ..FakeHost::default()
        };
        host.fg_vt = case
            .get("fg_vt")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok());
        host.login_uid = if case.get("login").is_some_and(|l| !l.is_null()) {
            Ok(1000)
        } else {
            Err("no login uid".into())
        };
        if let Some(sh) = case.get("shell") {
            host.shell = ProcOutput {
                status: i32::try_from(sh[0].as_i64().unwrap()).unwrap(),
                stdout: sh[1].as_str().unwrap().as_bytes().to_vec(),
                stderr: sh[2].as_str().unwrap().as_bytes().to_vec(),
            };
        }
        host.run_checked_rc = case
            .get("systemctl_rc")
            .and_then(Value::as_i64)
            .map_or(0, |v| i32::try_from(v).unwrap());
        let lookup = env.clone();
        let dirs = crate::xdg::BaseDirs::from_env(|k| {
            lookup
                .iter()
                .rev()
                .find(|(ek, _)| ek == k)
                .map(|(_, v)| OsString::from(v))
        });
        let argv = case["argv"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| OsString::from(sub(a.as_str().unwrap())))
            .collect();
        Self {
            dir,
            env,
            session,
            system,
            host,
            dirs,
            argv,
        }
    }

    pub(crate) fn root(&self) -> &std::path::Path {
        self.dir.path()
    }

    pub(crate) fn lookup(&self, k: &str) -> Option<String> {
        self.env
            .iter()
            .rev()
            .find(|(ek, _)| ek == k)
            .map(|(_, v)| v.clone())
    }

    /// Runs `f` under capture and compares with the recording; returns mismatch lines.
    pub(crate) fn check(
        &self,
        case: &Value,
        f: impl FnOnce(&super::Deps<'_, FakeBus, FakeHost>) -> anyhow::Result<super::Outcome>,
    ) -> Vec<String> {
        self.check_flags(case, (false, false), f)
    }

    /// `check` with the `nostdout`/`nowarn` output flags set for the run.
    pub(crate) fn check_flags(
        &self,
        case: &Value,
        (nostdout, nowarn): (bool, bool),
        f: impl FnOnce(&super::Deps<'_, FakeBus, FakeHost>) -> anyhow::Result<super::Outcome>,
    ) -> Vec<String> {
        let runtime = self.lookup("XDG_RUNTIME_DIR").map(std::path::PathBuf::from);
        let env = |k: &str| self.lookup(k);
        let deps = super::Deps {
            session: &self.session,
            system: &self.system,
            host: &self.host,
            runtime_dir: runtime.as_deref(),
            dirs: &self.dirs,
            env: &env,
        };
        let (outcome, c) = crate::output::capture_with(nostdout, nowarn, || match f(&deps) {
            Ok(o) => o,
            Err(e) => {
                crate::output::error(&e);
                super::Outcome::Exit(1)
            }
        });
        let rs = self.root().to_str().unwrap().to_owned();
        let rel = |s: &str| s.replace(&rs, "$ROOT");
        let (exit, exec) = match outcome {
            super::Outcome::Exit(n) => (json!(n), Value::Null),
            super::Outcome::Exec(spec) => {
                let mut e = json!({"argv": spec.argv.iter().map(|a| rel(&a.to_string_lossy())).collect::<Vec<_>>()});
                if !spec.env.is_empty() {
                    e["env"] = spec
                        .env
                        .iter()
                        .map(|(k, v)| (k.clone(), Value::from(v.clone())))
                        .collect::<serde_json::Map<_, _>>()
                        .into();
                }
                (json!(0), e)
            }
        };
        let omit: Vec<Value> = case
            .get("omit_calls")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let split = |bus: &FakeBus| -> (Vec<Value>, Vec<Value>) {
            bus.calls
                .borrow()
                .iter()
                .filter(|c| !omit.contains(&c[0]))
                .cloned()
                .partition(|c| c[0] != "sleep")
        };
        let (session_calls, session_sleeps) = split(&self.session);
        let (system_calls, system_sleeps) = split(&self.system);
        let sleeps: Vec<Value> = system_sleeps
            .iter()
            .chain(&session_sleeps)
            .map(|c| c[1].clone())
            .collect();
        let notes: Vec<Value> = c.notify.iter().map(|n| json!({"summary": n.summary, "icon": n.icon, "body": rel(&n.body), "urgency": n.urgency})).collect();
        let proc: Value = serde_json::from_str(&rel(&Value::from(
            self.host.calls.borrow().clone(),
        )
        .to_string()))
        .unwrap();
        let calls: Value = serde_json::from_str(&rel(
            &json!({"session": session_calls, "system": system_calls}).to_string(),
        ))
        .unwrap();
        let mut files = serde_json::Map::new();
        for top in ["run", "home/.config"] {
            collect_files(self.root(), &self.root().join(top), &mut files);
        }
        for v in files.values_mut() {
            *v = Value::from(rel(v.as_str().unwrap_or_default()));
        }
        let builtin = case.get("builtin_error").is_some() || !case["raises"].is_null();
        let mut got = vec![
            ("exit", exit),
            ("exec", exec),
            ("stdout", Value::from(normalize(&rel(&c.stdout)))),
            ("notify", Value::from(notes)),
            ("calls", calls),
            ("sleeps", Value::from(sleeps)),
            ("proc", proc),
            ("files", Value::from(files)),
        ];
        if !builtin {
            got.push(("stderr", Value::from(normalize(&rel(&c.stderr)))));
        }
        let mut bad = Vec::new();
        for (k, v) in got {
            if v != case[k] {
                bad.push(format!("{} {k}: got {v} want {}", case["name"], case[k]));
            }
        }
        bad
    }
}

fn collect_files(
    root: &std::path::Path,
    dir: &std::path::Path,
    out: &mut serde_json::Map<String, Value>,
) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for e in entries {
        let p = e.path();
        if p.is_dir() {
            collect_files(root, &p, out);
        } else if p.is_file() {
            let rel = p.strip_prefix(root).unwrap().to_string_lossy().into_owned();
            out.insert(
                rel,
                Value::from(String::from_utf8_lossy(&std::fs::read(&p).unwrap()).into_owned()),
            );
        }
    }
}

/// Scripted `select` terminal: columns, tty flags and the whiptail answer from a case.
pub(crate) struct FakeMenu<'a> {
    pub(crate) columns: Option<u16>,
    pub(crate) tty: (bool, bool),
    pub(crate) whiptail: (i32, String),
    pub(crate) calls: &'a RefCell<Vec<Value>>,
}

impl<'a> FakeMenu<'a> {
    pub(crate) fn from_case(case: &Value, calls: &'a RefCell<Vec<Value>>) -> Self {
        let tty = match case.get("tty") {
            Some(Value::Array(a)) => (a[0].as_bool().unwrap(), a[1].as_bool().unwrap()),
            Some(Value::Bool(b)) => (*b, *b),
            _ => (false, false),
        };
        let whiptail = case.get("whiptail").map_or((1, String::new()), |w| {
            (
                i32::try_from(w[0].as_i64().unwrap()).unwrap(),
                w[1].as_str().unwrap().to_owned(),
            )
        });
        Self {
            columns: case
                .get("columns")
                .and_then(Value::as_u64)
                .map(|c| u16::try_from(c).unwrap()),
            tty,
            whiptail,
            calls,
        }
    }
}

impl crate::cmd::select::MenuHost for FakeMenu<'_> {
    fn columns(&self) -> std::io::Result<u16> {
        self.columns
            .ok_or_else(|| std::io::Error::other("Inappropriate ioctl for device"))
    }
    fn stdin_is_tty(&self) -> bool {
        self.tty.0
    }
    fn stdout_is_tty(&self) -> bool {
        self.tty.1
    }
    fn run_whiptail(&self, argv: &[String]) -> std::io::Result<(i32, String)> {
        self.calls.borrow_mut().push(json!(["whiptail", argv]));
        Ok(self.whiptail.clone())
    }
}
