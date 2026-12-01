//! Entry module errors.

#[derive(Debug, thiserror::Error)]
pub enum EntryError {
    #[error("Encountered unescaped {0} in Exec")]
    ExecUnescaped(String),
    #[error("Encountered unquoted {0} in Exec")]
    ExecUnquoted(String),
    #[error("entry \"{file}\" does not have action \"{action}\"")]
    NoAction { file: String, action: String },
    #[error("{0}")]
    Args(String),
}
