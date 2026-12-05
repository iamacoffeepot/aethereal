//! Why the native store of secrets did not open as the host started (ADR-0067, §4).

use core::error::Error;
use core::fmt::{self, Display, Formatter};
use std::io;
use std::path::PathBuf;

/// Why the native store of secrets did not open: each refusal names the file or setting it is about, and never a
/// secret's bytes.
#[derive(Debug)]
pub enum SecretsUnopened {
    /// The file at this path could not be read, made, or written.
    Unread { path: PathBuf, why: io::Error },
    /// The file at this path may be read or written by its group or by others, as these mode bits say: a vault, a key,
    /// or a secret is kept readable by its owner alone (`0600` or `0400`).
    Exposed { path: PathBuf, mode: u32 },
    /// The file at this path is past the most bytes such a file holds.
    Oversized { path: PathBuf },
    /// The file at this path holds no master key: neither 32 bytes, nor 64 hexadecimal digits and an optional line end.
    Unkeyed { path: PathBuf },
    /// The vault at this path is not one this host writes: its header, format, or contents do not read.
    Malformed { path: PathBuf },
    /// The vault at this path did not open with the master key given: its data key did not authenticate.
    WrongKey { path: PathBuf },
    /// The vault at this path is open in another store, which holds the lock on its companion file at this path.
    Held { path: PathBuf },
    /// A credential is named, and neither the settings nor the service manager (`CREDENTIALS_DIRECTORY`) name the
    /// directory of credentials.
    NoCredentialsDirectory,
    /// The credential's name is no file's name within the directory of credentials.
    Uncredentialed { credential: String },
    /// The settings name a vault and no master key, or a master key and no vault.
    Incomplete,
    /// An external secret's name does not spell a secret's name.
    Unnamed { name: String },
    /// An external secret's scope does not spell a scope.
    Unscoped { scope: String },
    /// An external secret names neither a file nor a credential, or both.
    Unsourced { name: String },
    /// An external secret's file at this path is empty, which is no secret.
    Empty { path: PathBuf },
    /// Two external secrets share this name.
    Repeated { name: String },
    /// The system's randomness failed, so no data key or master key could be made.
    Unrandom,
    /// A new master key was to be made as the file at this path, and a file is already there: it is kept as it is.
    Occupied { path: PathBuf },
}

impl Display for SecretsUnopened {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unread { path, why } => write!(f, "{} was not read or written: {why}", path.display()),
            Self::Exposed { path, mode } => {
                write!(f, "{} is readable beyond its owner (mode {mode:o}); keep it 0600 or 0400", path.display())
            }
            Self::Oversized { path } => write!(f, "{} is past the most bytes such a file holds", path.display()),
            Self::Unkeyed { path } => {
                write!(f, "{} holds no master key: 32 bytes, or 64 hexadecimal digits", path.display())
            }
            Self::Malformed { path } => write!(f, "{} is not a vault this host writes", path.display()),
            Self::WrongKey { path } => write!(f, "{} does not open with the master key given", path.display()),
            Self::Held { path } => write!(f, "another store holds the lock {}", path.display()),
            Self::NoCredentialsDirectory => {
                write!(f, "a credential is named, and no directory of credentials is set or handed in")
            }
            Self::Uncredentialed { credential } => write!(f, "`{credential}` is no credential's name"),
            Self::Incomplete => write!(f, "a vault and its master key are named together, or neither is"),
            Self::Unnamed { name } => write!(f, "`{name}` is no secret's name"),
            Self::Unscoped { scope } => write!(f, "`{scope}` is no secret's scope"),
            Self::Unsourced { name } => write!(f, "the external secret `{name}` names one file or one credential"),
            Self::Empty { path } => write!(f, "{} is empty, which is no secret", path.display()),
            Self::Repeated { name } => write!(f, "the external secret `{name}` is named twice"),
            Self::Unrandom => write!(f, "the system's randomness failed"),
            Self::Occupied { path } => write!(f, "{} is already there, and is kept as it is", path.display()),
        }
    }
}

impl Error for SecretsUnopened {}
