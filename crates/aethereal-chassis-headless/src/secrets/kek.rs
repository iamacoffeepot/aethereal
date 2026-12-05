//! The host's master key, which wraps the vault's data key (ADR-0067, §4): read from the service manager's credentials
//! or from a file the settings name, never from the environment, a flag, or a setting's value.

use super::{SecretsUnopened, private};
use core::fmt;
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

/// The most bytes a key's file holds: 64 hexadecimal digits and a line end, with room to spare.
const MOST_KEY_FILE_BYTES: u64 = 128;

/// The host's 256-bit master key (the key-encryption key), which wraps the vault's data key: the vault's entries are
/// sealed with the data key alone, so a new master key re-wraps that one key and touches no entry. Its bytes are wiped
/// as it is dropped, and its `Debug` shows none of them.
pub struct MasterKey(Zeroizing<[u8; 32]>);

impl MasterKey {
    /// The key `bytes` spell: 32 bytes as they are, or 64 hexadecimal digits of either case, with one line end (`\n`
    /// or `\r\n`) or none after them.
    #[must_use]
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let mut key = Zeroizing::new([0; 32]);
        if let Ok(raw) = <&[u8; 32]>::try_from(bytes) {
            key.copy_from_slice(raw);
            return Some(Self(key));
        }

        let digits = bytes.strip_suffix(b"\r\n").or_else(|| bytes.strip_suffix(b"\n")).unwrap_or(bytes);
        if digits.len() != 64 {
            return None;
        }
        for (byte, pair) in key.iter_mut().zip(digits.chunks_exact(2)) {
            *byte = (digit(pair[0])? << 4) | digit(pair[1])?;
        }

        Some(Self(key))
    }

    /// The key in the file at `path`, as [`Self::parse`] reads it: a file its owner alone may read (`0400` or
    /// `0600`), as a keyfile the settings name is.
    ///
    /// # Errors
    ///
    /// [`SecretsUnopened::Unread`] when it is not read, [`SecretsUnopened::Exposed`] when others may read it, and
    /// [`SecretsUnopened::Oversized`] or [`SecretsUnopened::Unkeyed`] when it holds no key.
    pub fn read(path: &Path) -> Result<Self, SecretsUnopened> {
        let bytes = private::read(path, MOST_KEY_FILE_BYTES)?;

        Self::parse(&bytes).ok_or_else(|| SecretsUnopened::Unkeyed { path: path.to_path_buf() })
    }

    /// The key in the credential `credential` within `directory`, the service manager's directory of credentials
    /// (systemd's `CREDENTIALS_DIRECTORY`), as [`Self::read`] reads a file.
    ///
    /// # Errors
    ///
    /// As [`Self::read`], and [`SecretsUnopened::Uncredentialed`] when `credential` is no file's name within `directory`.
    pub fn read_credential(directory: &Path, credential: &str) -> Result<Self, SecretsUnopened> {
        Self::read(&credential_path(directory, credential)?)
    }

    /// Its 32 bytes, for the vault to wrap its data key with.
    pub(super) fn bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for MasterKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MasterKey(..)")
    }
}

/// The path of the credential `credential` within `directory`: refused when it is not one file's name there, so a
/// setting cannot reach outside the directory.
pub(super) fn credential_path(directory: &Path, credential: &str) -> Result<PathBuf, SecretsUnopened> {
    let is_empty = credential.is_empty();
    let is_relative = matches!(credential, "." | "..");
    let has_separator = credential.contains(['/', '\\']);
    if is_empty || is_relative || has_separator {
        return Err(SecretsUnopened::Uncredentialed { credential: credential.to_owned() });
    }

    Ok(directory.join(credential))
}

/// The value of one hexadecimal digit of either case: none when `byte` is not one.
const fn digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}
