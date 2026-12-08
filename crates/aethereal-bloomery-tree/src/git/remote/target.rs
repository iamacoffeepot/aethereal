//! A remote checked before anything is dialed, the Smart HTTP requests made of it, and what its answers are checked
//! for (ADR-0068, §5).

use super::{GitRemoteError, RemoteTarget};
use crate::git::wire::{Service, check_ref_name};
use aethereal_actor::{ActorRef, Answered, Bytes};
use aethereal_data::{Str, text};
use aethereal_http::{Client, Connected, Failure, Fetch, Fetched, Header, HeaderName, Method, Outgoing, Peer, Reply};
use alloc::vec::Vec;

/// The header naming a body's content type, as a client writes and reads it, lowercased.
const CONTENT_TYPE: HeaderName = HeaderName::from_static("content-type");
/// The header naming the content type a request accepts.
const ACCEPT: HeaderName = HeaderName::from_static("accept");
/// The only status a Smart HTTP service answers a request it served with.
const OK_STATUS: u16 = 200;

impl RemoteTarget {
    /// Refuses a repository path the service's paths cannot be written after, and a secret named for a server not over
    /// TLS, which the client would refuse to send: so neither is dialed for.
    pub(super) fn check(&self) -> Result<(), GitRemoteError> {
        let path = self.repo_path.as_str();
        let unclean = |byte: &u8| matches!(byte, b'?' | b'#') || byte.is_ascii_whitespace() || byte.is_ascii_control();
        let is_rooted = path.starts_with('/') && !path.ends_with('/');
        if !is_rooted || path.as_bytes().iter().any(unclean) {
            return Err(GitRemoteError::InvalidRepoPath { repo_path: self.repo_path.clone() });
        }

        let is_tls = matches!(self.peer, Peer::Tls { .. });
        if self.auth.is_some() && !is_tls {
            return Err(GitRemoteError::Http(Failure::Insecure));
        }

        Ok(())
    }

    /// `GET <repo_path>/info/refs?service=<service>`: the remote's refs and capabilities, its body `body`, empty.
    pub(super) fn advertisement(&self, service: Service, body: Bytes) -> Fetch {
        let request = Outgoing {
            method: Method::Get,
            path: text!("{}/info/refs", self.repo_path),
            query: text!("service={}", service.as_str()),
            headers: Vec::from([Header::new(ACCEPT, Str::from_static(service.advertisement_content_type()))]),
            body,
        };

        self.fetch(request)
    }

    /// `POST <repo_path>/<service>` of the request `body`.
    pub(super) fn service(&self, service: Service, body: Bytes) -> Fetch {
        let request = Outgoing {
            method: Method::Post,
            path: text!("{}/{}", self.repo_path, service.as_str()),
            query: Str::empty(),
            headers: Vec::from([
                Header::new(CONTENT_TYPE, Str::from_static(service.request_content_type())),
                Header::new(ACCEPT, Str::from_static(service.result_content_type())),
            ]),
            body,
        };

        self.fetch(request)
    }

    /// A fetch of `request`, sent with the target's secret when it names one.
    fn fetch(&self, request: Outgoing) -> Fetch {
        Fetch { request, auth: self.auth.clone() }
    }
}

/// Refuses a ref that would break the line Git writes it in.
pub(super) fn check_ref(reference: &Str) -> Result<(), GitRemoteError> {
    check_ref_name(reference).map_err(|_| GitRemoteError::InvalidRef { reference: reference.clone() })
}

/// The client `Http` connected, or why it connected none.
pub(super) fn client_of(answered: Answered<Connected>) -> Result<ActorRef<Client>, GitRemoteError> {
    match answered {
        Answered::Yes(Connected::Open { client }) => Ok(client),
        Answered::Yes(Connected::Unreached(why)) => Err(GitRemoteError::Unreached(why)),
        Answered::Yes(Connected::Full | Connected::Unavailable) | Answered::No(_) => Err(GitRemoteError::Unavailable),
    }
}

/// The response a client fetched, or why there is none.
pub(super) fn reply_of(answered: Answered<Fetched>) -> Result<Reply, GitRemoteError> {
    match answered {
        Answered::Yes(Fetched::Whole(reply)) => Ok(reply),
        Answered::Yes(Fetched::Failed(failure)) => Err(GitRemoteError::Http(failure)),
        Answered::No(_) => Err(GitRemoteError::Unanswered),
    }
}

/// Refuses a response that is not a Smart HTTP service's answer of `content_type`: one of another status, or of
/// another content type, as a server that serves the repository as plain files answers.
pub(super) fn check_reply(reply: &Reply, content_type: &str) -> Result<(), GitRemoteError> {
    if reply.status != OK_STATUS {
        return Err(GitRemoteError::Status { status: reply.status });
    }

    let answered = reply.headers.iter().find(|header| header.name == CONTENT_TYPE).map(|header| &header.value);
    let media_type = answered.map_or("", |value| value.as_str().split(';').next().unwrap_or_default().trim());
    if media_type != content_type {
        return Err(GitRemoteError::NotSmart { content_type: answered.cloned().unwrap_or_else(Str::empty) });
    }

    Ok(())
}
