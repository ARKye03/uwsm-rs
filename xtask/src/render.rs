//! `@VAR@` substitution for unit and preset templates, same names as meson's `conf`.

use std::collections::BTreeMap;

use anyhow::{Result, anyhow};

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "used by install, added in the next task")
)]
/// Replaces each `@NAME@` (`NAME` = `[A-Z_]+`) with `vars[NAME]`; any other `@` passes through.
pub fn render(template: &str, vars: &BTreeMap<&str, String>) -> Result<String> {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(at) = rest.find('@') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let name_len = after
            .find(|c: char| !(c.is_ascii_uppercase() || c == '_'))
            .unwrap_or(after.len());
        if name_len > 0 && after[name_len..].starts_with('@') {
            let name = &after[..name_len];
            let value = vars
                .get(name)
                .ok_or_else(|| anyhow!("template variable @{name}@ has no value"))?;
            out.push_str(value);
            rest = &after[name_len + 1..];
        } else {
            out.push('@');
            rest = after;
        }
    }
    out.push_str(rest);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn vars(pairs: &[(&'static str, &str)]) -> BTreeMap<&'static str, String> {
        pairs.iter().map(|(k, v)| (*k, (*v).to_string())).collect()
    }

    #[test]
    fn render_substitutes_known_var() {
        assert_eq!(
            render("x=@BIN_PATH@ y", &vars(&[("BIN_PATH", "/usr/bin/uwsm")])).unwrap(),
            "x=/usr/bin/uwsm y"
        );
    }

    #[test]
    fn render_errors_on_unknown_var() {
        assert!(
            render("@NOPE@", &vars(&[]))
                .unwrap_err()
                .to_string()
                .contains("NOPE")
        );
    }

    #[test]
    fn render_keeps_lone_at_signs() {
        assert_eq!(
            render("user@host %i@", &vars(&[])).unwrap(),
            "user@host %i@"
        );
    }

    #[test]
    fn render_handles_all_repo_templates() {
        let all = vars(&[
            ("PROJECT_NAME", "uwsm"),
            ("PROJECT_VERSION", "0.28.0"),
            ("BIN_NAME", "uwsm"),
            ("BIN_PATH", "/usr/bin/uwsm"),
            ("SH_BIN", "sh"),
            ("WAITPID_BIN", "waitpid"),
            ("WHIPTAIL_BIN", "whiptail"),
            ("PKG_DATA_DIR", "/usr/share/uwsm"),
            ("PKG_LIBEXEC_DIR", "/usr/libexec/uwsm"),
            ("FUMON_PRESET", "enable"),
            ("TTYAUTOLOCK_PRESET", "disable"),
        ]);
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../systemd");
        let mut count = 0;
        for dir in ["user", "user-preset"] {
            for entry in std::fs::read_dir(root.join(dir)).unwrap() {
                let path = entry.unwrap().path();
                if path.extension().is_some_and(|e| e == "in") {
                    let out = render(&std::fs::read_to_string(&path).unwrap(), &all).unwrap();
                    assert!(!out.contains("@BIN_"), "{} left a token", path.display());
                    count += 1;
                }
            }
        }
        assert_eq!(count, 7);
    }
}
