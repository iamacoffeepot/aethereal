//! The HTTP capability (ADR-0035): the pieces a program serves HTTP/1.1 from, on the TCP capability, and one root,
//! [`Http`], the client.
//!
//! A program serves a port with a [`stack`](mod@stack) of its own: an actor that listens through `Tcp` itself, reads
//! and writes every connection, and passes each request through its layers to its handler, or to a [`Router`] that
//! picks the handler by method and path. [`stack!`](macro@stack) writes the handlers it forwards to its `Serving`,
//! and [`stack::origin`] says whether a request's `Origin` is one a server on the loopback takes.
//!
//! An actor asks the root to [`Connect`] to a server, over TCP, over TLS, or to a Unix socket, and is answered with a
//! [`Client`] beneath the root, on one connection. Asked a [`Fetch`], the client writes the request and answers with the response
//! whole; opened a [`Receiving`] stream, it streams the response as it arrives, paced by its asker's credit, or hands
//! over the connection once it switches protocols. Every limit on a response is checked before it goes further. A
//! request over TLS may be sent with a secret the host's store lends for it alone, named by a [`SecretAuth`], and its
//! response is scrubbed of the secret before it goes further (ADR-0067).
//!
//! The root needs nothing of its host but `Tcp`, so it is bootstrapped for every host. It finds `Tls` at its path for
//! a connect over TLS, and answers `Unavailable` in a program that has none, so it holds no cryptography of its own.
//! Its settings, the section `http`, are its config.
//!
//! What the stack and the client share of HTTP/1.1, the reading of heads and bodies and the methods, headers, and
//! statuses, is in one module of its own. A handler that runs a CGI program reads what it writes before its body with
//! [`cgi`], which parses it the same way.

pub mod cgi;
mod client;
#[cfg(feature = "fuzz")]
pub mod fuzz;
mod http1;
mod request_head;
mod router;
pub mod stack;

/// Base64, as `Basic` credentials are written in, kept in `aethereal-data` where every crate shares it.
pub use aethereal_data::base64;
pub use client::{
    Client, ClientConfig, ClientLimits, Connect, Connected, Failure, Fetch, Fetched, Finished, Follow, HOST_NAME_BYTES,
    HostName, Http, HttpConnecting, HttpSettings, Limit, Outgoing, PROTOCOL_NAME_BYTES, Peer, ProtocolName, Reaching,
    ReachingTls, ReachingUnix, Received, Receiving, Reply, ReplyHead, Requesting, SecretAuth, Switch, Unreached,
    Unwritable,
};
pub use http1::fit::{BlobBytesTooLow, ReadLimitTooLow};
pub use http1::{HEADER_NAME_BYTES, Header, HeaderName, Method, Status};
pub use router::{Captures, ROUTE_PATTERN_BYTES, Route, RoutePattern, Router, Routes, Unroutable};
