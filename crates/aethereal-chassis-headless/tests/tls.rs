//! The TLS capability on the native host (ADR-0066), and a program's HTTPS effect over it (ADR-0064, ADR-0067):
//! `rustls` over `aws-lc-rs` dialing a loopback server of the test's own, a `rustls` server over a certificate authority
//! made for the run, which the client trusts beside the platform's roots. The server runs on the test's thread, its
//! socket's calls returning at once, pumped as the harness steps the host: nothing leaves the machine.

use aethereal_actor::{ActorRef, Answered};
use aethereal_chassis_headless::served::{
    Authority, Dates, Peering, ProtocolVersion, Roots, Server, Written, listening, request_head, run,
};
use aethereal_chassis_headless::waiting::{self, BUDGET};
use aethereal_chassis_headless::{Headless, SecretsBootSettings, TlsBootSettings};
use aethereal_data::{Str, bounded};
use aethereal_http::{
    Client, Connect, Connected, Failure, Fetch, Fetched, Finished, Follow, Http, HttpSettings, Method, Outgoing, Peer,
    Reply, SecretAuth, Switch, Unreached,
};
use aethereal_secrets::{SecretError, SecretName, Secrets};
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{EngineSettings, Host};
use aethereal_tcp::{Finish, Framing, HungUp, Tcp, Write, Writing, Wrote};
use aethereal_tls::{Connect as TlsConnect, Connected as TlsConnected, Tls, TlsDialed, TlsFailure, TlsSettings};
use rustls::crypto::SupportedKxGroup;
use rustls::{AlertDescription, Error as TlsError, NamedGroup, ServerConfig};
use std::net::TcpListener;
use std::sync::Arc;

mod follower;

use follower::{Follower, Order, Pace, WINDOW};

/// A host running `Tcp`, `Tls` trusting `roots` beside the platform's within `limits`, `Http` of `http`, and a
/// follower.
fn host(roots: &Roots, limits: TlsSettings, http: HttpSettings) -> Result<Harness<Headless>, Unheard> {
    let tls = TlsBootSettings { limits, extra_roots: Some(roots.path()) };
    let program = Headless::program()
        .with_engine(engine(&http))
        .root::<Tcp>()
        .root_with::<Tls>(tls)
        .root_with::<Http>(http)
        .root::<Follower>();

    Harness::of(program)
}

/// An engine whose reads hold the head of a response to a client of `http`.
fn engine(http: &HttpSettings) -> EngineSettings {
    EngineSettings { read_limit: http.most_read_bytes().try_into().unwrap_or(u32::MAX), ..EngineSettings::default() }
}

/// A request of `method` to `path`, with no header, and `body`.
fn outgoing(harness: &mut Harness<Headless>, method: Method, path: &str, body: &[u8]) -> Result<Outgoing, Unheard> {
    let body = harness.put(body.to_vec())?;

    Ok(Outgoing { method, path: Str::copy_str(path), query: Str::empty(), headers: Vec::new(), body })
}

/// An HTTPS client to `localhost` on `port`, and the test's server it reached over `config`, the handshake done.
fn https(
    harness: &mut Harness<Headless>,
    listener: &TcpListener,
    port: u16,
    config: Arc<ServerConfig>,
) -> Result<(ActorRef<Client>, Server), Unheard> {
    let http = harness.root::<Http>();
    let connecting = harness.ask(http, &Connect { peer: Peer::Tls { host: bounded!("localhost"), port } })?;
    let server = Server::shaken(harness, listener, config);
    let Answered::Yes(Connected::Open { client }) = harness.answer(connecting)? else {
        panic!("the client connects over TLS");
    };

    Ok((client, server))
}

/// What `client` answers a `GET` of `path` with, the server answering `response` once it has read the request's head;
/// and that head.
fn fetch(
    harness: &mut Harness<Headless>,
    server: &mut Server,
    client: ActorRef<Client>,
    path: &str,
    response: &[u8],
) -> Result<(String, Answered<Fetched>), Unheard> {
    let request = outgoing(harness, Method::Get, path, b"")?;
    let fetching = harness.ask(client, &Fetch::new(request))?;
    let head = request_head(harness, server);
    server.send(response);

    Ok((head, harness.answer(fetching)?))
}

