//! Error type shared by all modules.
//!
//! Every error carries enough context to tell the user what failed and,
//! when possible, what to do about it.

use std::fmt;
use std::io;
use std::path::Path;

#[derive(Debug)]
pub enum Error {
    /// An operating-system call failed. `context` says what was tried.
    Io { context: String, source: io::Error },
    /// A problem the user can fix directly, with no underlying I/O error.
    User(String),
}

impl Error {
    pub fn io(context: impl Into<String>, source: io::Error) -> Self {
        Error::Io {
            context: context.into(),
            source,
        }
    }

    pub fn user(message: impl Into<String>) -> Self {
        Error::User(message.into())
    }

    /// Actionable advice for common failures.
    pub fn hint(&self) -> Option<&'static str> {
        match self {
            Error::Io { source, .. } => match source.kind() {
                io::ErrorKind::NotFound => {
                    Some("Check that the path exists and the drive is connected.")
                }
                io::ErrorKind::PermissionDenied => {
                    Some("Close the program that uses this file, or check your permissions.")
                }
                io::ErrorKind::StorageFull => Some("Free some disk space and try again."),
                _ => None,
            },
            Error::User(_) => None,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io { context, source } => write!(f, "{context}: {source}"),
            Error::User(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io { source, .. } => Some(source),
            Error::User(_) => None,
        }
    }
}

/// Render a path for messages, logs and reports.
pub fn show(path: &Path) -> String {
    path.display().to_string()
}
