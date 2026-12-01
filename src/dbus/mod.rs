//! zbus port of python uwsm's `DbusInteractions`.

use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;
use std::time::Duration;

use zbus::blocking::{Connection, Proxy};
use zbus::export::serde::Serialize;
use zbus::export::serde::de::DeserializeOwned;
use zbus::proxy::CacheProperties;
use zbus::zvariant::{DynamicType, OwnedObjectPath, OwnedValue, Type, Value};

use crate::env::Env;
use crate::output::{Notification, set_notifier};

#[cfg(test)]
pub(crate) mod fake;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    System,
    Session,
}

/// `a(usssoo)` item of `ListJobs`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Job {
    pub id: u32,
    pub unit: String,
    pub job_type: String,
    pub state: String,
    pub path: String,
    pub unit_path: String,
}

/// `a(ssssssouso)` item of `ListUnitsByPatterns`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UnitStatus {
    pub name: String,
    pub description: String,
    pub load_state: String,
    pub active_state: String,
    pub sub_state: String,
    pub following: String,
    pub path: String,
    pub job_id: u32,
    pub job_type: String,
    pub job_path: String,
}

/// `a(sussussbto)` item of logind's `ListSessionsEx`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionEx {
    pub id: String,
    pub uid: u32,
    pub user: String,
    pub seat: String,
    pub leader: u32,
    pub class: String,
    pub tty: String,
    pub idle: bool,
    pub idle_since: u64,
    pub path: String,
}

