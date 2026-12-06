//! The secrets capability on the native host (ADR-0067, §4): the store that keeps secrets in three tiers, an encrypted
//! vault on disk, memory, and read-only secrets loaded from outside, served to the host's jobs, and its bootstrap.
//!
//! The vault ([`vault`]) seals each secret with AES-256-GCM under a data key the host's [`MasterKey`] wraps, binding
//! its policy into each seal, and is held by one store at a time through a lock on a companion file. The master key is
//! read from the service manager's credentials or a file its owner alone may read ([`kek`]); with none, the store still
//! opens, keeping secrets in memory and serving those loaded from outside ([`external`]), and refuses persistent ones.
//!
//! The host's owner provisions the vault from a shell with the `aethereal-secrets` tool ([`admin`]), which opens it
//! through the same store.

#![forbid(unsafe_code)]

mod admin;
mod bootstrap;
mod external;
mod kek;
mod private;
mod sealing;
#[cfg(test)]
mod tests;
mod unopened;
mod vault;

pub use admin::{SecretTyping, SecretsAdminFailure, run_secrets_admin};
pub use bootstrap::{ExternalSecretSettings, SecretsBootSettings, bootstrap_secrets};
pub use kek::MasterKey;
pub use unopened::SecretsUnopened;

use aethereal_secrets::{
    SecretError, SecretInput, SecretMeta, SecretName, SecretPolicy, SecretRetention, SecretScope, SecretSource,
    SecretStore, SecretVersion, scrub_bytes,
};
use external::External;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use vault::FileVault;
use zeroize::Zeroizing;

/// A secret held in memory, in the ephemeral tier or loaded from outside: its version, its policy, and its bytes,
/// wiped as they are replaced or dropped.
struct Kept {
    version: SecretVersion,
    policy: SecretPolicy,
    bytes: Zeroizing<Vec<u8>>,
}

impl Kept {
    /// What is known of it, as the secret `name` from `source`.
    fn meta(&self, name: &SecretName, source: SecretSource) -> SecretMeta {
        SecretMeta { name: name.clone(), version: self.version, policy: self.policy.clone(), source }
    }

    /// A copy of its bytes, wiped as it is dropped, when its policy allows `scope`.
    fn opened(&self, scope: &SecretScope) -> Result<Zeroizing<Vec<u8>>, SecretError> {
        if !self.policy.allows(scope) {
            return Err(SecretError::ScopeDenied);
        }

        Ok(self.bytes.clone())
    }
}

/// Where persistent secrets are kept: the vault, or nowhere, when the host was given no master key.
enum Keeping {
    Vault(FileVault),
    Keyless,
}

impl Keeping {
    /// The version the vault's next write takes, at the least: 1 when there is no vault.
    const fn next_version(&self) -> u64 {
        match self {
            Self::Vault(vault) => vault.next_version().0,
            Self::Keyless => 1,
        }
    }

    /// Whether the vault keeps a secret of the name `name`.
    fn contains(&self, name: &SecretName) -> bool {
        match self {
            Self::Vault(vault) => vault.contains(name),
            Self::Keyless => false,
        }
    }

    /// The vault.
    ///
    /// # Errors
    ///
    /// [`SecretError::Locked`] when there is none.
    const fn vault(&mut self) -> Result<&mut FileVault, SecretError> {
        match self {
            Self::Vault(vault) => Ok(vault),
            Self::Keyless => Err(SecretError::Locked),
        }
    }
}

/// The mutable tiers of the store under one lock: the vault, the memory tier, and the version the next write takes.
struct State {
    keeping: Keeping,
    ephemeral: BTreeMap<SecretName, Kept>,
    /// The version the next write takes, at the least: above every version given in this run, in any tier.
    next_version: u64,
}

impl State {
    /// The next version, taken: after every version given in this run, in any tier, and every one the vault gave.
    fn version(&mut self) -> Result<SecretVersion, SecretError> {
        let version = self.next_version.max(self.keeping.next_version());
        self.next_version = version.checked_add(1).ok_or(SecretError::Io)?;

        Ok(SecretVersion(version))
    }
}

