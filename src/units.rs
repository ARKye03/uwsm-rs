//! systemd unit drop-ins: generation, writing, removal; activation environment and unit state.

use std::fmt::Write as _;

use crate::comp::Compositor;
use crate::config::{BIN_NAME, BIN_PATH};
use crate::misc::shlex_join;
use crate::output;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UnitOp {
    Update { unit: String, data: String },
    Remove { unit: String },
}

/// `UWSM_WAIT_VARNAMES_TIMEOUT` or 30.
pub fn get_waitenv_timeout(env: impl Fn(&str) -> Option<String>) -> u64 {
    const DEFAULT: u64 = 30;
    let Some(raw) = env("UWSM_WAIT_VARNAMES_TIMEOUT") else {
        return DEFAULT;
    };
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        output::warning(format_args!(
            "Expected integer value from UWSM_WAIT_VARNAMES_TIMEOUT var, got: {raw}"
        ));
        return DEFAULT;
    }
    let n = raw.bytes().fold(0u64, |n, b| {
        n.saturating_mul(10).saturating_add(u64::from(b - b'0'))
    });
    if n < 1 {
        output::warning(format_args!(
            "Expected positive value from UWSM_WAIT_VARNAMES_TIMEOUT var, got: {n}"
        ));
        return DEFAULT;
    }
    n
}

fn header(mark: &str) -> String {
    format!("# injected by {BIN_NAME}, do not edit\n[Unit]\nX-UWSMMark={mark}\n")
}

fn exec_block<S: AsRef<str>>(args: &[S]) -> String {
    // written unindented, also for multi-line args (D-022)
    format!("[Service]\nExecStart=\nExecStart={}\n", shlex_join(args))
}

/// Drop-in ops for the compositor units, in python's order.
#[must_use]
pub fn dropin_ops(comp: &Compositor, waitenv_timeout: u64) -> Vec<UnitOp> {
    let mut ops = Vec::with_capacity(4);
    for unit in [
        "wayland-wm@.service.d/50_timeout.conf",
        "wayland-session-waitenv.service.d/50_timeout.conf",
    ] {
        ops.push(if waitenv_timeout == 30 {
            UnitOp::Remove {
                unit: unit.to_owned(),
            }
        } else {
            UnitOp::Update {
                unit: unit.to_owned(),
                data: format!(
                    "{}[Service]\nTimeoutStartSec={waitenv_timeout}\n",
                    header("generic")
                ),
            }
        });
    }
    let abs = comp.cmdline.first().is_some_and(|a| a.starts_with('/'));
    let head = header(&comp.id);
    let (mut preloader, mut service) = (head.clone(), head.clone());
    let name = comp.name.as_deref().unwrap_or_default();
    let description = comp.description.as_deref().unwrap_or_default();
    if !name.is_empty() || !description.is_empty() {
        let first = if name.is_empty() {
            comp.bin_name.as_str()
        } else {
            name
        };
        let sub = [first, description]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(preloader, "Description=Environment preloader for {sub}");
        let _ = writeln!(service, "Description=Main service for {sub}");
    }
    let mut pre_args: Vec<String> = Vec::new();
    if comp.cli_desktop_names_exclusive {
        pre_args.extend(["-eD".to_owned(), comp.cli_desktop_names.join(":")]);
    } else if comp.desktop_names != [comp.bin_name.clone()] {
        pre_args.extend(["-D".to_owned(), comp.desktop_names.join(":")]);
    }
    if !pre_args.is_empty() || abs {
        pre_args.extend(["--".to_owned(), "%I".to_owned()]);
        if abs {
            pre_args.push(comp.cmdline[0].clone());
        }
        let mut full = vec![
            BIN_PATH.to_owned(),
            "aux".to_owned(),
            "prepare-env".to_owned(),
        ];
        full.extend(pre_args);
        preloader.push_str(&exec_block(&full));
    }
    let svc_args: Vec<String> = if abs {
        comp.cmdline.clone()
    } else if comp.cli_args.is_empty() {
        Vec::new()
    } else {
        std::iter::once(String::new())
            .chain(comp.cli_args.iter().cloned())
            .collect()
    };
    if !svc_args.is_empty() {
        let mut full: Vec<String> = [BIN_PATH, "aux", "exec", "--", "%I"]
            .map(str::to_owned)
            .to_vec();
        full.extend(svc_args);
        service.push_str(&exec_block(&full));
    }
    for (kind, data) in [("wayland-wm-env", preloader), ("wayland-wm", service)] {
        let unit = format!("{kind}@{}.service.d/50_custom.conf", comp.id_unit_string);
        ops.push(if data.len() > head.len() {
            UnitOp::Update { unit, data }
        } else {
            UnitOp::Remove { unit }
        });
    }
    ops
}

