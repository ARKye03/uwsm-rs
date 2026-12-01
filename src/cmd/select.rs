//! `select`: whiptail menu of wayland-sessions entries and the saved default compositor ID.

use std::ffi::OsStr;
use std::io::IsTerminal;
use std::os::fd::AsFd;
use std::path::Path;

use anyhow::{anyhow, bail};

use super::Outcome;
use crate::config::{BIN_NAME, WHIPTAIL_BIN};
use crate::entry::{
    Context, entry_expand_str, entry_parser_session, entry_tokenize_exec, find_entries,
};
use crate::misc::{py_split, py_strip};
use crate::output;
use crate::xdg::{BaseDirs, which_in};

/// Terminal and whiptail access of `select`.
pub trait MenuHost {
    /// # Errors
    /// Not a terminal.
    fn columns(&self) -> std::io::Result<u16>;
    fn stdin_is_tty(&self) -> bool;
    fn stdout_is_tty(&self) -> bool;
    /// # Errors
    /// Spawn failure.
    fn run_whiptail(&self, argv: &[String]) -> std::io::Result<(i32, String)>;
}

pub struct RealMenu;

impl MenuHost for RealMenu {
    fn columns(&self) -> std::io::Result<u16> {
        Ok(rustix::termios::tcgetwinsize(std::io::stdout().as_fd())?.ws_col)
    }
    fn stdin_is_tty(&self) -> bool {
        std::io::stdin().is_terminal()
    }
    fn stdout_is_tty(&self) -> bool {
        std::io::stdout().is_terminal()
    }
    fn run_whiptail(&self, argv: &[String]) -> std::io::Result<(i32, String)> {
        use std::os::unix::process::ExitStatusExt;
        let Some((prog, rest)) = argv.split_first() else {
            return Err(std::io::Error::other("empty command line"));
        };
        let out = std::process::Command::new(prog)
            .args(rest)
            .env("NEWT_MONO", "true")
            .stdin(std::process::Stdio::inherit())
            .stdout(std::process::Stdio::inherit())
            .stderr(std::process::Stdio::piped())
            .output()?;
        let rc = out
            .status
            .code()
            .or_else(|| out.status.signal().map(|s| -s))
            .unwrap_or_default();
        Ok((rc, String::from_utf8_lossy(&out.stderr).into_owned()))
    }
}

/// The saved default compositor ID (config dirs first, then data dirs), or `""`.
#[must_use]
pub fn get_default_comp_entry(dirs: &BaseDirs) -> String {
    let resource = format!("{BIN_NAME}/default-id");
    let found = dirs
        .load_config_paths(&resource)
        .into_iter()
        .find(|p| p.is_file())
        .or_else(|| {
            dirs.load_data_paths(&resource)
                .into_iter()
                .find(|p| p.is_file())
        });
    let Some(path) = found else {
        return String::new();
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => text
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .split('\n')
            .map(py_strip)
            .find(|l| !l.is_empty())
            .unwrap_or_default()
            .to_owned(),
        Err(e) => {
            output::error(e);
            String::new()
        }
    }
}

/// Saves the default compositor ID to the config home.
///
/// # Errors
/// I/O failures.
pub fn save_default_comp_entry(
    config_home: &Path,
    default: &str,
    dry_run: bool,
) -> std::io::Result<()> {
    if dry_run {
        output::ok(format_args!("Would save default compositor ID: {default}."));
        return Ok(());
    }
    let dir = config_home.join(BIN_NAME);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("default-id"), format!("{default}\n"))?;
    output::ok(format_args!("Saved default compositor ID: {default}."));
    Ok(())
}

fn letter(c: char) -> bool {
    (c.is_alphanumeric() && !c.is_numeric()) || c == '_'
}

/// Pieces of a word, split after hyphens the way `TextWrapper.wordsep_re` does
/// (em-dash breaks not ported, D-032).
fn word_pieces(word: &str) -> Vec<String> {
    let w: Vec<char> = word.chars().collect();
    let l = |i: usize| w.get(i).copied().is_some_and(letter);
    let mut pieces = Vec::new();
    let mut start = 0;
    for j in 0..w.len() {
        if w[j] != '-' {
            continue;
        }
        let before =
            (j >= 2 && l(j - 2) && l(j - 1)) || (j >= 3 && l(j - 3) && w[j - 2] == '-' && l(j - 1));
        let after = (l(j + 1) && l(j + 2)) || (l(j + 1) && w.get(j + 2) == Some(&'-') && l(j + 3));
        if before && after {
            pieces.push(w[start..=j].iter().collect());
            start = j + 1;
        }
    }
    pieces.push(w[start..].iter().collect());
    pieces
}

