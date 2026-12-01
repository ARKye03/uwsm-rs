//! Desktop entries: pyxdg-compatible parsing and validation, Exec handling, search.

mod desktop_entry;
mod error;
mod exec;
pub mod locale;
#[cfg(test)]
pub(crate) mod testutil;
mod validator;

pub use desktop_entry::{DesktopEntry, ParseError, split_list};
pub use error::EntryError;
pub use exec::{
    ActionKeys, EntryArgs, entry_action_keys, entry_expand_str, entry_tokenize_exec,
    gen_entry_args, path2url,
};
