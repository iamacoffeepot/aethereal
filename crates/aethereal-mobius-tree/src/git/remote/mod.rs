//! Fetching from and pushing to Git remotes over Smart HTTP (ADR-0068, §5): the root [`GitRemote`], its runs, and the
//! mail they are asked and answer.
//!
//! [`GitRemote`] is asked a [`FetchGit`] or a [`PushGit`] naming a [`RemoteTarget`], checks it, and serves it with a
//! run of its own beneath it: a [`FetchRun`] or a [`PushRun`], on a connection the HTTP capability's client dials for
//! it alone, over TLS when the remote is, with the secret the target names lent by the host's store for each request.
//! Nothing runs `git` or touches a disk, and no step blocks: each is a turn on the answer of the one before.
//!
//! A fetch reads the remote's advertisement of `git-upload-pack`, posts the request for its ref's pack, decodes and
//! imports the pack within the root's [`GitRemoteConfig`], stages each blob, and appends every tree, every commit, and
//! the move of a [`Head<Commit>`](aethereal_mobius_journal::Head) to the tip as one batch, answering a [`FetchedGit`].
//! A push reads the commits to push, their trees, and their blobs from the journal, writes them as one pack, reads
//! the remote's advertisement of `git-receive-pack`, and posts the pack and the move of the remote's ref, answering a
//! [`PushedGit`] with what the remote reported. What fails is a [`GitRemoteError`].

mod error;
mod fetch;
mod landing;
mod mail;
mod push;
mod root;
mod run;
mod target;
#[cfg(test)]
mod tests;

pub use error::GitRemoteError;
pub use fetch::{FetchRun, FetchRunConfig};
pub use mail::{FetchGit, FetchedGit, PushGit, PushedGit, RemoteTarget};
pub use push::{PushRun, PushRunConfig};
pub use root::{FetchFinished, GitRemote, GitRemoteConfig, PushFinished};
pub use run::{GitAppending, GitDialing, GitHeading, GitReading, GitRequesting, GitStaging};