#[test]
fn an_https_fetch_agrees_a_post_quantum_key_and_http_1_1_and_reads_its_response_whole() -> Result<(), Unheard> {
    // Catches a connector built over a provider or key exchanges that do not offer `X25519MLKEM768`, so the session's
    // key is only as strong as a classical exchange; one that offers no `http/1.1`, so a server that speaks several
    // protocols picks another; a session dialed without the host's name, so the server picks its certificate blind;
    // a request's `Host` that names the port when it is not the default; and a response's plaintext lost or cut short
    // between the records and the client.
    let authority = Authority::new("Aethereal Test Authority");
    let roots = Roots::of("fetch", &authority);
    let (listener, port) = listening();
    let mut harness = host(&roots, TlsSettings::default(), HttpSettings::default())?;
    let (client, mut server) = https(&mut harness, &listener, port, authority.serving("localhost", Dates::Current))?;

    let group = server.session.negotiated_key_exchange_group().map(SupportedKxGroup::name);
    assert_eq!(group, Some(NamedGroup::X25519MLKEM768), "the hybrid post-quantum exchange is agreed");
    assert_eq!(server.session.alpn_protocol(), Some(b"http/1.1".as_slice()));
    assert_eq!(server.session.server_name(), Some("localhost"), "the client names the host it dialed");
    let (head, fetched) = fetch(
        &mut harness,
        &mut server,
        client,
        "/hello",
        b"HTTP/1.1 200 OK\r\nContent-Length: 12\r\n\r\nhello, quiet",
    )?;

    assert!(head.starts_with(&format!("GET /hello HTTP/1.1\r\nhost: localhost:{port}\r\n")), "{head}");
    let Answered::Yes(Fetched::Whole(Reply { status, body, .. })) = fetched else {
        panic!("the response is read whole: {fetched:?}");
    };
    assert_eq!(status, 200);
    assert_eq!(harness.read(&body), Some(b"hello, quiet".as_slice()));

    Ok(())
}

#[test]
fn a_body_of_several_mebibytes_is_sent_and_answered_whole_over_https() -> Result<(), Unheard> {
    // Catches a request larger than a TLS connection holds unsent refused as `Full` though the connection holds
    // nothing, so the fetch fails however often it is tried; one whose ciphertext the TCP connection beneath refuses,
    // so the connection resets; and records of it lost or out of order.
    let authority = Authority::new("Aethereal Test Authority");
    let roots = Roots::of("several-mebibytes", &authority);
    let (listener, port) = listening();
    let mut harness = host(&roots, TlsSettings::default(), HttpSettings::default())?;
    let (client, mut server) = https(&mut harness, &listener, port, authority.serving("localhost", Dates::Current))?;
    let payload: Vec<u8> = (0..5 << 20_u32).map(|index| u8::try_from(index % 251).unwrap_or(0)).collect();

    let request = outgoing(&mut harness, Method::Post, "/push", &payload)?;
    let fetching = harness.ask(client, &Fetch::new(request))?;
    let head = request_head(&mut harness, &mut server);
    assert!(head.ends_with(&format!("content-length: {}\r\n\r\n", payload.len())), "{head}");
    run(&mut harness, &mut server, |_, server| server.plain.len() >= payload.len());
    assert!(server.plain == payload, "every byte is read, in order: {} of {}", server.plain.len(), payload.len());

    let mut response = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", payload.len()).into_bytes();
    response.extend_from_slice(&payload);
    let mut sent = 0;
    run(&mut harness, &mut server, |_, server| server.feed(&response, &mut sent) == Written::Took);
    let fetched = harness.answer(fetching)?;
    let Answered::Yes(Fetched::Whole(Reply { status: 200, body, .. })) = fetched else {
        panic!("the response is read whole: {fetched:?}");
    };
    assert!(harness.read(&body) == Some(payload.as_slice()), "every byte is answered, in order");

    Ok(())
}

