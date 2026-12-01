//! Basic entry checks: validation, `Hidden`, `TryExec`, actions, executable; `OnlyShowIn`/`NotShowIn`.

use std::collections::BTreeSet;
use std::ffi::OsStr;

use super::exec::{entry_action_keys, entry_expand_str, entry_tokenize_exec};
use super::{Context, DesktopEntry, EntryError};
use crate::misc::sane_split;
use crate::output;
use crate::validate::is_invalid_locale_key_error;
use crate::xdg::which_in;

/// Validator errors uwsm tolerates. `Implements` is D-017, `TerminalArg*` D-042.
const EXEMPT_ERRORS: &[&str] = &[
    "Invalid key: ExecArg",
    "Missing main category",
    "Invalid key: DesktopNames",
    "Invalid key: DBusActivatable",
    "Invalid key: SingleMainWindow",
    "Invalid key: PrefersNonDefaultGPU",
    "Invalid key: TargetEnvironment",
    "Invalid key: Implements",
    // xdg-terminal-exec keys app reads (D-042)
    "Invalid key: TerminalArgExec",
    "Invalid key: TerminalArgAppId",
    "Invalid key: TerminalArgTitle",
    "Invalid key: TerminalArgDir",
    "Invalid key: TerminalArgHold",
];

/// Debug text of the validator result; lists errors only (D-018).
fn basic_debug_text(file: &str, errors: &[String]) -> String {
    let mut out = format!("entry \"{file}\"");
    if errors.is_empty() {
        out.push_str("\n  all clear");
    }
    for e in errors {
        out.push_str("\n  err: ");
        out.push_str(e);
    }
    out
}

/// Validation, `Hidden`, `TryExec`, action and executable checks.
///
/// # Errors
/// `Check` with python's `RuntimeError` text, or tokenizer errors.
pub fn check_entry_basic(
    ctx: &Context,
    entry: &DesktopEntry,
    action: Option<&str>,
) -> Result<(), EntryError> {
    let f = entry.filename().display().to_string();
    let fail = |msg: String| Err(EntryError::Check(msg));
    let all = entry.validate();
    output::debug(basic_debug_text(&f, &all));
    let mut kept: Vec<&String> = Vec::new();
    for e in &all {
        if e.contains(" is not a registered ")
            || EXEMPT_ERRORS.contains(&e.as_str())
            || is_invalid_locale_key_error(e)
            || kept.contains(&e)
        {
            continue;
        }
        kept.push(e);
    }
    if !kept.is_empty() {
        let lines: Vec<String> = kept.iter().map(|e| format!("  err: {e}")).collect();
        return fail(format!(
            "Entry {f} failed validation:\n{}",
            lines.join("\n")
        ));
    }
    if entry.hidden() {
        return fail(format!("Entry {f} is hidden"));
    }
    if entry.has_key("TryExec")
        && which_in(OsStr::new(entry.get("TryExec")), ctx.path.as_deref()).is_none()
    {
        return fail(format!("Entry {f} is discarded by TryExec"));
    }
    let exec = if let Some(a) = action.filter(|a| !a.is_empty()) {
        if !entry.actions().contains(&a) {
            return fail(format!("Entry {f} has no action {a}"));
        }
        let group = format!("Desktop Action {a}");
        if !entry.has_group(&group) {
            return fail(format!("Entry {f} has no action group {group}"));
        }
        let keys = entry_action_keys(entry, Some(a))?;
        if keys.name.is_empty() {
            return fail(format!("Entry {f} action {a} does not have Name"));
        }
        if keys.exec.is_empty() {
            return fail(format!("Entry {f} action {a} does not have Exec"));
        }
        keys.exec
    } else {
        if !entry.has_key("Exec") || entry.exec().is_empty() {
            return fail(format!("Entry {f} does not have Exec"));
        }
        entry_tokenize_exec(&entry_expand_str(entry.exec()))?
    };
    let exe = exec.first().map_or("", String::as_str);
    if which_in(OsStr::new(exe), ctx.path.as_deref()).is_none() {
        return fail(format!("Entry {f} points to missing executable {exe}"));
    }
    Ok(())
}

