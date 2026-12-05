//! A store that keeps its secrets in memory: the seam tests serve their jobs, in this crate and in those that run the
//! root or use secrets (the `memory` feature).

use crate::{
    SecretError, SecretInput, SecretMeta, SecretName, SecretPolicy, SecretRetention, SecretScope, SecretSource,
    SecretStore, SecretVersion, scrub_bytes,
};
use std::collections::BTreeMap;
use std::sync::{PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use zeroize::Zeroizing;

/// One secret it keeps: what is known of it, and its bytes, wiped as they are replaced or dropped.
struct Kept {
    meta: SecretMeta,
    bytes: Zeroizing<Vec<u8>>,
}

/// What a [`MemorySecretStore`] keeps: each secret by its name, and the version the next write takes.
struct Holdings {
    secrets: BTreeMap<SecretName, Kept>,
    /// The version the next write or policy update takes: from 1, and never reset, so no version is given twice.
    next_version: u64,
}

/// A store in memory, as the native one keeps secrets encrypted on disk: every secret is kept as its retention asks,
/// in memory alike, and one inserted with [`Self::insert_external`] is read-only, as an external source's is.
///
/// Its lock is its own: a store is reached through `&self` from the threads that run jobs, many at once, and the root's
/// one mail at a time orders its turns, not its jobs.
pub struct MemorySecretStore {
    held: RwLock<Holdings>,
}

impl Default for MemorySecretStore {
    fn default() -> Self {
        Self { held: RwLock::new(Holdings { secrets: BTreeMap::new(), next_version: 1 }) }
    }
}

impl MemorySecretStore {
    /// A store that keeps nothing yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// What it keeps, to read, whatever a thread that panicked holding it left.
    fn read(&self) -> RwLockReadGuard<'_, Holdings> {
        self.held.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// What it keeps, to change, whatever a thread that panicked holding it left.
    fn write(&self) -> RwLockWriteGuard<'_, Holdings> {
        self.held.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps `input` as the secret `name`, governed by `policy`, as an external source's, which the store does not
    /// change: as a host loads one from its service manager's credentials. Answers its version.
    ///
    /// # Errors
    ///
    /// [`SecretError::Io`] when the store has given every version.
    pub fn insert_external(
        &self,
        name: SecretName,
        input: SecretInput,
        policy: SecretPolicy,
    ) -> Result<SecretVersion, SecretError> {
        self.write().keep(name, input, policy, SecretSource::External)
    }

    /// A copy of the bytes of the secret `name`, wiped as it is dropped, when its policy allows `scope`: the lock is
    /// not held while the copy is used, so a use may call the store again.
    fn opened(&self, name: &SecretName, scope: &SecretScope) -> Result<Zeroizing<Vec<u8>>, SecretError> {
        let held = self.read();
        let kept = held.secrets.get(name).ok_or(SecretError::NotFound)?;
        if !kept.meta.policy.allows(scope) {
            return Err(SecretError::ScopeDenied);
        }
        let bytes = kept.bytes.clone();
        drop(held);

        Ok(bytes)
    }
}

impl Holdings {
    /// The next version, taken.
    fn version(&mut self) -> Result<SecretVersion, SecretError> {
        let version = SecretVersion(self.next_version);
        self.next_version = self.next_version.checked_add(1).ok_or(SecretError::Io)?;

        Ok(version)
    }

    /// The secret `name`, when it may be changed: none when there is none.
    fn changeable(&mut self, name: &SecretName) -> Result<Option<&mut Kept>, SecretError> {
        match self.secrets.get_mut(name) {
            Some(kept) if kept.meta.source == SecretSource::External => Err(SecretError::ReadOnly),
            found => Ok(found),
        }
    }

    /// Governs the secret `name` by `policy`, at the next version.
    fn update_policy(&mut self, name: &SecretName, policy: SecretPolicy) -> Result<SecretVersion, SecretError> {
        if self.changeable(name)?.is_none() {
            return Err(SecretError::NotFound);
        }
        let version = self.version()?;
        let Some(kept) = self.secrets.get_mut(name) else {
            return Err(SecretError::NotFound);
        };
        kept.meta.version = version;
        kept.meta.policy = policy;

        Ok(version)
    }

    /// Keeps `input` as the secret `name` from `source`, in place of any of that name, at the next version.
    fn keep(
        &mut self,
        name: SecretName,
        input: SecretInput,
        policy: SecretPolicy,
        source: SecretSource,
    ) -> Result<SecretVersion, SecretError> {
        let version = self.version()?;
        let meta = SecretMeta { name: name.clone(), version, policy, source };
        self.secrets.insert(name, Kept { meta, bytes: input.into_zeroizing() });

        Ok(version)
    }
}

impl SecretStore for MemorySecretStore {
    fn list(&self) -> Result<Vec<SecretMeta>, SecretError> {
        Ok(self.read().secrets.values().map(|kept| kept.meta.clone()).collect())
    }

    fn describe(&self, name: &SecretName) -> Result<Option<SecretMeta>, SecretError> {
        Ok(self.read().secrets.get(name).map(|kept| kept.meta.clone()))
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
        let mut held = self.write();
        held.changeable(&name)?;

        held.keep(name, input, policy, retention.source())
    }

    fn update_policy(&self, name: &SecretName, policy: SecretPolicy) -> Result<SecretVersion, SecretError> {
        self.write().update_policy(name, policy)
    }

    fn delete(&self, name: &SecretName) -> Result<bool, SecretError> {
        let mut held = self.write();
        if held.changeable(name)?.is_none() {
            return Ok(false);
        }

        Ok(held.secrets.remove(name).is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_data::Str;

    /// The name `text` spells.
    fn name(text: &str) -> SecretName {
        let Ok(name) = SecretName::new(text) else {
            panic!("`{text}` is a name");
        };

        name
    }

    /// The scope `text` spells.
    fn scope(text: &str) -> SecretScope {
        let Ok(scope) = SecretScope::new(text) else {
            panic!("`{text}` is a scope");
        };

        scope
    }

    /// A policy allowing `scopes`.
    fn allowing(scopes: &[&str]) -> SecretPolicy {
        SecretPolicy { allowed_scopes: scopes.iter().map(|text| scope(text)).collect(), description: Str::empty() }
    }

    /// `bytes` as an input.
    fn input(bytes: &[u8]) -> SecretInput {
        let Ok(input) = SecretInput::new(bytes.to_vec()) else {
            panic!("bytes make an input");
        };

        input
    }

    /// What a use of `name` in `scope` lent, or why it lent nothing.
    #[allow(clippy::disallowed_methods, reason = "the test checks what the store lends, and keeps no secret")]
    fn lent(store: &MemorySecretStore, name: &SecretName, scope: &SecretScope) -> Result<Vec<u8>, SecretError> {
        let mut seen = Vec::new();
        store.use_secret(name, scope, &mut |bytes| seen.extend_from_slice(bytes))?;

        Ok(seen)
    }

    const API: &str = "https:api.anthropic.com";

    #[test]
    fn a_secret_put_is_listed_described_and_lent_in_its_scope() {
        // Catches metadata that drifts from what was put, a retention kept as another source, and bytes lent other
        // than those put.
        let store = MemorySecretStore::new();
        let key = name("anthropic/api-key");
        let one_run = name("sessions/claude");

        let kept = store.put(key.clone(), input(b"sk-ant-0123456789"), allowing(&[API]), SecretRetention::Persistent);
        let run = store.put(one_run, input(b"session-token"), allowing(&[]), SecretRetention::Ephemeral);

        assert_eq!(kept, Ok(SecretVersion(1)));
        assert_eq!(run, Ok(SecretVersion(2)));
        let described = SecretMeta {
            name: key.clone(),
            version: SecretVersion(1),
            policy: allowing(&[API]),
            source: SecretSource::Vault,
        };
        assert_eq!(store.describe(&key), Ok(Some(described)));
        let Ok(listed) = store.list() else {
            panic!("the store lists");
        };
        assert_eq!(
            listed.iter().map(|meta| meta.source).collect::<Vec<_>>(),
            [SecretSource::Vault, SecretSource::Ephemeral]
        );
        assert_eq!(lent(&store, &key, &scope(API)), Ok(b"sk-ant-0123456789".to_vec()));
        assert_eq!(store.describe(&name("missing")), Ok(None));
        assert_eq!(lent(&store, &name("missing"), &scope(API)), Err(SecretError::NotFound));
    }

    #[test]
    fn a_use_outside_the_policy_is_denied_before_any_bytes_are_lent() {
        // Catches a scope matched loosely, an empty policy read as allowing everything, and a denied use that calls
        // its closure anyway or scrubs the buffer it was handed.
        let store = MemorySecretStore::new();
        let key = name("anthropic/api-key");
        let unscoped = name("github/pat");
        let _ = store.put(key.clone(), input(b"sk-ant-0123456789"), allowing(&[API]), SecretRetention::Ephemeral);
        let _ = store.put(unscoped.clone(), input(b"ghp_0123456789"), allowing(&[]), SecretRetention::Ephemeral);
        let mut body = b"echo sk-ant-0123456789".to_vec();

        assert_eq!(lent(&store, &key, &scope("https:evil.example")), Err(SecretError::ScopeDenied));
        assert_eq!(lent(&store, &key, &scope("http:api.anthropic.com")), Err(SecretError::ScopeDenied));
        assert_eq!(lent(&store, &unscoped, &scope(API)), Err(SecretError::ScopeDenied));
        assert_eq!(store.scrub_secret(&key, &scope("https:evil.example"), &mut body), Err(SecretError::ScopeDenied));
        assert_eq!(body, b"echo sk-ant-0123456789");
        assert_eq!(store.scrub_secret(&key, &scope(API), &mut body), Ok(1));
        assert_eq!(body, b"echo [REDACTED]");
    }

    #[test]
    fn versions_rise_across_every_write_and_are_never_given_again_after_a_delete() {
        // Catches a counter kept per secret, or one reset as a secret is deleted, which hands a secret written again
        // under its name a version it had: an encrypted vault would reuse that entry's authenticated data.
        let store = MemorySecretStore::new();
        let key = name("github/pat");
        let other = name("anthropic/api-key");

        let first = store.put(key.clone(), input(b"ghp_first-token"), allowing(&[]), SecretRetention::Persistent);
        let rescoped = store.update_policy(&key, allowing(&["git:github.com"]));
        let beside = store.put(other, input(b"sk-ant-0123456789"), allowing(&[]), SecretRetention::Persistent);
        let deleted = store.delete(&key);
        let again = store.put(key, input(b"ghp_second-token"), allowing(&[]), SecretRetention::Persistent);

        assert_eq!(first, Ok(SecretVersion(1)));
        assert_eq!(rescoped, Ok(SecretVersion(2)));
        assert_eq!(beside, Ok(SecretVersion(3)));
        assert_eq!(deleted, Ok(true));
        assert_eq!(again, Ok(SecretVersion(4)));
        assert_eq!(store.delete(&name("missing")), Ok(false));
        assert_eq!(store.update_policy(&name("missing"), allowing(&[])), Err(SecretError::NotFound));
    }

    #[test]
    fn an_updated_policy_governs_the_next_use() {
        // Catches a policy update that bumps the version and keeps the old scopes, or drops the bytes.
        let store = MemorySecretStore::new();
        let key = name("github/pat");
        let _ =
            store.put(key.clone(), input(b"ghp_0123456789"), allowing(&["git:github.com"]), SecretRetention::Ephemeral);

        let _ = store.update_policy(&key, allowing(&["git:gitlab.com"]));

        assert_eq!(lent(&store, &key, &scope("git:github.com")), Err(SecretError::ScopeDenied));
        assert_eq!(lent(&store, &key, &scope("git:gitlab.com")), Ok(b"ghp_0123456789".to_vec()));
    }

    #[test]
    fn an_external_secret_is_read_only() {
        // Catches a store that lets a write, a policy update, or a delete over mail replace or widen a secret its host
        // loaded from outside, which it could not write back.
        let store = MemorySecretStore::new();
        let key = name("hub/credential");
        let loaded = store.insert_external(key.clone(), input(b"external-0123"), allowing(&["sessions:claude"]));

        let put = store.put(key.clone(), input(b"replaced-0123"), allowing(&[]), SecretRetention::Persistent);

        assert_eq!(loaded, Ok(SecretVersion(1)));
        assert_eq!(put, Err(SecretError::ReadOnly));
        assert_eq!(store.update_policy(&key, allowing(&["https:evil.example"])), Err(SecretError::ReadOnly));
        assert_eq!(store.delete(&key), Err(SecretError::ReadOnly));
        assert_eq!(lent(&store, &key, &scope("sessions:claude")), Ok(b"external-0123".to_vec()));
        assert_eq!(store.describe(&key).map(|meta| meta.map(|meta| meta.source)), Ok(Some(SecretSource::External)));
    }
}
