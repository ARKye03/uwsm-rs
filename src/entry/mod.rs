//! Desktop entries: pyxdg-compatible parsing and validation, Exec handling, search.

mod check;
mod desktop_entry;
mod error;
mod exec;
mod find;
pub mod locale;
mod main_arg;
mod terminal;
#[cfg(test)]
pub(crate) mod testutil;
mod validator;

pub use check::{check_entry_basic, check_entry_showin};
pub use desktop_entry::{DesktopEntry, ParseError, split_list};
pub use error::EntryError;
pub use exec::{
    ActionKeys, EntryArgs, entry_action_keys, entry_expand_str, entry_tokenize_exec,
    gen_entry_args, path2url,
};
pub use find::{NegCache, ParserAction, entry_parser_by_ids, entry_parser_session, find_entries};
pub use main_arg::MainArg;
pub use terminal::{
    Terminal, entry_parser_terminal, find_terminal_entry, read_neg_cache, write_neg_cache,
};

use std::ffi::OsString;
use std::path::PathBuf;

use crate::xdg::BaseDirs;

/// Process inputs entry functions read: XDG dirs, locale, PATH, desktop names, home and cwd.
#[derive(Clone, Debug)]
pub struct Context {
    pub dirs: BaseDirs,
    pub langs: Vec<String>,
    pub path: Option<OsString>,
    pub current_desktop: String,
    pub home: OsString,
    pub cwd: PathBuf,
}

impl Context {
    /// Builds a context from an env lookup; non-UTF-8 text values are read lossily.
    pub fn from_env(env: impl Fn(&str) -> Option<OsString>, cwd: PathBuf) -> Self {
        let text = |k: &str| env(k).map(|v| v.to_string_lossy().into_owned());
        Self {
            dirs: BaseDirs::from_env(&env),
            langs: locale::langs_from_env(text),
            path: env("PATH"),
            current_desktop: text("XDG_CURRENT_DESKTOP").unwrap_or_default(),
            home: env("HOME")
                .or_else(|| std::env::home_dir().map(PathBuf::into_os_string))
                .unwrap_or_else(|| OsString::from("~")),
            cwd,
        }
    }

    /// Context of this process.
    #[must_use]
    pub fn current() -> Self {
        Self::from_env(
            |k| std::env::var_os(k),
            std::env::current_dir().unwrap_or_default(),
        )
    }
}
