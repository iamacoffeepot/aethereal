//! The host's master key, which wraps the vault's data key (ADR-0067, §4): read from the service manager's credentials
//! or from a file the settings name, never from the environment, a flag, or a setting's value.

use super::{SecretsUnopened, private, sealing};
use core::fmt;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

/// The most bytes a key's file holds: 64 hexadecimal digits and a line end, with room to spare.
const MOST_KEY_FILE_BYTES: u64 = 128;

/// The digits a new key's file spells its bytes in, lowercase, as [`MasterKey::parse`] reads either case.
const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";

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

    /// A new key: 32 bytes of the system's randomness, drawn straight into a buffer wiped as it is dropped.
    ///
    /// # Errors
    ///
    /// [`SecretsUnopened::Unrandom`] when the system's randomness failed.
    pub fn generate() -> Result<Self, SecretsUnopened> {
        sealing::fresh_key().map(Self).map_err(|_| SecretsUnopened::Unrandom)
    }

    /// Makes a new key ([`Self::generate`]) and writes it as the file at `path`, as [`Self::read`] reads it back: its
    /// 64 lowercase hexadecimal digits and a line end, readable and writable by its owner alone (`0600`), with the
    /// directories above it made where they are not there. The key itself is never handed back or shown: it lives in
    /// the file alone, and its spelled bytes are wiped as they are written.
    ///
    /// With `force` unset it refuses a file already at `path`, and makes the file only where none is, so no key is
    /// ever overwritten by accident. With `force` set it replaces whatever is there: written whole to a sibling file
    /// (`<path>.tmp`), synced, and renamed over `path`, so a crash leaves the old key or the new one, never a part.
    /// The mode is `0600` rather than `0400` so the file a run makes is the same whichever way it was made.
    ///
    /// A key replaced this way no longer opens a vault it wrapped; [`NativeSecretStore::rotate_kek`] re-wraps a vault
    /// under a new key first.
    ///
    /// # Errors
    ///
    /// [`SecretsUnopened::Occupied`] when a file is at `path` and `force` is unset, [`SecretsUnopened::Unrandom`] when
    /// the system's randomness failed, and [`SecretsUnopened::Unread`] when the file or its directories are not made or
    /// written.
    ///
    /// [`NativeSecretStore::rotate_kek`]: super::NativeSecretStore::rotate_kek
    #[allow(clippy::disallowed_methods, reason = "the host keeps its own master key, never through `Files` (ADR-0067)")]
    pub fn write_new(path: &Path, force: bool) -> Result<(), SecretsUnopened> {
        let key = Self::generate()?;
        let unwritten = |why| SecretsUnopened::Unread { path: path.to_path_buf(), why };
        if let Some(directory) = path.parent().filter(|directory| !directory.as_os_str().is_empty()) {
            fs::create_dir_all(directory).map_err(unwritten)?;
        }

        let spelled = key.spelled();
        if !force {
            let file = match private::make_new(path) {
                Ok(file) => file,
                Err(why) if why.kind() == io::ErrorKind::AlreadyExists => {
                    return Err(SecretsUnopened::Occupied { path: path.to_path_buf() });
                }
                Err(why) => return Err(unwritten(why)),
            };
            return written(file, &spelled).map_err(unwritten);
        }

        let no_file = || unwritten(io::Error::other("the key's path names no file"));
        let temporary = private::beside(path, ".tmp").ok_or_else(no_file)?;
        match fs::remove_file(&temporary) {
            Ok(()) => {}
            Err(why) if why.kind() == io::ErrorKind::NotFound => {}
            Err(why) => return Err(unwritten(why)),
        }
        written(private::make_new(&temporary).map_err(unwritten)?, &spelled).map_err(unwritten)?;
        fs::rename(&temporary, path).map_err(unwritten)?;
        private::sync_directory(path);

        Ok(())
    }

    /// Its 64 lowercase hexadecimal digits and a line end, in a buffer wiped as it is dropped, made with room for all
    /// of them so it is never moved.
    fn spelled(&self) -> Zeroizing<Vec<u8>> {
        let mut spelled = Zeroizing::new(Vec::with_capacity(2 * self.0.len() + 1));
        for byte in self.0.iter() {
            spelled.push(HEX_DIGITS[usize::from(byte >> 4)]);
            spelled.push(HEX_DIGITS[usize::from(byte & 0x0f)]);
        }
        spelled.push(b'\n');

        spelled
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

/// Writes `bytes` as the whole of `file`, just made, and syncs it to disk.
fn written(mut file: File, bytes: &[u8]) -> io::Result<()> {
    file.write_all(bytes)?;

    file.sync_all()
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
