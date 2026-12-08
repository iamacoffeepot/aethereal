//! Where Bloomery keeps what outlives a run: the per-user application data directory of the platform it runs on, read
//! from the environment it was started in.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The name of Bloomery's directory where the platform's convention capitalizes it: macOS and Windows.
const TITLED: &str = "Bloomery";

/// The name of Bloomery's directory where the platform's convention does not: Linux and other Unixes.
const LOWERED: &str = "bloomery";

/// The convention a platform keeps a user's application data by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    /// `$HOME/Library/Application Support/Bloomery`.
    MacOs,
    /// `%APPDATA%\Bloomery`, the user's roaming application data.
    Windows,
    /// `$XDG_DATA_HOME/bloomery`, or `$HOME/.local/share/bloomery` when that is unset, empty, or relative, as the XDG
    /// base directory specification says.
    Unix,
}

impl Platform {
    /// The platform this build runs on.
    #[cfg(target_os = "macos")]
    pub const CURRENT: Self = Self::MacOs;

    /// The platform this build runs on.
    #[cfg(target_os = "windows")]
    pub const CURRENT: Self = Self::Windows;

    /// The platform this build runs on.
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    pub const CURRENT: Self = Self::Unix;

    /// Bloomery's data directory on this platform, reading each environment variable it needs through `var`: none
    /// when a variable the convention needs is unset or empty.
    pub fn data_directory(self, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
        let set = |name: &str| var(name).filter(|value| !value.is_empty()).map(PathBuf::from);

        match self {
            Self::MacOs => set("HOME").map(|home| home.join("Library").join("Application Support").join(TITLED)),
            Self::Windows => set("APPDATA").map(|roaming| roaming.join(TITLED)),
            Self::Unix => set("XDG_DATA_HOME")
                .filter(|data| data.is_absolute())
                .or_else(|| set("HOME").map(|home| home.join(".local").join("share")))
                .map(|data| data.join(LOWERED)),
        }
    }
}

/// `path` as a setting's text: none when it is not UTF-8, which a setting cannot carry without naming another path.
pub fn setting(path: &Path) -> Option<String> {
    path.to_str().map(String::from)
}
