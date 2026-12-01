//! Foreground VT and logind session lookup.

use zbus::zvariant::OwnedValue;

use crate::dbus::{DbusError, DbusInteractions, SessionEx};
use crate::misc::py_strip;
use crate::output;

/// logind calls on the system bus.
pub trait Logind {
    /// # Errors
    /// D-Bus failures.
    fn list_login_sessions_ex(&self) -> Result<Vec<SessionEx>, DbusError>;
    /// # Errors
    /// D-Bus failures.
    fn get_session_property(
        &self,
        session_id: &str,
        property: &str,
    ) -> Result<OwnedValue, DbusError>;
}

impl Logind for DbusInteractions {
    fn list_login_sessions_ex(&self) -> Result<Vec<SessionEx>, DbusError> {
        DbusInteractions::list_login_sessions_ex(self)
    }
    fn get_session_property(
        &self,
        session_id: &str,
        property: &str,
    ) -> Result<OwnedValue, DbusError> {
        DbusInteractions::get_session_property(self, session_id, property)
    }
}

const TTY0: &str = "/sys/class/tty/tty0/active";

/// Foreground VT number from the content of `/sys/class/tty/tty0/active`; errors are printed.
#[must_use]
pub fn parse_fg_vt(content: std::io::Result<String>) -> Option<u32> {
    let content = match content {
        Ok(c) => c,
        Err(e) => {
            output::error(e);
            return None;
        }
    };
    let v = py_strip(&content);
    let Some(num) = v.strip_prefix("tty") else {
        output::error(format_args!(
            "Reading \"{TTY0}\" returned \"{v}\", expected \"tty[0-9]\"!"
        ));
        return None;
    };
    let n = (!num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()))
        .then(|| num.parse().ok())
        .flatten();
    if n.is_none() {
        output::error(format_args!(
            "Reading \"{TTY0}\" returned \"{v}\", could not extract number!"
        ));
    }
    n
}

#[must_use]
pub fn get_fg_vt() -> Option<u32> {
    parse_fg_vt(std::fs::read_to_string(TTY0))
}

/// The login UID of this process (D-026).
///
/// # Errors
/// Unreadable or unset login UID.
pub fn login_uid() -> Result<u32, String> {
    let raw = std::fs::read_to_string("/proc/self/loginuid").map_err(|e| e.to_string())?;
    match py_strip(&raw).parse::<u32>() {
        Ok(u32::MAX) => Err("login UID is not set".to_owned()),
        Ok(uid) => Ok(uid),
        Err(e) => Err(e.to_string()),
    }
}

/// (session id, seat) of this user's logind session on VT `vtnr`, matched by login UID (D-026).
///
/// # Errors
/// D-Bus failures.
pub fn get_session_by_vt(
    bus: &impl Logind,
    login_uid: Result<u32, String>,
    vtnr: u32,
) -> Result<Option<(String, String)>, DbusError> {
    let uid = match login_uid {
        Ok(u) => u,
        Err(e) => {
            output::error(e);
            output::error("Could not determine login name");
            return Ok(None);
        }
    };
    for s in bus.list_login_sessions_ex()? {
        output::debug(format_args!(
            "iterating over session ({}, {}, {}, {}, {})",
            s.id, s.user, s.seat, s.class, s.tty
        ));
        if s.class == "user"
            && s.uid == uid
            && u32::try_from(bus.get_session_property(&s.id, "VTNr")?).ok() == Some(vtnr)
        {
            output::debug("found session");
            return Ok(Some((s.id, s.seat)));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::testutil::{bus_from, session_fixture};
    use crate::output::capture;
    use serde_json::{Value, json};

    #[test]
    fn fg_vt_fixtures_match() {
        for row in session_fixture()["fg_vt"].as_array().unwrap() {
            let content = match row[0].as_str() {
                Some(s) => Ok(s.to_owned()),
                None => Err(std::io::Error::from(std::io::ErrorKind::NotFound)),
            };
            let (r, c) = capture(|| parse_fg_vt(content));
            assert_eq!(r.map(u64::from), row[1].as_u64(), "{row}");
            if row[0].is_string() {
                assert_eq!(c.stderr, row[2].as_str().unwrap(), "{row}");
            } else {
                assert!(!c.stderr.is_empty());
            }
        }
    }

    #[test]
    fn session_by_vt_fixtures_match_d026() {
        for case in session_fixture()["session_by_vt"].as_array().unwrap() {
            let bus =
                bus_from(&json!({"sessions": case["sessions"], "session_props": case["props"]}));
            let uid = if case["login"].is_null() {
                Err("no login uid".to_owned())
            } else {
                Ok(1000)
            };
            let vtnr = u32::try_from(case["vtnr"].as_u64().unwrap()).unwrap();
            let (r, c) = capture(|| get_session_by_vt(&bus, uid, vtnr).unwrap());
            let got = r.map_or(Value::Null, |(a, b)| json!([a, b]));
            assert_eq!(got, case["result"], "{case}");
            let want_last = case["stderr"]
                .as_str()
                .unwrap()
                .lines()
                .last()
                .map(str::to_owned);
            assert_eq!(
                c.stderr.lines().last().map(str::to_owned),
                want_last,
                "{case}"
            );
        }
    }
}