/// The three tweak drop-ins.
#[must_use]
pub fn tweak_ops() -> Vec<UnitOp> {
    let h = header("tweaks");
    [
        (
            "app-@autostart.service.d/slice-tweak.conf",
            format!("{h}# make autostart apps stoppable/restartable by target\nPartOf=xdg-desktop-autostart.target\nAfter=xdg-desktop-autostart.target\n[Service]\n# also put them in special graphical app slice\nSlice=app-graphical.slice\nEnvironmentFile=-%t/{BIN_NAME}/env_session.conf\n"),
        ),
        (
            "app-flatpak-.scope.d/order-tweak.conf",
            format!("{h}# terminate with session properly\nPartOf=graphical-session.target\nAfter=graphical-session.target\n[Scope]\n# also put them in special graphical app slice\nSlice=app-graphical.slice\n"),
        ),
        (
            "plasma-xdg-desktop-portal-kde.service.d/order-tweak.conf",
            format!("{h}After=graphical-session.target\n"),
        ),
    ]
    .into_iter()
    .map(|(unit, data)| UnitOp::Update { unit: unit.to_owned(), data })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::capture;
    use serde_json::{Value, json};

    fn fixture() -> Value {
        serde_json::from_str(include_str!("../tests/parity/fixtures/units.json")).unwrap()
    }

    pub(crate) fn comp_from(v: &Value) -> Compositor {
        let s = |k: &str| v[k].as_str().unwrap().to_owned();
        let o = |k: &str| v[k].as_str().map(str::to_owned);
        let l = |k: &str| {
            v[k].as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_str().unwrap().to_owned())
                .collect()
        };
        Compositor {
            cmdline: l("cmdline"),
            cli_args: l("cli_args"),
            id: s("id"),
            id_unit_string: s("id_unit_string"),
            bin_name: s("bin_name"),
            bin_id: s("bin_id"),
            desktop_names: l("desktop_names"),
            cli_desktop_names: l("cli_desktop_names"),
            cli_desktop_names_exclusive: v["cli_desktop_names_exclusive"].as_bool().unwrap(),
            name: o("name"),
            cli_name: o("cli_name"),
            description: o("description"),
            cli_description: o("cli_description"),
        }
    }

    fn ops_json(ops: &[UnitOp]) -> Value {
        ops.iter()
            .map(|op| match op {
                UnitOp::Update { unit, data } => json!(["update", unit, data]),
                UnitOp::Remove { unit } => json!(["remove", unit]),
            })
            .collect()
    }

    #[test]
    fn ops_fixtures_match() {
        let f = fixture();
        let mut bad = Vec::new();
        for case in f["ops"].as_array().unwrap() {
            let t = case["timeout_env"].as_str().map(str::to_owned);
            let (ops, c) = capture(|| {
                if case.get("tweaks").is_some() {
                    return tweak_ops();
                }
                let comp = comp_from(&f["comps"][case["comp"].as_str().unwrap()]);
                let timeout = get_waitenv_timeout(|k| {
                    (k == "UWSM_WAIT_VARNAMES_TIMEOUT")
                        .then(|| t.clone())
                        .flatten()
                });
                dropin_ops(&comp, timeout)
            });
            if ops_json(&ops) != case["ops"] || c.stdout != case["stdout"].as_str().unwrap() {
                bad.push(format!("{} {:?}: got {}", case["comp"], t, ops_json(&ops)));
            }
        }
        assert!(bad.is_empty(), "mismatches:\n{}", bad.join("\n"));
    }

    #[test]
    fn waitenv_timeout_fixtures_match() {
        for row in fixture()["waitenv_timeout"].as_array().unwrap() {
            let v = row["value"].as_str().map(str::to_owned);
            let (r, c) = capture(|| get_waitenv_timeout(|_| v.clone()));
            assert_eq!(r, row["result"].as_u64().unwrap(), "{row}");
            assert_eq!(c.stdout, row["stdout"].as_str().unwrap(), "{row}");
        }
    }

    #[test]
    fn non_ascii_digit_timeout_warns_and_defaults() {
        let (r, c) = capture(|| get_waitenv_timeout(|_| Some("²".into())));
        assert_eq!(r, 30);
        assert_eq!(
            c.stdout,
            "Expected integer value from UWSM_WAIT_VARNAMES_TIMEOUT var, got: ²\n"
        );
    }

    #[test]
    fn empty_cmdline_does_not_panic() {
        let ops = dropin_ops(
            &Compositor {
                id: "x".into(),
                ..Default::default()
            },
            30,
        );
        assert_eq!(ops.len(), 4);
        // desktop_names [] differ from [bin_name ""], so the preloader gets "-D ''" as in python's logic
        assert!(matches!(&ops[3], UnitOp::Remove { .. }));
    }
}
