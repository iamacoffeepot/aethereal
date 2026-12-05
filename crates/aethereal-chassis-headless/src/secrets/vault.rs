//! The host's encrypted vault: secrets kept across runs in one file, sealed with AES-256-GCM under a data key the
//! master key wraps (ADR-0067, §4).

use super::kek::MasterKey;
use super::sealing::{self, Sealed};
use super::{SecretsUnopened, private};
use aethereal_data::{Budget, Plain, from_bytes, to_bytes};
use aethereal_secrets::{SecretError, SecretMeta, SecretName, SecretPolicy, SecretScope, SecretSource, SecretVersion};
use std::ffi::OsString;
use std::fs::{self, File, TryLockError};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

/// What a vault file begins with.
const MAGIC: &[u8; 8] = b"AETHVLT\0";

/// The vault file's format, after its magic: a format that changes takes the next. It is bound into every seal's
/// authenticated data, so bytes sealed for one format never open as another's.
const FORMAT_VERSION: u32 = 1;

/// The most bytes a vault file holds.
const MOST_VAULT_BYTES: u64 = 16 << 20;

/// The most bytes reading a vault may allocate: its contents, with room for what each decoded value holds beside its
/// bytes.
const MOST_DECODED_BYTES: usize = 64 << 20;

/// What the data key's authenticated data begins with, before the format.
const DATA_KEY_DOMAIN: &[u8] = b"aethereal.secrets.dek";

/// What each entry's authenticated data begins with, before the format.
const ENTRY_DOMAIN: &[u8] = b"aethereal.secrets.entry";

/// One secret the vault keeps: what is known of it, in the clear, so it is listed and described without opening it,
/// and its bytes, sealed under the data key binding its name, version, and policy.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.headless.secrets.entry")]
struct Entry {
    name: SecretName,
    version: SecretVersion,
    policy: SecretPolicy,
    sealed: Sealed,
}

/// What a vault file holds after its magic and format, written as plain data (ADR-0002): the version the next write
/// takes, the data key sealed under the master key, and its entries in the order of their names, each name once.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.headless.secrets.vault")]
struct Contents {
    /// The version the next write or policy update takes: never lowered, and not reset when an entry is deleted, so
    /// no entry's authenticated data is ever sealed twice.
    next_version: u64,
    data_key: Sealed,
    entries: Vec<Entry>,
}

impl Contents {
    /// Where the entry `name` is among the entries, or where it would go.
    fn find(&self, name: &SecretName) -> Result<usize, usize> {
        self.entries.binary_search_by(|entry| entry.name.cmp(name))
    }

    /// The entry `name`.
    fn entry(&self, name: &SecretName) -> Option<&Entry> {
        self.find(name).ok().map(|at| &self.entries[at])
    }

    /// Takes `version`, which is at least the next, and makes the next the one after it.
    fn take(&mut self, version: SecretVersion) -> Result<(), SecretError> {
        if version.0 < self.next_version {
            return Err(SecretError::Invalid);
        }
        self.next_version = version.0.checked_add(1).ok_or(SecretError::Io)?;

        Ok(())
    }

    /// Whether the contents keep their rules: entries in the order of their names, each once, each at a version before
    /// the next.
    fn is_ordered(&self) -> bool {
        let sorted = self.entries.windows(2).all(|pair| pair[0].name < pair[1].name);
        let versioned = self.entries.iter().all(|entry| entry.version.0 < self.next_version);

        sorted && versioned
    }
}

/// The host's vault (ADR-0067, §4): secrets kept in one file, `0600`, beside a companion lock file, `<vault>.lock`.
///
/// The file is the magic `AETHVLT\0`, the format as a little-endian `u32`, then its contents as plain data: the
/// version the next write takes, the data key sealed under the master key, and each entry, its name, version, and
/// policy in the clear and its bytes sealed under the data key. Each seal is AES-256-GCM with a fresh random 96-bit
/// nonce: the data key's binds the format, and each entry's binds the format, its name, version, and policy's
/// canonical bytes, so an entry whose policy, name, or version is edited on disk, or whose sealed bytes are moved to
/// another, does not open.
///
/// While it is open it holds a lock on the companion file, never renamed or removed, so a second vault on the same
/// path is refused, by this process or another. Each change is written whole to a sibling file, `0600`, synced, and
/// renamed over the vault, its directory synced after, so a crash leaves the vault as it was or as it became; the
/// renames leave the lock where it is.
pub(super) struct FileVault {
    path: PathBuf,
    /// The companion lock file, locked as long as the vault is open, and unlocked as it is closed with it.
    _lock: File,
    /// The data key, wiped as the vault is dropped.
    data_key: Zeroizing<[u8; 32]>,
    contents: Contents,
}