/// The native host's store of secrets (ADR-0067, §4), served to its jobs as the [`SecretStore`]: secrets loaded
/// read-only from outside, secrets held in memory alone, and secrets kept across runs in the encrypted vault, when the
/// host has a master key.
///
/// A name is in one tier at a time. One loaded from outside comes first and is read-only: a write, policy update, or
/// delete of it is refused [`SecretError::ReadOnly`]. A secret written with the other retention than the one it has
/// moves, leaving the tier it was in. Every version, in any tier, comes from one counter that only rises, and the
/// vault's, which it keeps on disk, is never reset by a delete.
///
/// A use checks the secret's policy before it opens it, and lends its bytes to the closure after the lock is let go,
/// in a buffer wiped as the closure returns or unwinds, so a closure that calls the store again does not wait on it.
///
/// The store is reached through `&self` from the threads that run jobs, many at once, and the secrets root's one mail
/// at a time orders its turns, not its jobs. One read-write lock covers the vault, the memory tier, and the version
/// counter: reads across every tier run in parallel without touching disk, and writes take the lock exclusively.
pub struct NativeSecretStore {
    external: External,
    state: RwLock<State>,
}

impl NativeSecretStore {
    /// The store `settings` describe: its external secrets loaded, and its vault opened, or made, with the master key
    /// they name, when they name both.
    ///
    /// # Errors
    ///
    /// Why it did not open: an external secret, the master key, or the vault, as [`SecretsUnopened`] says.
    pub fn open(settings: &SecretsBootSettings) -> Result<Self, SecretsUnopened> {
        let external = External::load(&settings.external, &|| settings.credentials_directory())?;
        let master_key = settings.master_key()?;
        let keeping = match (settings.vault_path.as_deref(), master_key) {
            (Some(path), Some(master_key)) => Keeping::Vault(FileVault::open(Path::new(path), &master_key)?),
            (None, None) => Keeping::Keyless,
            (Some(_), None) | (None, Some(_)) => return Err(SecretsUnopened::Incomplete),
        };
        let next_version = keeping.next_version().max(external.next_version());

        Ok(Self { external, state: RwLock::new(State { keeping, ephemeral: BTreeMap::new(), next_version }) })
    }

    /// Wraps the vault's data key under `new_kek`, the new master key, in place of the one it opened with, and writes
    /// the vault: one seal, however many secrets it keeps, as none is touched and none takes a new version. From here
    /// on the vault opens with `new_kek` alone.
    ///
    /// # Errors
    ///
    /// [`SecretError::Locked`] when the store has no vault, and [`SecretError::Io`] when it is not written; then the
    /// vault opens with the master key it opened with.
    pub fn rotate_kek(&self, new_kek: &MasterKey) -> Result<(), SecretError> {
        self.write().keeping.vault()?.rotate_kek(new_kek)
    }

    /// The mutable tiers, to read, whatever a thread that panicked holding the lock left.
    fn read(&self) -> RwLockReadGuard<'_, State> {
        self.state.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// The mutable tiers, to change, whatever a thread that panicked holding the lock left: each change is committed
    /// to the vault only once it is written, so a panic leaves the vault as it was.
    fn write(&self) -> RwLockWriteGuard<'_, State> {
        self.state.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// A copy of the bytes of the secret `name`, wiped as it is dropped, when its policy allows `scope`, with the lock
    /// let go.
    fn opened(&self, name: &SecretName, scope: &SecretScope) -> Result<Zeroizing<Vec<u8>>, SecretError> {
        if let Some(kept) = self.external.get(name) {
            return kept.opened(scope);
        }
        let state = self.read();
        if let Some(kept) = state.ephemeral.get(name) {
            return kept.opened(scope);
        }
        match &state.keeping {
            Keeping::Vault(vault) => vault.opened(name, scope),
            Keeping::Keyless => Err(SecretError::NotFound),
        }
    }

    /// Refuses a change to the secret `name` when it was loaded from outside.
    fn changeable(&self, name: &SecretName) -> Result<(), SecretError> {
        if self.external.contains(name) {
            return Err(SecretError::ReadOnly);
        }

        Ok(())
    }
}

