//! Scripted `SystemdManager` for tests (plan 5 reuses it).

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use serde_json::{Value, json};
use zbus::zvariant::{OwnedValue, Str};

use super::{DbusError, Job, SessionEx, SystemdManager, UnitStatus};
use crate::cmd::login::Logind;
use crate::env::Env;

#[derive(Default)]
pub(crate) struct FakeBus {
    pub(crate) units: RefCell<VecDeque<Vec<UnitStatus>>>,
    pub(crate) jobs: RefCell<VecDeque<Vec<Job>>>,
    pub(crate) systemd_vars: Env,
    pub(crate) dbus_unit_id: String,
    pub(crate) stop_job: String,
    pub(crate) calls: RefCell<Vec<Value>>,
    pub(crate) vars_seq: RefCell<VecDeque<Env>>,
    pub(crate) unit_props: BTreeMap<(String, String), OwnedValue>,
    pub(crate) sessions: Vec<SessionEx>,
    pub(crate) session_props: BTreeMap<(String, String), OwnedValue>,
}

fn no_such_property() -> DbusError {
    DbusError::Zbus(zbus::Error::Failure("no such property".into()))
}

pub(crate) fn job_with_path(unit: &str, job_type: &str, path: &str) -> Job {
    Job {
        path: path.to_owned(),
        ..job(unit, job_type)
    }
}

impl Logind for FakeBus {
    fn list_login_sessions_ex(&self) -> Result<Vec<SessionEx>, DbusError> {
        Ok(self.sessions.clone())
    }
    fn get_session_property(
        &self,
        session_id: &str,
        property: &str,
    ) -> Result<OwnedValue, DbusError> {
        self.session_props
            .get(&(session_id.to_owned(), property.to_owned()))
            .map(OwnedValue::try_clone)
            .transpose()?
            .ok_or_else(no_such_property)
    }
}

pub(crate) fn unit(name: &str, description: &str, active_state: &str) -> UnitStatus {
    UnitStatus {
        name: name.to_owned(),
        description: description.to_owned(),
        active_state: active_state.to_owned(),
        ..UnitStatus::default()
    }
}

pub(crate) fn job(unit: &str, job_type: &str) -> Job {
    Job {
        unit: unit.to_owned(),
        job_type: job_type.to_owned(),
        ..Job::default()
    }
}

fn pop<T: Clone + Default>(q: &RefCell<VecDeque<T>>) -> T {
    let mut q = q.borrow_mut();
    if q.len() > 1 {
        q.pop_front().unwrap_or_default()
    } else {
        q.front().cloned().unwrap_or_default()
    }
}

impl FakeBus {
    fn record(&self, v: Value) {
        self.calls.borrow_mut().push(v);
    }
}

impl SystemdManager for FakeBus {
    fn reload_systemd(&self) -> Result<(), DbusError> {
        self.record(json!(["reload_systemd"]));
        Ok(())
    }
    fn list_systemd_jobs(&self) -> Result<Vec<Job>, DbusError> {
        self.record(json!(["list_systemd_jobs"]));
        Ok(pop(&self.jobs))
    }
    fn list_units_by_patterns(
        &self,
        states: &[&str],
        patterns: &[&str],
    ) -> Result<Vec<UnitStatus>, DbusError> {
        self.record(json!(["list_units_by_patterns", states, patterns]));
        Ok(pop(&self.units))
    }
    fn stop_unit(&self, unit: &str, job_mode: &str) -> Result<String, DbusError> {
        self.record(json!(["stop_unit", unit, job_mode]));
        Ok(self.stop_job.clone())
    }
    fn get_systemd_vars(&self) -> Result<Env, DbusError> {
        self.record(json!(["get_systemd_vars"]));
        if !self.vars_seq.borrow().is_empty() {
            return Ok(pop(&self.vars_seq));
        }
        Ok(self.systemd_vars.clone())
    }
    fn set_systemd_vars(&self, vars: &Env) -> Result<(), DbusError> {
        self.record(json!(["set_systemd_vars", vars]));
        Ok(())
    }
    fn unset_systemd_vars(&self, names: &[&str]) -> Result<(), DbusError> {
        let mut sorted = names.to_vec();
        sorted.sort_unstable();
        self.record(json!(["unset_systemd_vars", sorted]));
        Ok(())
    }
    fn set_dbus_vars(&self, vars: &Env) -> Result<(), DbusError> {
        self.record(json!(["set_dbus_vars", vars]));
        Ok(())
    }
    fn get_unit_property(
        &self,
        unit_id: &str,
        property: &str,
        skip_generic: bool,
    ) -> Result<OwnedValue, DbusError> {
        self.record(json!([
            "get_unit_property",
            unit_id,
            property,
            skip_generic
        ]));
        if unit_id == "dbus.service" && property == "Id" {
            return Ok(OwnedValue::from(Str::from(self.dbus_unit_id.clone())));
        }
        self.unit_props
            .get(&(unit_id.to_owned(), property.to_owned()))
            .map(OwnedValue::try_clone)
            .transpose()?
            .ok_or_else(no_such_property)
    }
    fn sleep(&self, duration: Duration) {
        self.record(json!(["sleep", duration.as_secs_f64()]));
    }
}
