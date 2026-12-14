use std::fmt;
use std::io;

pub type Result<T> = std::result::Result<T, Fail>;

/// Why an operation stopped. Nothing here means data was lost: the engine
/// deletes originals only after verification, so every failure is resumable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fail {
    /// The person pressed Pause.
    Paused,
    /// The phone went away, or ADB stopped answering.
    Disconnected(String),
    /// Anything else, in words a person can act on.
    Other(String),
}

impl fmt::Display for Fail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Paused => f.write_str("Paused"),
            Self::Disconnected(m) | Self::Other(m) => f.write_str(m),
        }
    }
}
impl std::error::Error for Fail {}

impl From<io::Error> for Fail {
    fn from(e: io::Error) -> Self {
        Self::Other(e.to_string())
    }
}
impl From<serde_json::Error> for Fail {
    fn from(e: serde_json::Error) -> Self {
        Self::Other(format!("A saved file could not be read: {e}"))
    }
}

pub fn fail<T>(message: impl Into<String>) -> Result<T> {
    Err(Fail::Other(message.into()))
}
pub fn ensure(ok: bool, message: impl FnOnce() -> String) -> Result<()> {
    if ok { Ok(()) } else { Err(Fail::Other(message())) }
}
