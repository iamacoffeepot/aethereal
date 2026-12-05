//! What is known of a secret without its bytes, and why a use or write of one failed (ADR-0067, §1).

use crate::{SecretName, SecretPolicy};
use aethereal_data::Plain;

/// A secret's revision, allocated from its store's one counter on every write and policy update: never a hash of its
/// bytes, and never reused, as the counter is not reset when a secret is deleted. A secret deleted and written again
/// under its name has a higher version than it had.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "aether.secrets.version")]
pub struct SecretVersion(pub u64);

/// Where a secret lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.secrets.source")]
pub enum SecretSource {
    /// Persisted in the host's encrypted vault.
    Vault,
    /// Held in memory only, and wiped when the host exits.
    Ephemeral,
    /// Loaded read-only from a source outside the store, such as the credentials a service manager hands its process.
    External,
}

/// How long a secret written is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.secrets.retention")]
pub enum SecretRetention {
    /// In the host's vault, across runs: [`SecretSource::Vault`].
    Persistent,
    /// In memory, for this run alone: [`SecretSource::Ephemeral`].
    Ephemeral,
}

impl SecretRetention {
    /// Where a secret written with this retention lives.
    #[must_use]
    pub const fn source(self) -> SecretSource {
        match self {
            Self::Persistent => SecretSource::Vault,
            Self::Ephemeral => SecretSource::Ephemeral,
        }
    }
}

/// What is known of a secret without its bytes: what [`ListSecrets`](crate::ListSecrets) and
/// [`DescribeSecret`](crate::DescribeSecret) answer, which never carries a secret's bytes.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.secrets.meta")]
pub struct SecretMeta {
    /// Its name.
    pub name: SecretName,
    /// Its revision.
    pub version: SecretVersion,
    /// Where it may be used.
    pub policy: SecretPolicy,
    /// Where it lives.
    pub source: SecretSource,
}

/// Why a store did not do what it was asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.secrets.error")]
pub enum SecretError {
    /// No secret has that name.
    NotFound,
    /// The secret's policy does not allow the scope it was asked for in.
    ScopeDenied,
    /// The secret comes from a source outside the store, which the store does not change.
    ReadOnly,
    /// The store holds no key to keep secrets persistently with.
    Locked,
    /// What was asked does not conform: a name, a scope, or secret bytes, such as none.
    Invalid,
    /// The store's storage failed.
    Io,
    /// The host serves no store.
    Unavailable,
}
