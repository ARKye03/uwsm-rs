//! Compositor globals (python `CompGlobals`). Plan 5 adds `resolve`.

/// Python `None` is `None`, `""` is `Some("")`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Compositor {
    /// Full final compositor command line.
    pub cmdline: Vec<String>,
    /// Compositor args given on the CLI (without arg 0).
    pub cli_args: Vec<String>,
    pub id: String,
    /// `simple_systemd_escape(id, false)`.
    pub id_unit_string: String,
    /// Basename of `cmdline[0]`.
    pub bin_name: String,
    pub bin_id: String,
    pub desktop_names: Vec<String>,
    pub cli_desktop_names: Vec<String>,
    pub cli_desktop_names_exclusive: bool,
    pub name: Option<String>,
    pub cli_name: Option<String>,
    pub description: Option<String>,
    pub cli_description: Option<String>,
}
