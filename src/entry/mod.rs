//! Desktop entries: pyxdg-compatible parsing and validation, Exec handling, search.

mod desktop_entry;
pub mod locale;
#[cfg(test)]
pub(crate) mod testutil;

pub use desktop_entry::{DesktopEntry, ParseError, split_list};