impl FileVault {
    /// The vault at `path`, opened with `master_key`, or made there with a fresh data key wrapped by it, and its
    /// directory with it, when there is none.
    ///
    /// # Errors
    ///
    /// [`SecretsUnopened::Held`] when another vault holds its lock, [`SecretsUnopened::Exposed`] when its file is readable beyond its
    /// owner, [`SecretsUnopened::WrongKey`] when it does not open with `master_key`, [`SecretsUnopened::Malformed`] when it is not a
    /// vault, and [`SecretsUnopened::Unread`] when the disk fails.
    pub(super) fn open(path: &Path, master_key: &MasterKey) -> Result<Self, SecretsUnopened> {
        let unread = |why| SecretsUnopened::Unread { path: path.to_path_buf(), why };
        if let Some(directory) = path.parent().filter(|directory| !directory.as_os_str().is_empty()) {
            #[allow(clippy::disallowed_methods, reason = "the host keeps its own vault, never through `Files`")]
            fs::create_dir_all(directory).map_err(unread)?;
        }
        let lock_path = beside(path, ".lock").ok_or_else(|| SecretsUnopened::Malformed { path: path.to_path_buf() })?;
        let lock = private::open_or_make(&lock_path)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(SecretsUnopened::Held { path: lock_path }),
            Err(TryLockError::Error(why)) => return Err(SecretsUnopened::Unread { path: lock_path, why }),
        }

        if !path.exists() {
            return Self::made(path.to_path_buf(), lock, master_key);
        }
        let mut file = private::open(path)?;
        let malformed = || SecretsUnopened::Malformed { path: path.to_path_buf() };
        if file.metadata().map_err(unread)?.len() > MOST_VAULT_BYTES {
            return Err(SecretsUnopened::Oversized { path: path.to_path_buf() });
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map_err(unread)?;
        let body = bytes.strip_prefix(MAGIC).ok_or_else(malformed)?;
        let (format, body) = body.split_first_chunk::<4>().ok_or_else(malformed)?;
        if u32::from_le_bytes(*format) != FORMAT_VERSION {
            return Err(malformed());
        }
        let contents: Contents = from_bytes(body, &mut Budget::new(MOST_DECODED_BYTES)).map_err(|_| malformed())?;
        if !contents.is_ordered() {
            return Err(malformed());
        }
        let opened = sealing::open(master_key.bytes(), &data_key_aad(), &contents.data_key)
            .map_err(|_| SecretsUnopened::WrongKey { path: path.to_path_buf() })?;
        let mut data_key = Zeroizing::new([0; 32]);
        if opened.len() != data_key.len() {
            return Err(malformed());
        }
        data_key.copy_from_slice(&opened);

        Ok(Self { path: path.to_path_buf(), _lock: lock, data_key, contents })
    }

    /// A vault made at `path`, holding `lock`, with a fresh data key wrapped by `master_key`, and written there.
    fn made(path: PathBuf, lock: File, master_key: &MasterKey) -> Result<Self, SecretsUnopened> {
        let data_key = sealing::fresh_key().map_err(|_| SecretsUnopened::Unrandom)?;
        let wrapped = sealing::seal(master_key.bytes(), &data_key_aad(), data_key.as_slice());
        let contents = Contents {
            next_version: 1,
            data_key: wrapped.map_err(|_| SecretsUnopened::Unrandom)?,
            entries: Vec::new(),
        };
        let vault = Self { path, _lock: lock, data_key, contents };
        write(&vault.path, &vault.contents).map_err(|why| SecretsUnopened::Unread { path: vault.path.clone(), why })?;

        Ok(vault)
    }

    /// The version the next write takes, at the least.
    pub(super) const fn next_version(&self) -> SecretVersion {
        SecretVersion(self.contents.next_version)
    }

    /// Whether it keeps a secret of the name `name`.
    pub(super) fn contains(&self, name: &SecretName) -> bool {
        self.contents.find(name).is_ok()
    }

