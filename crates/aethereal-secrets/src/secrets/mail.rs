//! What an actor asks [`Secrets`](crate::Secrets), and what it is answered (ADR-0067, §3). Nothing here carries a
//! secret's bytes but [`PutSecret`], and it carries them only as a resource's ticket.

use crate::{SecretError, SecretInput, SecretMeta, SecretName, SecretPolicy, SecretRetention, SecretVersion};
use aethereal_actor::Given;
use aethereal_data::{Bound, Plain};

/// Say what is known of every secret the store keeps, without their bytes: asked of [`Secrets`](crate::Secrets) by
/// anyone, and answered a [`SecretsListed`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.secrets.list_secrets")]
pub struct ListSecrets;

/// Say what is known of the secret `name`, without its bytes: asked of [`Secrets`](crate::Secrets) by anyone, and
/// answered a [`SecretDescribed`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.secrets.describe_secret")]
pub struct DescribeSecret {
    /// The secret.
    pub name: SecretName,
}

/// Keep `input` as the secret `name`, governed by `policy`, for as long as `retention` says: asked of
/// [`Secrets`](crate::Secrets) by a listed native admin alone ([`SecretAdmin`](crate::SecretAdmin)), and answered a
/// [`SecretWritten`]. The bytes cross as a resource, never as data, and are wiped wherever the input is dropped: in a
/// refused put too.
#[derive(Debug, Bound)]
#[kind(name = "aether.secrets.put_secret")]
pub struct PutSecret {
    /// The secret's name.
    pub name: SecretName,
    /// Its bytes.
    pub input: Given<SecretInput>,
    /// Where it may be used.
    pub policy: SecretPolicy,
    /// How long it is kept.
    pub retention: SecretRetention,
}

/// Govern the secret `name` by `policy` from here on: asked of [`Secrets`](crate::Secrets) by a listed native admin
/// alone ([`SecretAdmin`](crate::SecretAdmin)), and answered a [`SecretWritten`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.secrets.update_secret_policy")]
pub struct UpdateSecretPolicy {
    /// The secret.
    pub name: SecretName,
    /// Its policy from here on.
    pub policy: SecretPolicy,
}

/// Forget the secret `name`: asked of [`Secrets`](crate::Secrets) by a listed native admin alone
/// ([`SecretAdmin`](crate::SecretAdmin)), and answered a [`SecretDeleted`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.secrets.delete_secret")]
pub struct DeleteSecret {
    /// The secret.
    pub name: SecretName,
}

/// What became of a [`ListSecrets`]: what the store answered.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.secrets.secrets_listed")]
pub struct SecretsListed(pub Result<Vec<SecretMeta>, SecretError>);

/// What became of a [`DescribeSecret`]: what the store answered.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.secrets.secret_described")]
pub struct SecretDescribed(pub Result<Option<SecretMeta>, SecretError>);

/// What became of a [`PutSecret`] or an [`UpdateSecretPolicy`]: the secret's new version, or why there is none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.secrets.secret_written")]
pub struct SecretWritten(pub Result<SecretVersion, SecretError>);

/// What became of a [`DeleteSecret`]: whether the store kept a secret of that name, or why it did not answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.secrets.secret_deleted")]
pub struct SecretDeleted(pub Result<bool, SecretError>);