impl SecretStore for NativeSecretStore {
    fn list(&self) -> Result<Vec<SecretMeta>, SecretError> {
        let state = self.read();
        let external = self.external.iter().map(|(name, kept)| kept.meta(name, SecretSource::External));
        let in_memory = state.ephemeral.iter().map(|(name, kept)| kept.meta(name, SecretSource::Ephemeral));
        let in_vault: Vec<SecretMeta> = match &state.keeping {
            Keeping::Vault(vault) => vault.metas().collect(),
            Keeping::Keyless => Vec::new(),
        };
        // A secret loaded from outside hides one of its name the vault kept from before it was.
        let mut metas: Vec<SecretMeta> =
            in_memory.chain(in_vault).filter(|meta| !self.external.contains(&meta.name)).chain(external).collect();
        drop(state);
        metas.sort_by(|one, other| one.name.cmp(&other.name));

        Ok(metas)
    }

    fn describe(&self, name: &SecretName) -> Result<Option<SecretMeta>, SecretError> {
        if let Some(kept) = self.external.get(name) {
            return Ok(Some(kept.meta(name, SecretSource::External)));
        }
        let state = self.read();
        if let Some(kept) = state.ephemeral.get(name) {
            return Ok(Some(kept.meta(name, SecretSource::Ephemeral)));
        }
        let meta = match &state.keeping {
            Keeping::Vault(vault) => vault.meta(name),
            Keeping::Keyless => None,
        };
        drop(state);

        Ok(meta)
    }

    fn use_secret(&self, name: &SecretName, scope: &SecretScope, f: &mut dyn FnMut(&[u8])) -> Result<(), SecretError> {
        let bytes = self.opened(name, scope)?;
        f(&bytes);

        Ok(())
    }

    fn scrub_secret(&self, name: &SecretName, scope: &SecretScope, buf: &mut Vec<u8>) -> Result<usize, SecretError> {
        let bytes = self.opened(name, scope)?;

        Ok(scrub_bytes(&bytes, buf))
    }

    fn put(
        &self,
        name: SecretName,
        input: SecretInput,
        policy: SecretPolicy,
        retention: SecretRetention,
    ) -> Result<SecretVersion, SecretError> {
        self.changeable(&name)?;
        let bytes = input.into_zeroizing();
        let mut state = self.write();
        match retention {
            // Kept in the vault first, then forgotten in memory, so a failed write leaves the secret as it was.
            SecretRetention::Persistent => {
                if !matches!(state.keeping, Keeping::Vault(_)) {
                    return Err(SecretError::Locked);
                }
                let version = state.version()?;
                state.keeping.vault()?.put(name.clone(), &bytes, policy, version)?;
                state.ephemeral.remove(&name);
                drop(state);

                Ok(version)
            }
            // Forgotten in the vault first, so a failed write leaves the secret as it was, not in two tiers.
            SecretRetention::Ephemeral => {
                let version = state.version()?;
                if let Keeping::Vault(vault) = &mut state.keeping {
                    vault.delete(&name)?;
                }
                state.ephemeral.insert(name, Kept { version, policy, bytes });
                drop(state);

                Ok(version)
            }
        }
    }

    fn update_policy(&self, name: &SecretName, policy: SecretPolicy) -> Result<SecretVersion, SecretError> {
        self.changeable(name)?;
        let mut state = self.write();
        let in_memory = state.ephemeral.contains_key(name);
        let in_vault = state.keeping.contains(name);
        if !(in_memory || in_vault) {
            return Err(SecretError::NotFound);
        }

        let version = state.version()?;
        if let Some(kept) = state.ephemeral.get_mut(name) {
            kept.version = version;
            kept.policy = policy;
            return Ok(version);
        }
        state.keeping.vault()?.update_policy(name, policy, version)?;
        drop(state);

        Ok(version)
    }

    fn delete(&self, name: &SecretName) -> Result<bool, SecretError> {
        self.changeable(name)?;
        let mut state = self.write();
        if state.ephemeral.remove(name).is_some() {
            return Ok(true);
        }

        match &mut state.keeping {
            Keeping::Vault(vault) => vault.delete(name),
            Keeping::Keyless => Ok(false),
        }
    }
}
