//! What an actor asks [`GitRemote`](super::GitRemote), and what it is answered (ADR-0068, §5).

use super::GitRemoteError;
use crate::Commit;
use crate::git::pack::GitLinkPolicy;
use crate::git::{GitIdentity, GitNames, GitOid, NamedCommit};
use aethereal_actor::Bytes;
use aethereal_bloomery_journal::{Cause, Ref, Seq, Symbol};
use aethereal_data::{Bound, Plain, Str};
use aethereal_http::{Peer, SecretAuth};
use alloc::vec::Vec;

/// A Git repository served over Smart HTTP: the server, the repository's path on it, and the secret a request to it is
/// sent with.
///
/// The repository's path, such as `/owner/repo.git`, starts with `/`, does not end with one, and holds no query,
/// fragment, whitespace, or control byte: the service's paths, `<repo_path>/info/refs` and
/// `<repo_path>/git-upload-pack`, are written after it. A secret is sent over TLS alone: a target over anything else
/// that names one is refused before anything is dialed, as the client would refuse the request
/// ([`Failure::Insecure`](aethereal_http::Failure::Insecure)).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.git.remote_target")]
pub struct RemoteTarget {
    /// The server.
    pub peer: Peer,
    /// The repository's path on it.
    pub repo_path: Str,
    /// The secret each request is sent with, lent by the host's store in the scope of the server dialed: none sends
    /// requests as they are.
    pub auth: Option<SecretAuth>,
}

/// Fetch the commit a remote's ref names and its history, as the remote sends it, into the journal, and move a
/// [`Head<Commit>`](aethereal_bloomery_journal::Head) to it: asked of [`GitRemote`](super::GitRemote), and answered a
/// [`FetchedGit`].
///
/// Each Git commit becomes a Bloomery [`Commit`], each tree a [`Tree`], and each file a
/// [`Blob`](aethereal_bloomery_journal::Blob), as [`import_pack_history`](crate::git::pack::import_pack_history) writes
/// them: the blobs are staged first, and the trees, the commits, and the head's move appended as one batch.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.tree.git.fetch")]
pub struct FetchGit {
    /// The remote.
    pub remote: RemoteTarget,
    /// The ref to fetch, named in full, such as `refs/heads/main`, or `HEAD` for the one the remote's `HEAD` points
    /// to.
    pub reference: Str,
    /// How many commits of history to fetch, when the fetch is shallow: at least 1. None fetches the whole history.
    pub deepen: Option<u32>,
    /// The head of commits moved to the fetched commit.
    pub head: Symbol,
    /// What caused the fetch: the cause of the head's move.
    pub cause: Cause,
    /// The Git names known of commits the journal holds, as earlier syncs told them, the plain bytes of a
    /// [`GitNames`]: a Git commit named is taken as that commit, and not read into another. Of two
    /// commits one name is known of, the first is taken.
    pub names: Bytes,
    /// Which of the commits the remote sends are named.
    pub naming: Naming,
}

/// Which commits of a history a [`FetchGit`] reads and names.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.git.naming")]
pub enum Naming {
    /// Those past the commits named already: all of them, when none is.
    #[default]
    New,
    /// Those behind the commits named already too, as when only some of them are: each is read as it would be if none
    /// were named.
    Whole,
}

/// What became of a [`FetchGit`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.git.fetched")]
pub enum FetchedGit {
    /// The commit is in the journal, and the head points at it.
    Ok {
        /// The name Git gives the commit fetched.
        git_oid: GitOid,
        /// Its Bloomery commit.
        commit: Ref<Commit>,
        /// The journal's head once the batch moving the head was appended.
        journal_head: Seq,
        /// The Git name of each commit read, kept in the journal with them: none when every commit was known.
        names: Option<Ref<GitNames>>,
    },
    /// Why the fetch failed. Blobs staged before it failed may be kept, citing nothing; no head moved.
    Err(GitRemoteError),
}

/// Push the Bloomery commits reached from `tip` without passing `base` or one of `names` to a remote, and move the
/// remote's ref to the last: asked of [`GitRemote`](super::GitRemote), and answered a [`PushedGit`].
///
/// The commits, their trees, and their blobs are read from the journal and written as one pack, as
/// [`export_pack_range_with_options`](crate::git::pack::export_pack_range_with_options) writes them: each Git commit
/// names the Git commit of its Bloomery parent, the base's as `git_base_oid` and one behind the base as `names` has it,
/// and is recorded at `recorded_at_millis`. Unless the push is forced, the remote's ref must still name
/// `git_base_oid`, or not exist when there is no base, or nothing is sent.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.git.push")]
pub struct PushGit {
    /// The remote.
    pub remote: RemoteTarget,
    /// The remote's ref to move, named in full, such as `refs/heads/feature`.
    pub remote_ref: Str,
    /// The commit the remote already holds, whose history is not sent: none sends the whole of `tip`'s.
    pub base: Option<Ref<Commit>>,
    /// The commit the remote's ref is to name.
    pub tip: Ref<Commit>,
    /// The name Git gives `base`, given exactly when `base` is.
    pub git_base_oid: Option<GitOid>,
    /// The names Git gives commits behind `base` that the remote holds: a commit pushed whose parent is one of them names
    /// it, as a merge of what forked before the base does. One reached that is not here is sent. They are as many as the
    /// commits forked from, and not as the history is long.
    pub names: Vec<NamedCommit>,
    /// When each Git commit written is recorded, in milliseconds since the Unix epoch.
    pub recorded_at_millis: u64,
    /// Move the remote's ref whatever it names now.
    pub force: bool,
    /// How [`Node::Link`](crate::Node::Link) entries are handled when exporting the pack.
    pub link_policy: GitLinkPolicy,
    /// Optional explicit Git author and committer identity applied to every exported commit.
    pub identity_override: Option<GitIdentity>,
}

/// What became of a [`PushGit`].
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.tree.git.pushed")]
pub enum PushedGit {
    /// The remote's ref moved, or already named the tip, and nothing was sent.
    Ok {
        /// What the ref named before: [`GitOid::ZERO`] when it did not exist.
        old_oid: GitOid,
        /// What it names now: the name Git gives the tip.
        new_oid: GitOid,
        /// The Git name of each commit sent, the plain bytes of a [`GitNames`].
        names: Bytes,
    },
    /// Why the push failed. The remote's ref did not move.
    Err(GitRemoteError),
}