/// `OnlyShowIn`/`NotShowIn` against `XDG_CURRENT_DESKTOP`.
///
/// # Errors
/// `Check` when the entry is discarded.
pub fn check_entry_showin(ctx: &Context, entry: &DesktopEntry) -> Result<(), EntryError> {
    let xcd: BTreeSet<&str> = sane_split(&ctx.current_desktop, ':').into_iter().collect();
    let f = entry.filename().display();
    let only = entry.only_show_in();
    if !only.is_empty() && only.iter().all(|d| !xcd.contains(d)) {
        return Err(EntryError::Check(format!(
            "Entry {f} discarded by OnlyShowIn"
        )));
    }
    if entry.not_show_in().iter().any(|d| xcd.contains(d)) {
        return Err(EntryError::Check(format!(
            "Entry {f} discarded by NotShowIn"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::main_arg::tests::ctx_for;
    use crate::entry::testutil::{build_tree, fixture};

    fn sort_err_lines(msg: &str) -> String {
        let (mut errs, head): (Vec<&str>, Vec<&str>) =
            msg.split('\n').partition(|l| l.starts_with("  err: "));
        errs.sort_unstable();
        head.into_iter().chain(errs).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn check_basic_fixtures_match() {
        let f = fixture();
        let dir = tempfile::tempdir().unwrap();
        build_tree(dir.path(), &f["corpus"]);
        let ctx = ctx_for(dir.path(), &[]);
        let rs = dir.path().to_str().unwrap();
        for case in f["check_basic"].as_array().unwrap() {
            let e =
                DesktopEntry::load(&dir.path().join(case["file"].as_str().unwrap()), &[]).unwrap();
            let got = match check_entry_basic(&ctx, &e, case["action"].as_str()) {
                Ok(()) => serde_json::json!("ok"),
                Err(err) => {
                    serde_json::json!({"error": sort_err_lines(&err.to_string().replace(rs, "$ROOT"))})
                }
            };
            assert_eq!(got, case["result"], "{case}");
        }
    }

    #[test]
    fn showin_fixtures_match() {
        let f = fixture();
        let dir = tempfile::tempdir().unwrap();
        build_tree(dir.path(), &f["corpus"]);
        let rs = dir.path().to_str().unwrap();
        for case in f["showin"].as_array().unwrap() {
            let ctx = ctx_for(
                dir.path(),
                &[("XDG_CURRENT_DESKTOP", case["xcd"].as_str().unwrap())],
            );
            let e =
                DesktopEntry::load(&dir.path().join(case["file"].as_str().unwrap()), &[]).unwrap();
            let got = match check_entry_showin(&ctx, &e) {
                Ok(()) => serde_json::json!("ok"),
                Err(err) => serde_json::json!({"error": err.to_string().replace(rs, "$ROOT")}),
            };
            assert_eq!(got, case["result"], "{case}");
        }
    }

    #[test]
    fn basic_debug_text_lists_errors_only_d018() {
        assert_eq!(basic_debug_text("f", &[]), "entry \"f\"\n  all clear");
        assert_eq!(
            basic_debug_text("f", &["E".into()]),
            "entry \"f\"\n  err: E"
        );
    }

    #[test]
    fn context_from_env_reads_inputs() {
        let env = [
            ("PATH", "/p"),
            ("XDG_CURRENT_DESKTOP", "sway"),
            ("HOME", ""),
            ("LANG", "de"),
        ];
        let ctx = Context::from_env(
            |k| {
                env.iter()
                    .find(|(ek, _)| *ek == k)
                    .map(|(_, v)| (*v).into())
            },
            "/c".into(),
        );
        assert_eq!(ctx.path.as_deref(), Some(std::ffi::OsStr::new("/p")));
        assert_eq!(ctx.current_desktop, "sway");
        assert_eq!(ctx.home, "");
        assert_eq!(ctx.langs, ["de_DE", "de"]);
    }
}