/// Python `textwrap.shorten(text, width)`.
///
/// # Errors
/// Python's `ValueError` texts for widths below 5.
pub fn shorten(text: &str, width: i64) -> Result<String, String> {
    if width <= 0 {
        return Err(format!("invalid width {width} (must be > 0)"));
    }
    if width < 5 {
        return Err("placeholder too large for max width".to_owned());
    }
    let words = py_split(text);
    let joined = words.join(" ");
    let fits = |s: &str| i64::try_from(s.chars().count()).unwrap_or(i64::MAX) <= width;
    if fits(&joined) {
        return Ok(joined);
    }
    let mut best = String::new();
    let mut cur = String::new();
    for (i, word) in words.iter().enumerate() {
        if i > 0 {
            cur.push(' ');
        }
        for piece in word_pieces(word) {
            cur.push_str(&piece);
            if i64::try_from(cur.chars().count()).unwrap_or(i64::MAX) + 6 <= width {
                best.clone_from(&cur);
            }
        }
    }
    Ok(if best.is_empty() {
        "[...]".to_owned()
    } else {
        format!("{best} [...]")
    })
}

/// Shows the whiptail menu; returns the chosen ID or `""`.
///
/// # Errors
/// No entries, no whiptail, no terminal, search failures.
#[expect(
    clippy::too_many_lines,
    reason = "one block per python select_comp_entry step"
)]
pub fn select_comp_entry(
    ctx: &Context,
    menu: &impl MenuHost,
    default: &str,
    just_confirm: bool,
) -> anyhow::Result<String> {
    let mut entries = find_entries(ctx, "wayland-sessions", None, &[], |id, p| {
        entry_parser_session(ctx, id, p)
    })?;
    entries.sort_by(|a, b| {
        (a.0.trim_end_matches(".desktop"), &a.0).cmp(&(b.0.trim_end_matches(".desktop"), &b.0))
    });
    let mut raw: Vec<(String, String, String)> = Vec::new();
    for (id, entry) in &entries {
        let name = entry_expand_str(entry.name());
        let generic = entry_expand_str(entry.generic_name());
        let description = [name, generic]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        raw.push((id.clone(), description, entry_expand_str(entry.comment())));
        for action in entry.actions() {
            output::debug(format_args!("parsing action {action}"));
            let group = format!("Desktop Action {action}");
            if !entry.has_group(&group) {
                continue;
            }
            let exec = entry.value(&group, "Exec", false);
            let name = entry.value(&group, "Name", true);
            if exec.is_empty() || name.is_empty() {
                continue;
            }
            // bad Exec quoting skips the action (D-031)
            let Some(first) = entry_tokenize_exec(&entry_expand_str(exec))
                .ok()
                .and_then(|t| t.into_iter().next())
            else {
                continue;
            };
            if which_in(OsStr::new(&first), ctx.path.as_deref()).is_none() {
                continue;
            }
            raw.push((
                format!("{id}:{action}"),
                format!(" └▶ {}", entry_expand_str(name)),
                String::new(),
            ));
        }
    }
    let len = raw
        .iter()
        .map(|c| c.1.chars().count())
        .max()
        .unwrap_or_default();
    let col = menu.columns().map_or_else(
        |_| {
            output::warning("Could not get terminal width, assuming 128");
            128
        },
        i64::from,
    );
    let mut items: Vec<String> = Vec::with_capacity(raw.len() * 2);
    for (tag, description, comment) in &raw {
        items.push(tag.clone());
        // too narrow for a comment: show the description alone (D-030)
        let short = (!comment.is_empty())
            .then(|| shorten(comment, col - i64::try_from(len).unwrap_or_default() - 10).ok())
            .flatten();
        items.push(match short {
            Some(s) => format!("{description:<len$}  {s}"),
            None => description.clone(),
        });
    }
    if items.is_empty() {
        bail!("No choices found");
    }
    let mut default = default.to_owned();
    if !default.is_empty() && !raw.iter().any(|c| c.0 == default) {
        output::warning(format_args!(
            "Default \"{default}\" was not found in wayland-sessions."
        ));
        default.clear();
    }
    if !default.is_empty() && just_confirm {
        return Ok(default);
    }
    let whiptail = which_in(OsStr::new(WHIPTAIL_BIN), ctx.path.as_deref()).ok_or_else(|| {
        anyhow!(
            "\"{WHIPTAIL_BIN}\" is not {}, \"select\" feature is not supported!",
            if WHIPTAIL_BIN.contains('/') {
                "found"
            } else {
                "in PATH"
            }
        )
    })?;
    let mut io = Vec::new();
    if !menu.stdin_is_tty() {
        io.push("stdin");
    }
    if !menu.stdout_is_tty() {
        io.push("stdout");
    }
    if !io.is_empty() {
        bail!(
            "{} {} not attached to interactive terminal! Cannot launch menu!",
            io.join(", "),
            if io.len() == 1 { "is" } else { "are" }
        );
    }
    let mut argv: Vec<String> = vec![
        whiptail.to_string_lossy().into_owned(),
        "--clear".into(),
        "--backtitle".into(),
        "Universal Wayland Session Manager".into(),
        "--title".into(),
        "Choose compositor".into(),
    ];
    if !default.is_empty() {
        argv.extend(["--default-item".into(), default]);
    }
    argv.extend(["--menu", "", "0", "0", "0", "--notags"].map(str::to_owned));
    argv.extend(items);
    let (rc, stderr) = menu.run_whiptail(&argv)?;
    Ok(if rc == 0 && !stderr.is_empty() {
        py_strip(&stderr).to_owned()
    } else {
        String::new()
    })
}