#[test]
fn a_chunked_stream_over_https_arrives_as_it_is_sent_paced_by_its_reader_and_the_connection_is_kept()
-> Result<(), Unheard> {
    // Catches records opened only once a body is whole, so a stream of events delivers nothing until it ends; a TLS
    // connection that opens ciphertext while its reader has no credit, so a reader that falls behind does not hold the
    // server back and the body is held whole after all; bytes lost or reordered across records and parts; and a TLS
    // connection closed or dialed again between requests, so keep-alive is lost over TLS; and a chunk of ciphertext
    // that opens more plaintext than `rustls` holds unread refused, failing the connection.
    let authority = Authority::new("Aethereal Test Authority");
    let roots = Roots::of("stream", &authority);
    let (listener, port) = listening();
    // Half a 16 KiB TLS record and one-eighth of `limits.chunk_bytes`, so records still split across parts while
    // draining the 16 MiB backpressure body without tens of thousands of debug-mode steps.
    let http = HttpSettings { chunk_bytes: 8 * 1024, window: 1, ..HttpSettings::default() };
    // Chunks of ciphertext larger than the plaintext `rustls` holds unread, so a chunk is fed in one call however much
    // it opens.
    let limits = TlsSettings { chunk_bytes: 64 * 1024, ..TlsSettings::default() };
    let mut harness = host(&roots, limits, http)?;
    let (client, mut server) = https(&mut harness, &listener, port, authority.serving("localhost", Dates::Current))?;
    let (_, first) =
        fetch(&mut harness, &mut server, client, "/first", b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nfirst")?;
    assert!(matches!(first, Answered::Yes(Fetched::Whole(_))), "{first:?}");

    let request = outgoing(&mut harness, Method::Get, "/events", b"")?;
    let follower = harness.root::<Follower>();
    harness
        .tell(follower, &Order::Follow { client, follow: Follow::new(request, Switch::Stay), pace: Pace::Holding })?;
    let head = request_head(&mut harness, &mut server);
    assert!(head.starts_with("GET /events HTTP/1.1\r\n"), "{head}");
    server.send(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nb\r\ndata: one\n\n\r\n");
    let arrived = run(&mut harness, &mut server, |harness, _| {
        harness.state(follower).is_ok_and(|follower| follower.bytes() == b"data: one\n\n")
    });
    assert!(arrived, "the first event arrives before the stream ends");
    assert!(harness.state(follower)?.finished.is_empty(), "the stream runs on");

    // One chunk far larger than the sockets hold, in a pattern no record's or part's length divides, so a part lost or
    // read twice shows.
    let payload: Vec<u8> = (0..16 << 20_u32).map(|index| u8::try_from(index % 251).unwrap_or(0)).collect();
    let mut body = format!("{:x}\r\n", payload.len()).into_bytes();
    body.extend_from_slice(&payload);
    body.extend_from_slice(b"\r\n0\r\n\r\n");
    let mut sent = 0;
    // The engine runs all it can before each write, so a client that opened records without credit would have emptied
    // the sockets before the server is seen held back.
    waiting::until(BUDGET, || {
        harness.settle();
        let blocked = server.feed(&body, &mut sent) == Written::Blocked;
        let holding = harness.state(follower).map_or(0, |follower| follower.held.len());

        blocked && holding == usize::try_from(WINDOW).unwrap_or(usize::MAX)
    });
    assert_eq!(harness.state(follower)?.held.len(), usize::try_from(WINDOW).unwrap_or(usize::MAX));
    assert!(sent < body.len(), "the server is held back once the reader's credit is spent: it sent {sent} bytes");

    harness.tell(follower, &Order::Release)?;
    waiting::until(BUDGET, || {
        harness.settle();
        server.pump();
        server.feed(&body, &mut sent);

        harness.state(follower).is_ok_and(|follower| !follower.finished.is_empty())
    });
    let streamed = harness.state(follower)?;
    assert_eq!(streamed.finished, [Finished::Whole]);
    assert!(streamed.bytes() == [b"data: one\n\n".as_slice(), &payload].concat(), "every byte arrives, in order");

    let (head, again) =
        fetch(&mut harness, &mut server, client, "/again", b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nagain")?;
    assert!(head.starts_with("GET /again HTTP/1.1\r\n"), "the next request comes on the same session: {head}");
    let Answered::Yes(Fetched::Whole(Reply { body, .. })) = again else {
        panic!("the response is read whole: {again:?}");
    };
    assert_eq!(harness.read(&body), Some(b"again".as_slice()));

    Ok(())
}

/// Something wrong with the server's certificate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wrong {
    /// It is signed by an authority the client does not trust.
    Untrusted,
    /// It names another host than the one dialed.
    OtherName,
    /// It lapsed.
    Lapsed,
}

#[test]
fn a_certificate_untrusted_for_another_name_or_lapsed_is_refused() -> Result<(), Unheard> {
    // Catches a verifier that trusts whatever a server presents, that checks the chain but not the name dialed, or
    // not the dates; a refusal answered as some other failure, so the asker cannot tell a refused certificate from a
    // broken server; and an alert the session leaves not sent, so the server cannot tell why it was refused.
    for wrong in [Wrong::Untrusted, Wrong::OtherName, Wrong::Lapsed] {
        let trusted = Authority::new("Aethereal Test Authority");
        let config = match wrong {
            Wrong::Untrusted => Authority::new("Aethereal Stranger").serving("localhost", Dates::Current),
            Wrong::OtherName => trusted.serving("other.example", Dates::Current),
            Wrong::Lapsed => trusted.serving("localhost", Dates::Lapsed),
        };
        let roots = Roots::of(&format!("refused-{wrong:?}"), &trusted);
        let (listener, port) = listening();
        let mut harness = host(&roots, TlsSettings::default(), HttpSettings::default())?;
        let http = harness.root::<Http>();
        let connecting = harness.ask(http, &Connect { peer: Peer::Tls { host: bounded!("localhost"), port } })?;
        let mut server = Server::accept(&mut harness, &listener, config);
        run(&mut harness, &mut server, |_, server| !matches!(server.peering, Peering::Talking));
        let alert = match wrong {
            Wrong::Untrusted => AlertDescription::UnknownCA,
            Wrong::OtherName => AlertDescription::BadCertificate,
            Wrong::Lapsed => AlertDescription::CertificateExpired,
        };
        let told = matches!(&server.peering, Peering::Failed(TlsError::AlertReceived(sent)) if *sent == alert);
        assert!(told, "{wrong:?}: the client tells the server why, {alert:?}: {:?}", server.peering);

        let connected = harness.answer(connecting)?;
        assert_eq!(
            connected,
            Answered::Yes(Connected::Unreached(Unreached::Tls(TlsFailure::CertificateRejected))),
            "{wrong:?}"
        );
    }

    Ok(())
}

#[test]
fn a_server_that_never_answers_the_hello_fails_the_handshake_timed_out() -> Result<(), Unheard> {
    // Catches a handshake given no deadline on the native host, so a server that accepts and stays silent holds its
    // asker and a connection for good.
    let authority = Authority::new("Aethereal Test Authority");
    let roots = Roots::of("silent", &authority);
    // The kernel completes the dial into the listener's backlog; nothing ever reads it.
    let (_listener, port) = listening();
    let limits = TlsSettings { handshake_within_millis: 100, ..TlsSettings::default() };
    let mut harness = host(&roots, limits, HttpSettings::default())?;
    let http = harness.root::<Http>();

    let connecting = harness.ask(http, &Connect { peer: Peer::Tls { host: bounded!("localhost"), port } })?;

    let connected = harness.answer(connecting)?;
    assert_eq!(connected, Answered::Yes(Connected::Unreached(Unreached::Tls(TlsFailure::TimedOut))));

    Ok(())
}

/// A TLS connection to `localhost` on `port`, offering no application protocol and reading what arrives in chunks, read
/// by the follower; and the test's server it reached over `config`, the handshake done.
fn dialed(
    harness: &mut Harness<Headless>,
    listener: &TcpListener,
    port: u16,
    config: Arc<ServerConfig>,
) -> Result<(ActorRef<TlsDialed>, Server), Unheard> {
    let tls = harness.root::<Tls>();
    let connect = TlsConnect {
        host: bounded!("localhost"),
        port,
        alpn: Vec::new(),
        framing: Framing::Chunks { most_bytes: 1024 },
    };
    let connecting = harness.ask(tls, &connect)?;
    let server = Server::shaken(harness, listener, config);
    let Answered::Yes(TlsConnected::Open { connection, alpn, .. }) = harness.answer(connecting)? else {
        panic!("the connection opens");
    };
    assert_eq!(alpn, None, "offered none, the server picks none");
    let follower = harness.root::<Follower>();
    harness.tell(follower, &Order::Read { connection })?;

    Ok((connection, server))
}

/// How the server ends what it sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ending {
    /// It closes its TCP connection without `close_notify`, as an attacker cutting a response short would.
    Cut,
    /// It sends `close_notify`, and keeps its TCP connection open.
    Notified,
}

#[test]
fn a_peer_that_closes_without_close_notify_ends_the_read_reset_and_one_that_sends_it_ends_it_peer()
-> Result<(), Unheard> {
    // Catches a TCP connection's end without `close_notify` read as the peer's end, so a response cut short by an
    // attacker reads as whole; and `close_notify` not read as the end, so a reader waits on a stream that ended.
    for ending in [Ending::Cut, Ending::Notified] {
        let authority = Authority::new("Aethereal Test Authority");
        let roots = Roots::of(&format!("ending-{ending:?}"), &authority);
        let (listener, port) = listening();
        let mut harness = host(&roots, TlsSettings::default(), HttpSettings::default())?;
        let (_, mut server) = dialed(&mut harness, &listener, port, authority.serving("localhost", Dates::Current))?;
        let follower = harness.root::<Follower>();

        server.send(b"all that was sent");
        let ended = match ending {
            Ending::Cut => {
                drop(server);
                harness.wait_until(|harness| Ok((!harness.state(follower)?.ended.is_empty()).then_some(())))?;
                harness.state(follower)?
            }
            Ending::Notified => {
                server.notify();
                run(&mut harness, &mut server, |harness, _| {
                    harness.state(follower).is_ok_and(|follower| !follower.ended.is_empty())
                });
                harness.state(follower)?
            }
        };

        assert_eq!(ended.bytes(), b"all that was sent", "{ending:?}: what came before the end is read");
        let how = match ending {
            Ending::Cut => HungUp::Reset,
            Ending::Notified => HungUp::Peer,
        };
        assert_eq!(ended.ended, [how], "{ending:?}");
    }

    Ok(())
}

#[test]
fn a_finished_connection_sends_close_notify_and_ends_its_write_half_and_reads_the_reply() -> Result<(), Unheard> {
    // Catches a finish that drops `close_notify`, so the server reads the end as a truncation; one that does not end
    // the TCP connection's write half, so a server waiting for the end never answers; and one that hangs the whole
    // connection up, so the reply sent after the end is never read.
    let authority = Authority::new("Aethereal Test Authority");
    let roots = Roots::of("finish", &authority);
    let (listener, port) = listening();
    let mut harness = host(&roots, TlsSettings::default(), HttpSettings::default())?;
    let (connection, mut server) =
        dialed(&mut harness, &listener, port, authority.serving("localhost", Dates::Current))?;
    let follower = harness.root::<Follower>();

    let parts = vec![harness.put(b"asked".to_vec())?];
    let wrote = harness.ask(connection.protocol::<Writing>(), &Write { parts })?;
    assert_eq!(harness.answer(wrote)?, Answered::Yes(Wrote::Sent));
    harness.tell(connection.protocol::<Writing>(), &Finish)?;
    let ended = run(&mut harness, &mut server, |_, server| matches!(server.peering, Peering::Ended));
    assert!(ended, "the server reads `close_notify`, then the end: {:?}", server.peering);
    assert_eq!(server.plain, b"asked", "what was written before the finish arrives whole");

    server.send(b"answered");
    server.notify();
    run(&mut harness, &mut server, |harness, _| {
        harness.state(follower).is_ok_and(|follower| !follower.ended.is_empty())
    });
    let follower = harness.state(follower)?;
    assert_eq!(follower.bytes(), b"answered", "the reply after the end is read");
    assert_eq!(follower.ended, [HungUp::Peer]);

    Ok(())
}

#[test]
fn without_tls_an_https_connect_is_unavailable_and_plain_http_still_connects() -> Result<(), Unheard> {
    // Catches an HTTP root that dials TCP for a TLS peer when the program has no `Tls`, so a request meant to be
    // encrypted goes out in the clear; and one that refuses plain peers too.
    let (_listener, port) = listening();
    let http = HttpSettings::default();
    let program = Headless::program().with_engine(engine(&http)).root::<Tcp>().root_with::<Http>(http);
    let mut harness = Harness::of(program)?;
    let http = harness.root::<Http>();

    let secure = harness.ask(http, &Connect { peer: Peer::Tls { host: bounded!("localhost"), port } })?;
    assert_eq!(harness.answer(secure)?, Answered::Yes(Connected::Unavailable));
    let plain = harness.ask(http, &Connect { peer: Peer::Tcp { host: bounded!("127.0.0.1"), port } })?;
    assert!(matches!(harness.answer(plain)?, Answered::Yes(Connected::Open { .. })), "plain HTTP connects");

    Ok(())
}

/// The secret the server at the loopback port is reached with.
const LOOPBACK_SECRET: &[u8] = b"sk-loopback-0123456789";

/// The secret `text` names.
fn named(text: &str) -> SecretName {
    let Ok(name) = SecretName::new(text) else {
        panic!("the name conforms");
    };

    name
}

#[test]
fn an_https_fetch_sends_its_secret_over_tls_1_3_scrubs_it_from_the_reply_and_none_out_of_its_scope()
-> Result<(), Unheard> {
    // Catches a secret the native store lends that never reaches the header over a real TLS session, or reaches it
    // over a session older than TLS 1.3; a server's error that echoes the key handed back unscrubbed; a scope named
    // otherwise than the store's policy names the loopback server, `https:localhost:<port>`, so no secret is ever
    // lent; and a secret scoped to another host sent to this one, or the refused request half written.
    let authority = Authority::new("Aethereal Test Authority");
    let roots = Roots::of("secret", &authority);
    let (listener, port) = listening();
    let secrets = SecretsBootSettings {
        external: vec![
            roots.external("local/api-key", LOOPBACK_SECRET, format!("https:localhost:{port}")),
            roots.external("anthropic/api-key", b"sk-ant-elsewhere-0123", String::from("https:api.anthropic.com")),
        ],
        ..SecretsBootSettings::default()
    };
    let http = HttpSettings::default();
    let tls = TlsBootSettings { limits: TlsSettings::default(), extra_roots: Some(roots.path()) };
    let program = Headless::program()
        .with_engine(engine(&http))
        .root::<Tcp>()
        .root_with::<Tls>(tls)
        .root_with::<Http>(http)
        .root_with::<Secrets>(secrets);
    let mut harness = Harness::of(program)?;
    let (client, mut server) = https(&mut harness, &listener, port, authority.serving("localhost", Dates::Current))?;
    assert_eq!(server.session.protocol_version(), Some(ProtocolVersion::TLSv1_3));

    let request = outgoing(&mut harness, Method::Get, "/v1/messages", b"")?;
    let fetching = harness.ask(client, &Fetch::authenticated(request, SecretAuth::bearer(named("local/api-key"))))?;
    let head = request_head(&mut harness, &mut server);
    assert!(head.ends_with("\r\nauthorization: Bearer sk-loopback-0123456789\r\n\r\n"), "{head}");
    let echoed = b"{\"error\":\"invalid x-api-key: sk-loopback-0123456789\"}";
    let mut response = format!("HTTP/1.1 401 Unauthorized\r\nContent-Length: {}\r\n\r\n", echoed.len()).into_bytes();
    response.extend_from_slice(echoed);
    server.send(&response);
    let Answered::Yes(Fetched::Whole(Reply { status, body, .. })) = harness.answer(fetching)? else {
        panic!("the response is read whole");
    };
    assert_eq!(status, 401);
    assert_eq!(harness.read(&body), Some(b"{\"error\":\"invalid x-api-key: [REDACTED]\"}".as_slice()));

    let request = outgoing(&mut harness, Method::Get, "/v1/messages", b"")?;
    let auth = SecretAuth::header(named("anthropic/api-key"), bounded!("x-api-key"));
    let denied = harness.ask(client, &Fetch::authenticated(request, auth))?;
    let denied = harness.answer(denied)?;
    assert!(matches!(denied, Answered::Yes(Fetched::Failed(Failure::Auth(SecretError::ScopeDenied)))), "{denied:?}");
    let (head, plain) = fetch(&mut harness, &mut server, client, "/plain", b"HTTP/1.1 204 No Content\r\n\r\n")?;
    assert!(head.starts_with("GET /plain HTTP/1.1\r\n"), "only the next request was written: {head}");
    assert!(!head.contains("x-api-key"), "{head}");
    assert!(matches!(plain, Answered::Yes(Fetched::Whole(Reply { status: 204, .. }))), "{plain:?}");

    Ok(())
}
