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
    #[error("{0}")]
    Check(String),
    #[error("Invalid Desktop Entry Action \"{0}\"")]
    InvalidAction(String),
    #[error("Invalid Desktop Entry ID \"{0}\"")]
    InvalidEntryId(String),
    #[error("Argument is not an executable: {0}")]
    NotExecutable(String),
    #[error("\"{0}\" not found or is not executable!")]
    ExecNotFound(String),
    #[error("Argument is not a path: {0}")]
    NotAPath(String),
    #[error("Path \"{0}\" does not exist!")]
    PathMissing(String),
    #[error("Path \"{0}\" is not readable!")]
    PathNotReadable(String),
    #[error("Path \"{0}\" is not executable!")]
    PathNotExecutable(String),
    #[error("Failed to parse entry \"{id}\" from \"{path}\"")]
    ParseFailed {
        id: String,
        path: String,
        #[source]
        source: super::ParseError,
    },
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("Could not find a Terminal Emulator application")]
    NoTerminal,
}
