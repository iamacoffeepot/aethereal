//! Why a fetch or push failed (ADR-0068, §5).

use crate::MemoryError;
use crate::git::GitOid;
use crate::git::pack::{PackError, PackFormatError};
use crate::git::wire::WireError;
use aethereal_bloomery_journal::{Appended, Staged};
use aethereal_data::{Digest, Plain, Str, text};
use aethereal_http::{Failure, Unreached};
use core::error::Error;
use core::fmt;

/// Why a [`FetchGit`](super::FetchGit) or [`PushGit`](super::PushGit) failed (ADR-0068, §5).
///
/// What the wire and pack codecs refuse is carried as the text their own errors write, as those errors count bytes in
/// `usize`, which does not cross mail.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.git.error")]
pub enum GitRemoteError {
    /// The repository's path does not start with `/`, ends with one, or holds a query, a fragment, whitespace, or a
    /// control byte.
    InvalidRepoPath {
        /// The path.
        repo_path: Str,
    },
    /// The ref is empty, or holds whitespace or a control byte.
    InvalidRef {
        /// The ref.
        reference: Str,
    },
    /// A shallow fetch asked for no commit of history.
    ZeroDepth,
    /// A push was given a base without its Git name, or a Git name without a base.
    BaseMismatch,
    /// The HTTP capability opened no client: the server was not reached, as this says.
    Unreached(Unreached),
    /// The HTTP capability opened no client: it holds its most, or serves no TLS, or did not answer.
    Unavailable,
    /// A request was answered with no response, as the client says. [`Failure::Insecure`] is a secret named for a
    /// remote not over TLS, refused before anything was dialed.
    Http(Failure),
    /// The client ended before it answered a request.
    Unanswered,
    /// The remote answered a request with a status other than `200`: `401` and `403` when it refused the secret.
    Status {
        /// The status.
        status: u16,
    },
    /// The remote answered with a content type other than the service's: it does not speak Smart HTTP.
    NotSmart {
        /// The content type it answered with.
        content_type: Str,
    },
    /// The remote does not advertise a capability the request needs.
    Unsupported {
        /// The capability.
        capability: Str,
    },
    /// The remote's answer is not the protocol's.
    Wire {
        /// Why, as the codec says.
        detail: Str,
    },
    /// The remote sent an error, `ERR` or on side band 3, instead of its answer.
    Remote {
        /// The remote's message.
        message: Str,
    },
    /// The remote's pack does not read within the limits.
    Pack {
        /// Why, as the codec says.
        detail: Str,
    },
    /// The remote's objects could not be written as Bloomery trees and commits, or the journal's as a pack.
    Convert {
        /// Why, as the bridge says.
        detail: Str,
    },
    /// The remote advertises no such ref.
    RefNotFound {
        /// The ref asked for.
        reference: Str,
    },
    /// The push was not forced, and the remote's ref names other than the base.
    NonFastForward {
        /// The ref.
        remote_ref: Str,
        /// What it was to name: the base's Git name, or [`GitOid::ZERO`] for a ref that was not to exist.
        expected: GitOid,
        /// What it names.
        actual: GitOid,
    },
    /// The remote could not unpack the pushed pack, and moved no ref.
    UnpackFailed {
        /// Why, as the remote says.
        reason: Str,
    },
    /// The remote did not move the ref, as it says.
    Rejected {
        /// The ref.
        remote_ref: Str,
        /// Why, as the remote says.
        reason: Str,
    },
    /// The remote's report names no status for the ref.
    Unreported {
        /// The ref.
        remote_ref: Str,
    },
    /// The journal keeps no artifact the push reads.
    ArtifactMissing {
        /// Its digest.
        digest: Digest,
    },
    /// The journal could not read an artifact the push reads, or keeps it as another kind or in bytes that do not
    /// read.
    ArtifactUnreadable {
        /// Its digest.
        digest: Digest,
    },
    /// The journal did not keep a blob the fetch staged, as it answered, or kept it under another reference.
    Stage(Staged),
    /// The journal did not append the fetch's batch, as it answered: [`Appended::HeadMoved`] once every retry is
    /// spent.
    Append(Appended),
    /// The journal did not answer.
    JournalUnanswered,
    /// The engine had no room for the bytes of a request or a blob.
    NoRoom,
    /// The remote could not stand up a run to serve the request.
    Unspawned,
    /// The run serving the request ended before it answered.
    RunEnded,
}

impl GitRemoteError {
    /// Why the remote's answer did not read: the remote's own error, or the codec's.
    pub(super) fn wire(error: &WireError) -> Self {
        match error {
            WireError::RemoteError(message) => Self::Remote { message: message.clone() },
            _ => Self::Wire { detail: text!("{error}") },
        }
    }

    /// Why the remote's pack did not read.
    pub(super) fn pack(error: &PackFormatError) -> Self {
        Self::Pack { detail: text!("{error}") }
    }

    /// Why objects could not be converted between Git and Bloomery.
    pub(super) fn convert(error: &PackError<MemoryError>) -> Self {
        Self::Convert { detail: text!("{error}") }
    }
}

impl fmt::Display for GitRemoteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRepoPath { repo_path } => write!(f, "the repository path {repo_path:?} is refused"),
            Self::InvalidRef { reference } => write!(f, "the ref {reference:?} is refused"),
            Self::ZeroDepth => f.write_str("a shallow fetch asks for no commit"),
            Self::BaseMismatch => f.write_str("a push's base and its Git name must be given together"),
            Self::Unreached(why) => write!(f, "the remote was not reached: {why:?}"),
            Self::Unavailable => f.write_str("the HTTP capability opened no client"),
            Self::Http(failure) => write!(f, "the request failed: {failure:?}"),
            Self::Unanswered => f.write_str("the client ended before it answered"),
            Self::Status { status } => write!(f, "the remote answered status {status}"),
            Self::NotSmart { content_type } => write!(f, "the remote answered {content_type:?}, not Smart HTTP"),
            Self::Unsupported { capability } => write!(f, "the remote does not advertise {capability}"),
            Self::Wire { detail } => write!(f, "the remote's answer does not read: {detail}"),
            Self::Remote { message } => write!(f, "the remote failed: {message}"),
            Self::Pack { detail } => write!(f, "the remote's pack does not read: {detail}"),
            Self::Convert { detail } => write!(f, "the objects could not be converted: {detail}"),
            Self::RefNotFound { reference } => write!(f, "the remote advertises no ref {reference}"),
            Self::NonFastForward { remote_ref, expected, actual } => {
                write!(f, "the remote's {remote_ref} names {actual}, not {expected}")
            }
            Self::UnpackFailed { reason } => write!(f, "the remote could not unpack the pack: {reason}"),
            Self::Rejected { remote_ref, reason } => write!(f, "the remote did not move {remote_ref}: {reason}"),
            Self::Unreported { remote_ref } => write!(f, "the remote reported nothing of {remote_ref}"),
            Self::ArtifactMissing { digest } => write!(f, "the journal keeps no artifact {digest}"),
            Self::ArtifactUnreadable { digest } => write!(f, "the artifact {digest} could not be read"),
            Self::Stage(staged) => write!(f, "the journal did not stage a blob: {staged:?}"),
            Self::Append(appended) => write!(f, "the journal did not append: {appended:?}"),
            Self::JournalUnanswered => f.write_str("the journal did not answer"),
            Self::NoRoom => f.write_str("the engine had no room for the bytes"),
            Self::Unspawned => f.write_str("no run could be stood up to serve the request"),
            Self::RunEnded => f.write_str("the run ended before it answered"),
        }
    }
}

impl Error for GitRemoteError {}