#[derive(Debug, thiserror::Error)]
pub enum DbusError {
    #[error(transparent)]
    Zbus(#[from] zbus::Error),
    #[error(transparent)]
    Variant(#[from] zbus::zvariant::Error),
    #[error("Urgency range is 0-2, got {0}")]
    Urgency(u8),
}

/// systemd user/system manager calls used by the session logic.
pub trait SystemdManager {
    /// # Errors
    /// D-Bus failures.
    fn reload_systemd(&self) -> Result<(), DbusError>;
    /// # Errors
    /// D-Bus failures.
    fn list_systemd_jobs(&self) -> Result<Vec<Job>, DbusError>;
    /// # Errors
    /// D-Bus failures.
    fn list_units_by_patterns(
        &self,
        states: &[&str],
        patterns: &[&str],
    ) -> Result<Vec<UnitStatus>, DbusError>;
    /// Returns the job object path.
    ///
    /// # Errors
    /// D-Bus failures.
    fn stop_unit(&self, unit: &str, job_mode: &str) -> Result<String, DbusError>;
    /// # Errors
    /// D-Bus failures.
    fn get_systemd_vars(&self) -> Result<Env, DbusError>;
    /// # Errors
    /// D-Bus failures.
    fn set_systemd_vars(&self, vars: &Env) -> Result<(), DbusError>;
    /// # Errors
    /// D-Bus failures.
    fn unset_systemd_vars(&self, names: &[&str]) -> Result<(), DbusError>;
    /// # Errors
    /// D-Bus failures.
    fn set_dbus_vars(&self, vars: &Env) -> Result<(), DbusError>;
    /// # Errors
    /// D-Bus failures.
    fn get_unit_property(
        &self,
        unit_id: &str,
        property: &str,
        skip_generic: bool,
    ) -> Result<OwnedValue, DbusError>;
    /// Seam for tests; the real bus just sleeps.
    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

const SYSTEMD: (&str, &str) = ("org.freedesktop.systemd1", "/org/freedesktop/systemd1");
const MANAGER: &str = "org.freedesktop.systemd1.Manager";
const LOGIN: (&str, &str) = ("org.freedesktop.login1", "/org/freedesktop/login1");
const PROPS: &str = "org.freedesktop.DBus.Properties";

#[derive(Debug)]
pub struct DbusInteractions {
    level: Level,
    conn: OnceLock<Connection>,
}

fn parse_assignments(items: Vec<String>) -> Env {
    items
        .into_iter()
        .filter_map(|s| s.split_once('=').map(|(k, v)| (k.to_owned(), v.to_owned())))
        .collect()
}

/// Python `str.capitalize()`.
fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or_else(String::new, |f| {
        f.to_uppercase()
            .chain(c.flat_map(char::to_lowercase))
            .collect()
    })
}

impl DbusInteractions {
    /// No I/O; connects on the first call.
    #[must_use]
    pub fn new(level: Level) -> Self {
        Self {
            level,
            conn: OnceLock::new(),
        }
    }

    #[must_use]
    pub fn level(&self) -> Level {
        self.level
    }

    fn conn(&self) -> Result<&Connection, DbusError> {
        if let Some(c) = self.conn.get() {
            return Ok(c);
        }
        // libdbus' default reply timeout, as dbus-python uses
        let builder = match self.level {
            Level::System => zbus::blocking::connection::Builder::system()?,
            Level::Session => zbus::blocking::connection::Builder::session()?,
        };
        let c = builder.method_timeout(Duration::from_secs(25)).build()?;
        Ok(self.conn.get_or_init(|| c))
    }

    fn call<B, R>(
        &self,
        (dest, path): (&str, &str),
        iface: &str,
        method: &str,
        body: &B,
    ) -> Result<R, DbusError>
    where
        B: Serialize + DynamicType,
        R: DeserializeOwned + Type,
    {
        let proxy: Proxy<'_> = zbus::blocking::proxy::Builder::new(self.conn()?)
            .destination(dest.to_owned())?
            .path(path.to_owned())?
            .interface(iface.to_owned())?
            .cache_properties(CacheProperties::No)
            .build()?;
        Ok(proxy.call(method, body)?)
    }

    fn property(
        &self,
        target: (&str, &str),
        iface: &str,
        prop: &str,
    ) -> Result<OwnedValue, DbusError> {
        self.call(target, PROPS, "Get", &(iface, prop))
    }

    /// Manager properties by name.
    ///
    /// # Errors
    /// D-Bus failures.
    pub fn get_systemd_properties(
        &self,
        keys: &[&str],
    ) -> Result<BTreeMap<String, OwnedValue>, DbusError> {
        keys.iter()
            .map(|k| Ok(((*k).to_owned(), self.property(SYSTEMD, MANAGER, k)?)))
            .collect()
    }

    /// A logind session property.
    ///
    /// # Errors
    /// D-Bus failures.
    pub fn get_session_property(
        &self,
        session_id: &str,
        property: &str,
    ) -> Result<OwnedValue, DbusError> {
        let path: OwnedObjectPath = self.call(
            LOGIN,
            "org.freedesktop.login1.Manager",
            "GetSession",
            &(session_id,),
        )?;
        self.property(
            (LOGIN.0, path.as_str()),
            "org.freedesktop.login1.Session",
            property,
        )
    }

    /// logind `ListSessionsEx`.
    ///
    /// # Errors
    /// D-Bus failures.
    pub fn list_login_sessions_ex(&self) -> Result<Vec<SessionEx>, DbusError> {
        type Raw = (
            String,
            u32,
            String,
            String,
            u32,
            String,
            String,
            bool,
            u64,
            OwnedObjectPath,
        );
        let raw: Vec<Raw> = self.call(
            LOGIN,
            "org.freedesktop.login1.Manager",
            "ListSessionsEx",
            &(),
        )?;
        Ok(raw
            .into_iter()
            .map(
                |(id, uid, user, seat, leader, class, tty, idle, idle_since, path)| SessionEx {
                    id,
                    uid,
                    user,
                    seat,
                    leader,
                    class,
                    tty,
                    idle,
                    idle_since,
                    path: path.to_string(),
                },
            )
            .collect())
    }

    /// Desktop notification.
    ///
    /// # Errors
    /// Urgency above 2, D-Bus failures.
    pub fn notify(
        &self,
        summary: &str,
        body: &str,
        app_icon: &str,
        urgency: u8,
    ) -> Result<(), DbusError> {
        if urgency > 2 {
            return Err(DbusError::Urgency(urgency));
        }
        let hints: HashMap<&str, Value<'_>> = HashMap::from([("urgency", Value::U8(urgency))]);
        let _: u32 = self.call(
            (
                "org.freedesktop.Notifications",
                "/org/freedesktop/Notifications",
            ),
            "org.freedesktop.Notifications",
            "Notify",
            &(
                "UWSM",
                0u32,
                app_icon,
                summary,
                body,
                Vec::<&str>::new(),
                hints,
                -1i32,
            ),
        )?;
        Ok(())
    }
}

impl SystemdManager for DbusInteractions {
    fn reload_systemd(&self) -> Result<(), DbusError> {
        self.call(SYSTEMD, MANAGER, "Reload", &())
    }

    fn list_systemd_jobs(&self) -> Result<Vec<Job>, DbusError> {
        type Raw = (
            u32,
            String,
            String,
            String,
            OwnedObjectPath,
            OwnedObjectPath,
        );
        let raw: Vec<Raw> = self.call(SYSTEMD, MANAGER, "ListJobs", &())?;
        Ok(raw
            .into_iter()
            .map(|(id, unit, job_type, state, path, unit_path)| Job {
                id,
                unit,
                job_type,
                state,
                path: path.to_string(),
                unit_path: unit_path.to_string(),
            })
            .collect())
    }

    fn list_units_by_patterns(
        &self,
        states: &[&str],
        patterns: &[&str],
    ) -> Result<Vec<UnitStatus>, DbusError> {
        type Raw = (
            String,
            String,
            String,
            String,
            String,
            String,
            OwnedObjectPath,
            u32,
            String,
            OwnedObjectPath,
        );
        let raw: Vec<Raw> =
            self.call(SYSTEMD, MANAGER, "ListUnitsByPatterns", &(states, patterns))?;
        Ok(raw
            .into_iter()
            .map(
                |(
                    name,
                    description,
                    load_state,
                    active_state,
                    sub_state,
                    following,
                    path,
                    job_id,
                    job_type,
                    job_path,
                )| {
                    UnitStatus {
                        name,
                        description,
                        load_state,
                        active_state,
                        sub_state,
                        following,
                        path: path.to_string(),
                        job_id,
                        job_type,
                        job_path: job_path.to_string(),
                    }
                },
            )
            .collect())
    }

    fn stop_unit(&self, unit: &str, job_mode: &str) -> Result<String, DbusError> {
        let job: OwnedObjectPath = self.call(SYSTEMD, MANAGER, "StopUnit", &(unit, job_mode))?;
        Ok(job.to_string())
    }

    fn get_systemd_vars(&self) -> Result<Env, DbusError> {
        let v: Value<'_> = self.property(SYSTEMD, MANAGER, "Environment")?.into();
        Ok(parse_assignments(Vec::<String>::try_from(v)?))
    }

    fn set_systemd_vars(&self, vars: &Env) -> Result<(), DbusError> {
        let items: Vec<String> = vars.iter().map(|(k, v)| format!("{k}={v}")).collect();
        self.call(SYSTEMD, MANAGER, "SetEnvironment", &(items,))
    }

    fn unset_systemd_vars(&self, names: &[&str]) -> Result<(), DbusError> {
        self.call(SYSTEMD, MANAGER, "UnsetEnvironment", &(names,))
    }

    fn set_dbus_vars(&self, vars: &Env) -> Result<(), DbusError> {
        let map: HashMap<&str, &str> = vars.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        self.call(
            ("org.freedesktop.DBus", "/org/freedesktop/DBus"),
            "org.freedesktop.DBus",
            "UpdateActivationEnvironment",
            &(map,),
        )
    }

    fn get_unit_property(
        &self,
        unit_id: &str,
        property: &str,
        skip_generic: bool,
    ) -> Result<OwnedValue, DbusError> {
        let path: OwnedObjectPath = self.call(SYSTEMD, MANAGER, "GetUnit", &(unit_id,))?;
        let target = (SYSTEMD.0, path.as_str());
        if !skip_generic
            && let Ok(v) = self.property(target, "org.freedesktop.systemd1.Unit", property)
        {
            return Ok(v);
        }
        let suffix = unit_id.rsplit('.').next().unwrap_or_default();
        self.property(
            target,
            &format!("org.freedesktop.systemd1.{}", capitalize(suffix)),
            property,
        )
    }
}

/// Sends a notification over a new session bus connection.
///
/// # Errors
/// The D-Bus error text.
pub fn notify_via_dbus(n: &Notification) -> Result<(), String> {
    DbusInteractions::new(Level::Session)
        .notify(n.summary, &n.body, n.icon, n.urgency)
        .map_err(|e| e.to_string())
}

/// Routes `output` notifications to the desktop.
pub fn register_notifier() {
    set_notifier(notify_via_dbus);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urgency_above_two_is_rejected_with_python_text() {
        assert_eq!(
            DbusInteractions::new(Level::Session)
                .notify("s", "b", "i", 3)
                .unwrap_err()
                .to_string(),
            "Urgency range is 0-2, got 3"
        );
    }

    #[test]
    fn new_does_not_connect() {
        let d = DbusInteractions::new(Level::System);
        assert_eq!(d.level(), Level::System);
    }

    #[test]
    fn parse_assignments_splits_at_first_equals() {
        assert_eq!(
            parse_assignments(vec![
                "A=1".into(),
                "B=x=y".into(),
                "C=".into(),
                "junk".into()
            ]),
            Env::from([
                ("A".into(), "1".into()),
                ("B".into(), "x=y".into()),
                ("C".into(), String::new())
            ])
        );
    }

    #[test]
    fn capitalize_matches_python() {
        assert_eq!(capitalize("service"), "Service");
        assert_eq!(capitalize("sErViCe"), "Service");
        assert_eq!(capitalize(""), "");
    }

    #[test]
    fn method_error_text_matches_dbus_python_format() {
        let msg = zbus::Message::method_call("/", "x")
            .unwrap()
            .build(&())
            .unwrap();
        let e = zbus::Error::MethodError(
            zbus::names::OwnedErrorName::try_from("org.freedesktop.systemd1.NoSuchUnit").unwrap(),
            Some("Unit x.service not loaded.".into()),
            msg,
        );
        assert_eq!(
            DbusError::from(e).to_string(),
            "org.freedesktop.systemd1.NoSuchUnit: Unit x.service not loaded."
        );
    }

    #[test]
    #[ignore = "needs live session"]
    fn live_connection_has_dbus_python_reply_timeout() {
        let d = DbusInteractions::new(Level::Session);
        assert_eq!(
            d.conn().unwrap().method_timeout(),
            Some(Duration::from_secs(25))
        );
    }

    #[test]
    #[ignore = "needs live session"]
    fn live_list_units_finds_default_target() {
        let u = DbusInteractions::new(Level::Session)
            .list_units_by_patterns(&[], &["default.target"])
            .unwrap();
        assert_eq!(u.len(), 1);
        assert_eq!(u[0].name, "default.target");
    }

    #[test]
    #[ignore = "needs live session"]
    fn live_dbus_service_id_resolves() {
        let v = DbusInteractions::new(Level::Session)
            .get_unit_property("dbus.service", "Id", false)
            .unwrap();
        assert!(String::try_from(v).unwrap().ends_with(".service"));
    }

    #[test]
    #[ignore = "needs live session"]
    fn live_systemd_vars_round_trip() {
        let d = DbusInteractions::new(Level::Session);
        d.set_systemd_vars(&Env::from([("UWSM_RS_LIVE_TEST".into(), "1".into())]))
            .unwrap();
        assert_eq!(
            d.get_systemd_vars()
                .unwrap()
                .get("UWSM_RS_LIVE_TEST")
                .map(String::as_str),
            Some("1")
        );
        d.unset_systemd_vars(&["UWSM_RS_LIVE_TEST"]).unwrap();
        assert!(
            !d.get_systemd_vars()
                .unwrap()
                .contains_key("UWSM_RS_LIVE_TEST")
        );
    }

    #[test]
    #[ignore = "needs live session"]
    fn live_systemd_properties_default_standard_output() {
        let p = DbusInteractions::new(Level::Session)
            .get_systemd_properties(&["DefaultStandardOutput"])
            .unwrap();
        assert!(String::try_from(p["DefaultStandardOutput"].try_clone().unwrap()).is_ok());
    }

    #[test]
    #[ignore = "needs live session"]
    fn live_login_sessions_ex_lists_own_session() {
        let d = DbusInteractions::new(Level::System);
        let s = d.list_login_sessions_ex().unwrap();
        assert!(!s.is_empty());
        let _ = u32::try_from(d.get_session_property(&s[0].id, "VTNr").unwrap()).unwrap();
    }

    #[test]
    #[ignore = "needs live session"]
    fn live_notify_shows_notification() {
        DbusInteractions::new(Level::Session)
            .notify("uwsm test", "body", "applications-system", 0)
            .unwrap();
    }
}