/// Menu plus saving the default; shared with `start select`.
///
/// # Errors
/// See `select_comp_entry`, and saving failures.
pub fn pick(
    ctx: &Context,
    menu: &impl MenuHost,
    dirs: &BaseDirs,
    dry_run: bool,
    just_confirm: bool,
) -> anyhow::Result<Option<String>> {
    let default = get_default_comp_entry(dirs);
    let id = select_comp_entry(ctx, menu, &default, just_confirm)?;
    if id.is_empty() {
        return Ok(None);
    }
    if id == default {
        output::normal(format_args!("Default compositor ID unchanged: {id}."));
    } else {
        save_default_comp_entry(&dirs.config_home, &id, dry_run)?;
    }
    Ok(Some(id))
}

/// `select` core.
///
/// # Errors
/// Never.
pub fn run_with(ctx: &Context, menu: &impl MenuHost, dirs: &BaseDirs) -> anyhow::Result<Outcome> {
    Ok(match pick(ctx, menu, dirs, false, false) {
        Ok(Some(_)) => Outcome::Exit(0),
        Ok(None) => {
            output::warning("No compositor was selected.");
            Outcome::Exit(1)
        }
        Err(e) => {
            output::error(e);
            Outcome::Exit(1)
        }
    })
}

/// Real `select`.
///
/// # Errors
/// Never.
pub fn run() -> anyhow::Result<u8> {
    match run_with(&Context::current(), &RealMenu, crate::xdg::base_dirs())? {
        Outcome::Exit(n) => Ok(n),
        Outcome::Exec(_) => Ok(1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::testutil::{FakeMenu, MainCase, session_fixture};
    use crate::output::capture;
    use serde_json::Value;
    use std::ffi::OsString;

    fn run_case(case: &Value) -> Vec<String> {
        let mc = MainCase::new(case);
        let ctx = Context::from_env(|k| mc.lookup(k).map(OsString::from), mc.root().to_owned());
        let menu = FakeMenu::from_case(case, &mc.host.calls);
        mc.check(case, |deps| run_with(&ctx, &menu, deps.dirs))
    }

    fn named(name: &str) -> Vec<String> {
        run_case(
            session_fixture()["select"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["name"] == name)
                .unwrap(),
        )
    }

    #[test]
    fn shorten_fixtures_match() {
        for row in session_fixture()["shorten"].as_array().unwrap() {
            let got = match shorten(row[0].as_str().unwrap(), row[1].as_i64().unwrap()) {
                Ok(s) => Value::from(s),
                Err(e) => serde_json::json!({"error": e}),
            };
            assert_eq!(got, row[2], "{row}");
        }
    }

    #[test]
    fn select_fixtures_match() {
        let bad: Vec<String> = session_fixture()["select"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(run_case)
            .collect();
        assert!(bad.is_empty(), "mismatches:\n{}", bad.join("\n"));
    }

    #[test]
    fn narrow_terminal_drops_comments_d030() {
        let bad = named("narrow");
        assert!(bad.is_empty(), "{bad:?}");
    }

    #[test]
    fn bad_action_quoting_skips_action_d031() {
        let bad = named("bad_action_quoting");
        assert!(bad.is_empty(), "{bad:?}");
    }

    #[test]
    fn em_dash_is_not_a_break_point_d032() {
        assert_eq!(shorten("foo--bar baz qux", 12).unwrap(), "[...]");
    }

    #[test]
    fn save_default_dry_run_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (r, c) = capture(|| save_default_comp_entry(dir.path(), "x.desktop", true));
        r.unwrap();
        assert!(!dir.path().join("uwsm/default-id").exists());
        assert_eq!(c.stdout, "Would save default compositor ID: x.desktop.\n");
    }
}
