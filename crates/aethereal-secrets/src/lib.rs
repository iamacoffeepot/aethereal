//! The secrets capability (ADR-0067): one way to the credentials that capabilities send to services outside, which
//! keeps their bytes out of actors, mail, the journal, and every program.
//!
//! A secret is named by a [`SecretName`] and governed by a [`SecretPolicy`], the [`SecretScope`]s it may be used in,
//! matched exactly. The host's [`SecretStore`], a service it serves its jobs (ADR-0034), keeps secrets and is the only
//! way to their bytes: a native capability borrows a secret's bytes for one use inside a closure with
//! [`SecretStore::use_secret`], a call `clippy.toml` disallows but where reviewed, and redacts it from what comes back
//! with [`SecretStore::scrub_secret`], which [`scrub_bytes`] does for any store.
//!
//! [`Secrets`] is the root at `path::<Secrets>(())`: any actor asks it [`ListSecrets`] and [`DescribeSecret`], and is
//! answered [`SecretMeta`], never bytes; an actor of a native type its [`SecretsConfig`] lists, checked by the
//! [`SecretAdmin`] guard, asks it [`PutSecret`], whose bytes cross as a [`SecretInput`] resource and never as data,
//! [`UpdateSecretPolicy`], and [`DeleteSecret`]. No mail reads a secret back.
//!
//! The crate holds no cryptography, storage, or protocol: a native host serves the store, encrypted on its disk, and
//! the `memory` feature serves [`MemorySecretStore`] for tests.

#![forbid(unsafe_code)]
#![cfg_attr(
    not(feature = "memory"),
    allow(rustdoc::broken_intra_doc_links, reason = "the store in memory, named above, is the `memory` feature's")
)]

mod input;
#[cfg(any(test, feature = "memory"))]
mod memory;
mod meta;
mod name;
mod policy;
mod scope;
mod scrub;
mod secrets;
mod store;

pub use input::SecretInput;
#[cfg(any(test, feature = "memory"))]
pub use memory::MemorySecretStore;
pub use meta::{SecretError, SecretMeta, SecretRetention, SecretSource, SecretVersion};
pub use name::{SECRET_NAME_BYTES, SecretName};
pub use policy::SecretPolicy;
pub use scope::{SECRET_SCOPE_BYTES, SecretScope};
pub use scrub::{REDACTED, SCRUBBED_BYTES, scrub_bytes};
pub use secrets::{
    DeleteSecret, DescribeSecret, ListSecrets, PutSecret, SecretAdmin, SecretDeleted, SecretDescribed, SecretWritten,
    Secrets, SecretsConfig, SecretsListed, UpdateSecretPolicy,
};
pub use store::SecretStore;