    /// What is known of each secret it keeps, without opening any.
    pub(super) fn metas(&self) -> impl Iterator<Item = SecretMeta> + '_ {
        self.contents.entries.iter().map(Entry::meta)
    }

    /// What is known of the secret `name`, without opening it.
    pub(super) fn meta(&self, name: &SecretName) -> Option<SecretMeta> {
        self.contents.entry(name).map(Entry::meta)
    }

    /// The bytes of the secret `name`, opened when its policy allows `scope`, in a buffer wiped as it is dropped.
    ///
    /// # Errors
    ///
    /// [`SecretError::NotFound`] when it keeps none of that name, [`SecretError::ScopeDenied`] when its policy does not
    /// allow `scope`, before it is opened, and [`SecretError::Io`] when it does not authenticate: its policy, name,
    /// version, or bytes were changed on disk.
    pub(super) fn opened(&self, name: &SecretName, scope: &SecretScope) -> Result<Zeroizing<Vec<u8>>, SecretError> {
        let entry = self.contents.entry(name).ok_or(SecretError::NotFound)?;
        if !entry.policy.allows(scope) {
            return Err(SecretError::ScopeDenied);
        }

        entry.opened(&self.data_key)
    }

    /// The sealed bytes of the secret `name`: for a test to find them on disk.
    #[cfg(test)]
    pub(super) fn sealed(&self, name: &SecretName) -> Option<&Sealed> {
        self.contents.entry(name).map(|entry| &entry.sealed)
    }

    /// Keeps `bytes` as the secret `name`, governed by `policy`, at `version`, in place of any of that name, and writes
    /// the vault.
    ///
    /// # Errors
    ///
    /// [`SecretError::Invalid`] when `version` is before the next, and [`SecretError::Io`] when it is not written; then
    /// the vault is as it was.
    pub(super) fn put(
        &mut self,
        name: SecretName,
        bytes: &[u8],
        policy: SecretPolicy,
        version: SecretVersion,
    ) -> Result<(), SecretError> {
        let mut contents = self.contents.clone();
        contents.take(version)?;
        let sealed = sealing::seal(&self.data_key, &entry_aad(&name, version, &policy), bytes);
        let entry = Entry { name, version, policy, sealed: sealed.map_err(|_| SecretError::Io)? };
        match contents.find(&entry.name) {
            Ok(at) => contents.entries[at] = entry,
            Err(at) => contents.entries.insert(at, entry),
        }

        self.commit(contents)
    }

    /// Governs the secret `name` by `policy`, at `version`: its bytes opened under the policy they were sealed with,
    /// sealed again under the new one with a fresh nonce, and wiped; and writes the vault.
    ///
    /// # Errors
    ///
    /// [`SecretError::NotFound`] when it keeps none of that name, [`SecretError::Invalid`] when `version` is before the
    /// next, and [`SecretError::Io`] when its bytes do not authenticate or the vault is not written; then the vault is
    /// as it was.
    pub(super) fn update_policy(
        &mut self,
        name: &SecretName,
        policy: SecretPolicy,
        version: SecretVersion,
    ) -> Result<(), SecretError> {
        let mut contents = self.contents.clone();
        contents.take(version)?;
        let at = contents.find(name).map_err(|_| SecretError::NotFound)?;
        let bytes = contents.entries[at].opened(&self.data_key)?;
        let sealed = sealing::seal(&self.data_key, &entry_aad(name, version, &policy), &bytes);
        drop(bytes);
        let entry = &mut contents.entries[at];
        entry.sealed = sealed.map_err(|_| SecretError::Io)?;
        entry.version = version;
        entry.policy = policy;

        self.commit(contents)
    }

    /// Forgets the secret `name`, and writes the vault when it kept one: answers whether it did. The next version is
    /// kept, so the name written again takes a later one.
    ///
    /// # Errors
    ///
    /// [`SecretError::Io`] when it is not written; then the vault is as it was.
    pub(super) fn delete(&mut self, name: &SecretName) -> Result<bool, SecretError> {
        let Ok(at) = self.contents.find(name) else {
            return Ok(false);
        };
        let mut contents = self.contents.clone();
        contents.entries.remove(at);
        self.commit(contents)?;

        Ok(true)
    }

    /// Wraps the data key under `master_key` in place of the one it was wrapped under, with a fresh nonce, and writes
    /// the vault: one seal, whatever it keeps, as no entry is touched.
    ///
    /// # Errors
    ///
    /// [`SecretError::Io`] when it is not written; then the vault opens with the master key it opened with.
    pub(super) fn rotate_kek(&mut self, master_key: &MasterKey) -> Result<(), SecretError> {
        let mut contents = self.contents.clone();
        let wrapped = sealing::seal(master_key.bytes(), &data_key_aad(), self.data_key.as_slice());
        contents.data_key = wrapped.map_err(|_| SecretError::Io)?;

        self.commit(contents)
    }

    /// Writes `contents` over the vault's file, and keeps them once they are written.
    fn commit(&mut self, contents: Contents) -> Result<(), SecretError> {
        write(&self.path, &contents).map_err(|_| SecretError::Io)?;
        self.contents = contents;

        Ok(())
    }
}

