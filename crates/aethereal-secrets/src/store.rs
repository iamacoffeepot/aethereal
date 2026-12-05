//! The host's store of secrets: a service it serves the jobs of [`Secrets`](crate::Secrets) and of the capabilities
//! that use secrets at their boundaries (ADR-0034, ADR-0067).

use crate::{
    SecretError, SecretInput, SecretMeta, SecretName, SecretPolicy, SecretRetention, SecretScope, SecretVersion,
};

/// The host's store of secrets (ADR-0067, §2): what a native host serves its jobs, and the only way to a secret's
/// bytes. Nothing it answers carries them: a capability that sends a secret on borrows its bytes inside a closure with
/// [`Self::use_secret`], for one use, and redacts them from what comes back with [`Self::scrub_secret`].
///
/// Every call is a job's, on `Io`, as a store's storage may wait on a disk or decrypt; a host serves one store, which
/// many jobs reach at once through `&self`.
pub trait SecretStore: Send + Sync + 'static {
    /// What it knows of every secret it keeps, without their bytes.
    fn list(&self) -> Result<Vec<SecretMeta>, SecretError>;

    /// What it knows of the secret `name`, without its bytes: none when it keeps none of that name.
    fn describe(&self, name: &SecretName) -> Result<Option<SecretMeta>, SecretError>;

    /// Lends the bytes of the secret `name` to `f`, once, for a use in `scope`: when its policy allows `scope`, the
    /// store opens the secret into a buffer of its own, calls `f` with it, and wipes it as `f` returns or unwinds. The
    /// bytes are borrowed for the call alone, so no caller holds them past it, across a wait, or in an actor's state.
    ///
    /// It is a disallowed method (`clippy.toml`): each call is a boundary where a secret leaves the store, written only
    /// where it has been reviewed, under `#[allow(clippy::disallowed_methods, reason = "...")]`.
    ///
    /// # Errors
    ///
    /// [`SecretError::NotFound`] when it keeps no secret of that name, and [`SecretError::ScopeDenied`] when its policy
    /// does not allow `scope`, before its bytes are opened; then `f` is not called.
    fn use_secret(&self, name: &SecretName, scope: &SecretScope, f: &mut dyn FnMut(&[u8])) -> Result<(), SecretError>;

    /// Replaces each occurrence of the secret `name` in `buf` with a redaction, as [`scrub_bytes`](crate::scrub_bytes)
    /// does, when its policy allows `scope`, and answers how many it replaced: for what comes back from a use of that
    /// secret in that scope. Only that secret is opened, and it is wiped as soon as `buf` is scrubbed.
    ///
    /// # Errors
    ///
    /// As [`Self::use_secret`]; then `buf` is left as it was.
    fn scrub_secret(&self, name: &SecretName, scope: &SecretScope, buf: &mut Vec<u8>) -> Result<usize, SecretError>;

    /// Keeps `input` as the secret `name`, governed by `policy`, for as long as `retention` says, in place of any it
    /// kept of that name, and answers its new version.
    ///
    /// # Errors
    ///
    /// [`SecretError::ReadOnly`] when a secret of that name comes from an external source, and
    /// [`SecretError::Locked`] when the store holds no key to keep a persistent secret with.
    fn put(
        &self,
        name: SecretName,
        input: SecretInput,
        policy: SecretPolicy,
        retention: SecretRetention,
    ) -> Result<SecretVersion, SecretError>;

    /// Governs the secret `name` by `policy` from here on, and answers its new version.
    ///
    /// # Errors
    ///
    /// [`SecretError::NotFound`] when it keeps no secret of that name, and [`SecretError::ReadOnly`] when the secret
    /// comes from an external source.
    fn update_policy(&self, name: &SecretName, policy: SecretPolicy) -> Result<SecretVersion, SecretError>;

    /// Forgets the secret `name`, wiping its bytes, and answers whether it kept one of that name.
    ///
    /// # Errors
    ///
    /// [`SecretError::ReadOnly`] when the secret comes from an external source.
    fn delete(&self, name: &SecretName) -> Result<bool, SecretError>;
}