impl Entry {
    /// What is known of the entry, without opening it.
    fn meta(&self) -> SecretMeta {
        SecretMeta {
            name: self.name.clone(),
            version: self.version,
            policy: self.policy.clone(),
            source: SecretSource::Vault,
        }
    }

    /// Its bytes, opened under `data_key` and authenticated with its name, version, and policy.
    fn opened(&self, data_key: &[u8; 32]) -> Result<Zeroizing<Vec<u8>>, SecretError> {
        sealing::open(data_key, &entry_aad(&self.name, self.version, &self.policy), &self.sealed)
            .map_err(|_| SecretError::Io)
    }
}

/// The data key's authenticated data: its domain and the format.
fn data_key_aad() -> Vec<u8> {
    [DATA_KEY_DOMAIN, &FORMAT_VERSION.to_le_bytes()].concat()
}

/// An entry's authenticated data: its domain, the format, then its name, its version, and its policy's canonical
/// bytes, the name and the policy each after its length, so no two entries' data run together alike. Each length and
/// number is little-endian; a name is at most 64 bytes, and a policy's canonical bytes are counted in a `u32` of their
/// own, so each length fits.
fn entry_aad(name: &SecretName, version: SecretVersion, policy: &SecretPolicy) -> Vec<u8> {
    let name = name.as_str().as_bytes();
    let policy = policy.canonical_bytes();
    let mut aad = Vec::with_capacity(ENTRY_DOMAIN.len() + 4 + 4 + name.len() + 8 + 4 + policy.len());
    aad.extend_from_slice(ENTRY_DOMAIN);
    aad.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
    aad.extend_from_slice(&length(name).to_le_bytes());
    aad.extend_from_slice(name);
    aad.extend_from_slice(&version.0.to_le_bytes());
    aad.extend_from_slice(&length(&policy).to_le_bytes());
    aad.extend_from_slice(&policy);

    aad
}

/// The length of `bytes` as a `u32`: a length past it, which no name or policy reaches, as its most.
fn length(bytes: &[u8]) -> u32 {
    u32::try_from(bytes.len()).unwrap_or(u32::MAX)
}

/// The path of the file beside `path` named as it is with `suffix` after: none when `path` names no file.
fn beside(path: &Path, suffix: &str) -> Option<PathBuf> {
    let mut name = OsString::from(path.file_name()?);
    name.push(suffix);

    Some(path.with_file_name(name))
}

/// Writes `contents` as the vault at `path`: whole, to a sibling file made `0600`, synced, renamed over `path`, and
/// the directory synced where the host syncs one, so the vault is either as it was or as it became. The sibling is the
/// vault's alone while the vault holds its lock, so one a crash left there is removed first.
#[allow(clippy::disallowed_methods, reason = "the host keeps its own vault, never through `Files` (ADR-0067)")]
fn write(path: &Path, contents: &Contents) -> io::Result<()> {
    let body = to_bytes(contents).map_err(|_| io::Error::other("the vault's contents do not encode"))?;
    let format = FORMAT_VERSION.to_le_bytes();
    let temporary = beside(path, ".tmp").ok_or_else(|| io::Error::other("the vault's path names no file"))?;
    match fs::remove_file(&temporary) {
        Ok(()) => {}
        Err(why) if why.kind() == io::ErrorKind::NotFound => {}
        Err(why) => return Err(why),
    }
    let mut file = private::make_new(&temporary)?;
    file.write_all(&[MAGIC.as_slice(), &format, &body].concat())?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, path)?;
    sync_directory(path);

    Ok(())
}

/// Syncs the directory holding `path`, so a rename into it outlives a crash: on Unix, where a directory opens to be
/// synced.
#[cfg(unix)]
#[allow(clippy::disallowed_methods, reason = "the host keeps its own vault, never through `Files` (ADR-0067)")]
fn sync_directory(path: &Path) {
    if let Some(directory) = path.parent().filter(|directory| !directory.as_os_str().is_empty()) {
        let _ = File::open(directory).and_then(|directory| directory.sync_all());
    }
}

/// A host whose directories do not open to be synced makes a rename as durable as it makes it.
#[cfg(not(unix))]
const fn sync_directory(_: &Path) {}
