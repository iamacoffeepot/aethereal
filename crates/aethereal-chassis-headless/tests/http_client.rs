//! The HTTP capability's client on the native host (ADR-0035): asking a stack over loopback TCP, and peers on Unix
//! sockets that write canned bytes.
#![cfg(unix)]
#![allow(clippy::disallowed_methods, reason = "a test lays out and reads back its files, outside the engine")]

use aethereal_actor::{
    ActorRef, Answered, Fault, Held, Later, Number, Part, ProtocolRef, Streams, Turn, Unanswered, actor,
};
use aethereal_chassis_headless::Headless;
use aethereal_chassis_headless::scratch::Scratch;
use aethereal_chassis_headless::waiting::{self, BUDGET};
use aethereal_data::{Bound, Plain, Str, bounded, text};
use aethereal_http::stack::{FromStack, Gathered, Request, Response, StackSettings};
use aethereal_http::{
    BlobBytesTooLow, Client, Connect, Connected, Failure, Fetch, Fetched, Finished, Follow, Header, Http, HttpSettings,
    Limit, Method, Outgoing, Peer, ReadLimitTooLow, Received, Receiving, Reply, SecretAuth, Status, Switch,
};
use aethereal_secrets::SecretName;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Host, Unbuilt};
use aethereal_tcp::{HungUp, SocketAddress, SocketPath, Tcp, Write, Writing, Wrote};
use std::io::{ErrorKind, Read as _, Write as _};
use std::net::TcpListener;
use std::num::NonZeroU32;
use std::os::unix::net::{UnixListener, UnixStream};

mod stacks;

use stacks::{bound, stack};

/// How many parts a follower's stream is kept ahead of it: the head and one part of the body.
const WINDOW: u32 = 2;

/// How a follower takes the parts of the stream it reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Pace {
    /// It holds back the credit of each part it takes: a reader that has fallen behind.
    Holding,
    /// It grants the credit of each part as it takes it.
    Taking,
}

/// What the test tells a follower.
#[derive(Bound)]
#[kind(name = "aether.test.http.order")]
#[allow(
    clippy::large_enum_variant,
    reason = "a test's order is mail, sent a few times a test, and holds the request it streams \
              inline as mail carries it"
)]
enum Order {
    /// Open a stream of `follow` on `client`, taking its parts at `pace`.
    Follow { client: ActorRef<Client>, follow: Follow, pace: Pace },
    /// Grant the credit held back, and take every later part as it comes.
    Release,
}

/// A part a follower took.
#[derive(Debug, Bound)]
enum Heard {
    /// The response's head, of this status.
    Head(u16),
    /// The response's head, of this status, and the connection switched, written through `writing`.
    Switched { status: u16, writing: ProtocolRef<Writing> },
    /// Bytes of the body, or of the switched connection.
    Bytes(Vec<u8>),
}

/// What a follower's begin is given: nothing.
#[derive(Plain)]
#[kind(name = "aether.test.http.unset")]
struct Unset;

/// A root that streams the responses the test has it follow, and keeps what they carry: a stream is opened and its
/// parts taken only by [`Streams`], which only an actor holds.
#[derive(Bound)]
#[kind(name = "aether.test.http.follower")]
struct Follower {
    receiving: Streams<Receiving, ()>,
    pace: Pace,
    /// The stream of each part whose credit it holds back.
    held: Vec<Number>,
    heard: Vec<Heard>,
    finished: Vec<Finished>,
}

#[actor]
impl Follower {
    fn begin(_: Unset) -> Result<Self, Fault> {
        let Some(window) = NonZeroU32::new(WINDOW) else {
            return Err(Fault::new(&Unset)?);
        };

        Ok(Self {
            receiving: Streams::new(window),
            pace: Pace::Taking,
            held: Vec::new(),
            heard: Vec::new(),
            finished: Vec::new(),
        })
    }

    #[tell]
    fn order(&mut self, order: Order, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match order {
            Order::Follow { client, follow, pace } => {
                self.pace = pace;
                self.receiving.open(turn, client.protocol(), follow, ())?;
            }
            Order::Release => {
                self.pace = Pace::Taking;
                for number in self.held.drain(..) {
                    self.receiving.grant(turn, number, NonZeroU32::MIN)?;
                }
            }
        }

        Ok(())
    }

    #[tell]
    fn receiving(&mut self, part: Part<Receiving>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let taken = match self.pace {
            Pace::Holding => self.receiving.part_held(turn, part),
            Pace::Taking => self.receiving.part(turn, part)?,
        };
        let Some(taken) = taken else {
            return Ok(());
        };
        if self.pace == Pace::Holding {
            self.held.push(taken.number);
        }
        let heard = match taken.value {
            Received::Head(head) => Heard::Head(head.status),
            Received::Switched { head, writing } => Heard::Switched { status: head.status, writing },
            Received::Bytes(bytes) => Heard::Bytes(turn.read(&bytes).to_vec()),
        };
        self.heard.push(heard);

        Ok(())
    }

    #[answer]
    fn finished(
        &mut self,
        (answered, number): (Answered<Finished>, Number),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.receiving.answered(turn, &answered, number)?;
        if let Answered::Yes(finished) = answered {
            self.finished.push(finished);
        }

        Ok(())
    }
}

impl Bootstrap<Headless> for Follower {
    const SECTION: &'static str = "follower";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, Headless, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), Unset)?;

        Ok(())
    }
}

impl Heard {
    /// How many bytes of a body or a connection it carries.
    const fn length(&self) -> usize {
        match self {
            Self::Bytes(bytes) => bytes.len(),
            Self::Head(_) | Self::Switched { .. } => 0,
        }
    }
}

impl Follower {
    /// Every byte it has heard, of a body or a switched connection, in order.
    fn bytes(&self) -> Vec<u8> {
        let parts = self.heard.iter().filter_map(|heard| match heard {
            Heard::Bytes(bytes) => Some(bytes.as_slice()),
            Heard::Head(_) | Heard::Switched { .. } => None,
        });

        parts.flatten().copied().collect()
    }
}

/// The most bytes of a request's body [`Echo`] gathers.
const MOST_ECHOED_BYTES: u32 = 8 << 20;

/// [`Echo`]'s settings: none.
#[derive(Debug, Default, Plain)]
#[kind(name = "aether.test.http_client.echo_settings")]
#[settings]
struct EchoSettings {}

/// A handler that gathers each request's body and answers it `200` with the body and `x-echo: yes`: it keeps what it
/// saw of each request.
#[derive(Bound, Bootstrap)]
#[kind(name = "aether.test.http_client.echo")]
struct Echo {
    asked: Vec<Asked>,
}

/// What [`Echo`] saw of a request: the `Host` it named, empty for none, and where it came from.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
struct Asked {
    host: String,
    peer: SocketAddress,
}

/// What [`Echo`] keeps while its request's body is gathered: the request, held.
#[derive(Bound)]
#[kind(name = "aether.test.http_client.echoing")]
struct Echoing {
    held: Held<Response>,
}

#[actor]
impl Echo {
    fn begin(_: EchoSettings) -> Result<Self, Fault> {
        Ok(Self { asked: Vec::new() })
    }

    #[request]
    fn request(
        &mut self,
        request: Request<(), ()>,
        turn: &mut Turn<'_, Self, FromStack>,
    ) -> Result<Later<Response>, Fault> {
        let host = String::from(request.header("host").unwrap_or_default());
        self.asked.push(Asked { host, peer: request.peer });
        let (held, later) = turn.hold();
        turn.to(request.body.gatherer).ask(&request.body.whole(MOST_ECHOED_BYTES), &Echoing { held })?;

        Ok(later)
    }

    #[answer]
    fn gathered(
        &mut self,
        (gathered, Echoing { held }): (Answered<Gathered>, Echoing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let response = match gathered {
            Answered::Yes(Gathered::Whole(body)) => {
                let mut echoed = Response::new(Status::Ok, text!("text/plain"), body);
                echoed.headers.push(Header::new(bounded!("x-echo"), text!("yes")));
                echoed
            }
            Answered::Yes(_) | Answered::No(_) => Response::empty(Status::BadRequest),
        };

        Ok(turn.answer(held, &response)?)
    }
}

stack!(EchoStack, "aether.test.http_client.echo_stack", "echo_stack", (Echo,), [], depends(Echo));

/// A host running `settings`, with `Tcp`, `Http`, and a follower.
fn host(settings: HttpSettings) -> Result<Harness<Headless>, Unheard> {
    let engine = EngineSettings {
        read_limit: settings.most_read_bytes().try_into().unwrap_or(u32::MAX),
        ..EngineSettings::default()
    };
    let program = Headless::program().with_engine(engine).root::<Tcp>().root_with::<Http>(settings).root::<Follower>();

    Harness::of(program)
}

/// What the root answers a connect to `peer`.
fn connect(harness: &mut Harness<Headless>, peer: Peer) -> Result<ActorRef<Client>, Unheard> {
    let http = harness.root::<Http>();
    let connecting = harness.ask(http, &Connect { peer })?;
    let Answered::Yes(Connected::Open { client }) = harness.answer(connecting)? else {
        panic!("the client connects");
    };

    Ok(client)
}

/// A request of `method` to `path`, with no header or body.
fn outgoing(harness: &mut Harness<Headless>, method: Method, path: &str, body: &[u8]) -> Result<Outgoing, Unheard> {
    let body = harness.put(body.to_vec())?;

    Ok(Outgoing { method, path: Str::copy_str(path), query: Str::empty(), headers: Vec::new(), body })
}

/// What `client` answers `request` with, whole.
fn fetched(
    harness: &mut Harness<Headless>,
    client: ActorRef<Client>,
    request: Outgoing,
) -> Result<Answered<Fetched>, Unheard> {
    let fetching = harness.ask(client, &Fetch::new(request))?;

    harness.answer(fetching)
}

/// A directory for a test's socket, named for the test, removed when dropped.
struct Sockets(Scratch);

impl Sockets {
    fn new(test: &str) -> Self {
        Self(Scratch::new(test))
    }

    /// A listener on the directory's socket, and its path as a peer is named.
    fn listen(&self) -> (UnixListener, Peer) {
        let file = self.0.path("api.sock");
        let Ok(listener) = UnixListener::bind(&file) else {
            panic!("the test binds its socket");
        };
        let Ok(path) = SocketPath::new(&file.display().to_string()) else {
            panic!("the test's socket path is absolute and fits a socket's address");
        };

        (listener, Peer::Unix { path })
    }
}

/// The peer a client dialed, taken from the test's listener, its reads and writes returning at once.
fn peer(listener: &UnixListener) -> UnixStream {
    let Ok((peer, _)) = listener.accept() else {
        panic!("the listener accepts the dial");
    };
    assert!(peer.set_nonblocking(true).is_ok(), "the peer's calls return at once");

    peer
}

/// The head of the request the peer reads, the harness stepping the host until it has all come.
fn request_head(harness: &mut Harness<Headless>, peer: &mut UnixStream) -> String {
    let mut read = Vec::new();
    let mut chunk = [0; 1024];
    waiting::until(BUDGET, || {
        harness.step();
        if let Ok(count) = peer.read(&mut chunk) {
            read.extend_from_slice(&chunk[..count]);
        }

        read.ends_with(b"\r\n\r\n")
    });
    assert!(read.ends_with(b"\r\n\r\n"), "the request's head came: {}", String::from_utf8_lossy(&read));

    String::from_utf8_lossy(&read).into_owned()
}

/// Writes `bytes` to the peer, whose socket holds far more than any test writes this way.
fn send(peer: &mut UnixStream, bytes: &[u8]) {
    assert!(peer.write_all(bytes).is_ok(), "the peer writes");
}

/// The follower's state once `done` holds of it, the harness stepping the host until it does or the wait is spent.
fn heard(harness: &mut Harness<Headless>, mut done: impl FnMut(&Follower) -> bool) -> Result<&Follower, Unheard> {
    let follower = harness.root::<Follower>();
    harness.wait_until(|harness| Ok(done(harness.state(follower)?).then_some(())))?;

    harness.state(follower)
}

/// A host running a stack that echoes, and `Http`, each of its default settings; and the port the stack listens on.
fn echoing() -> Result<(Harness<Headless>, u16), Unheard> {
    let http = HttpSettings::default();
    let stack = StackSettings::default();
    let read_limit = http.most_read_bytes().max(stack.most_read_bytes());
    let engine = EngineSettings { read_limit: read_limit.try_into().unwrap_or(u32::MAX), ..EngineSettings::default() };
    let program = Headless::program()
        .with_engine(engine)
        .root::<Tcp>()
        .root_with::<Http>(http)
        .root::<Echo>()
        .root_with::<EchoStack>(stack);
    let mut harness = Harness::of(program)?;
    let port = bound(&mut harness, |stack: &EchoStack| stack.serving.port());

    Ok((harness, port))
}

#[test]
fn a_body_of_several_mebibytes_is_sent_and_answered_whole() -> Result<(), Unheard> {
    // Catches a request, or a response, larger than a connection holds unsent refused as `Full` though the connection
    // holds nothing: the fetch fails however often it is tried, or the stack closes the connection unanswered.
    let (mut harness, port) = echoing()?;
    let client = connect(&mut harness, Peer::Tcp { host: bounded!("127.0.0.1"), port })?;
    let body: Vec<u8> = (0..5 << 20_u32).map(|index| u8::try_from(index % 251).unwrap_or(0)).collect();

    let request = outgoing(&mut harness, Method::Post, "/echo", &body)?;
    let fetched = fetched(&mut harness, client, request)?;

    let Answered::Yes(Fetched::Whole(Reply { status: 200, body: echoed, .. })) = fetched else {
        panic!("the body is echoed: {fetched:?}");
    };
    assert!(harness.read(&echoed) == Some(body.as_slice()), "every byte is echoed, in order");

    Ok(())
}

#[test]
fn a_response_is_read_whole_by_its_length_and_the_connection_is_kept_for_the_next() -> Result<(), Unheard> {
    // Catches a request written without `Host` or its body's length, so the server waits for a body or refuses it; a
    // response's body cut short of its `Content-Length` or run into the next; and a connection closed or opened again
    // between requests: both come from one peer address, so they came on one connection.
    let (mut harness, port) = echoing()?;
    let client = connect(&mut harness, Peer::Tcp { host: bounded!("127.0.0.1"), port })?;

    for body in [b"hello".as_slice(), b"again, longer"] {
        let request = outgoing(&mut harness, Method::Post, "/echo", body)?;
        let Answered::Yes(Fetched::Whole(Reply { status, headers, body: echoed })) =
            fetched(&mut harness, client, request)?
        else {
            panic!("the response is read whole");
        };

        assert_eq!(status, 200);
        assert!(headers.contains(&Header::new(bounded!("x-echo"), text!("yes"))), "{headers:?}");
        assert_eq!(harness.read(&echoed), Some(body));
    }

    let echo = harness.root::<Echo>();
    let asked = &harness.state(echo)?.asked;
    let host = format!("127.0.0.1:{port}");
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert!(asked.iter().all(|asked| asked.host == host), "each request named the host dialed: {asked:?}");
    assert_eq!(asked[0].peer, asked[1].peer, "both requests came on one connection");

    Ok(())
}

#[test]
fn http_does_not_start_where_a_responses_head_could_not_be_read() {
    // Catches the check dropped, which lets one server end a client's asker with a response's head it cannot read.
    let settings = HttpSettings::default();
    let needed = settings.most_read_bytes();
    let read_limit: u16 = 1024;
    assert!(usize::from(read_limit) < needed, "a head is past the engine's limit");
    let engine = EngineSettings { read_limit: read_limit.into(), ..EngineSettings::default() };
    let program = Headless::program().with_engine(engine).root::<Tcp>().root_with::<Http>(settings);

    let Err(Unheard::Program(why)) = Harness::of(program) else {
        panic!("the program does not start");
    };

    assert!(why.contains(&ReadLimitTooLow { read_limit: read_limit.into(), needed }.to_string()), "{why}");
}

#[test]
fn http_does_not_start_where_a_responses_body_could_not_be_held() {
    // Catches the check dropped, which lets every response whose body a client gathers whole fail for want of room.
    let settings = HttpSettings::default();
    let read_limit = settings.most_read_bytes().try_into().unwrap_or(u32::MAX);
    let needed = settings.most_blob_bytes();
    let engine = EngineSettings { read_limit, mail_bytes: 1 << 24, blob_bytes: 1 << 20, ..EngineSettings::default() };
    let program = Headless::program().with_engine(engine).root::<Tcp>().root_with::<Http>(settings);

    let Err(Unheard::Program(why)) = Harness::of(program) else {
        panic!("the program does not start");
    };

    assert!(why.contains(&BlobBytesTooLow { blob_bytes: 1 << 20, needed }.to_string()), "{why}");
}

#[test]
fn a_chunked_response_is_streamed_as_it_arrives_however_its_reads_are_cut() -> Result<(), Unheard> {
    // Catches a streamed body held until it is whole, so a stream that never ends (`GET /events`) delivers nothing; a
    // chunk's size line, its data, or the line ending after it cut between reads and lost, read twice, or misread;
    // and a body that ends without its stream being finished, or finished before its last chunk.
    let sockets = Sockets::new("chunked");
    let (listener, at) = sockets.listen();
    let mut harness = host(HttpSettings::default())?;
    let client = connect(&mut harness, at)?;
    let mut peer = peer(&listener);
    let request = outgoing(&mut harness, Method::Get, "/events", b"")?;
    let follower = harness.root::<Follower>();
    harness
        .tell(follower, &Order::Follow { client, follow: Follow::new(request, Switch::Stay), pace: Pace::Taking })?;
    let head = request_head(&mut harness, &mut peer);
    assert!(head.starts_with("GET /events HTTP/1.1\r\nhost: localhost\r\n"), "{head}");

    // The head whole, then a size line cut after its first digit.
    send(&mut peer, b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1");
    heard(&mut harness, |follower| !follower.heard.is_empty())?;
    // The rest of the size line, sixteen bytes, and the data cut after six of them.
    send(&mut peer, b"0\r\nfirst-");
    let first = heard(&mut harness, |follower| follower.bytes() == b"first-")?.bytes();
    assert_eq!(first, b"first-", "each piece is handed on as it arrives");
    // The rest of the data, and its line ending cut between its two bytes.
    send(&mut peer, b"chunk!!!!!\r");
    heard(&mut harness, |follower| follower.bytes().len() == 16)?;
    send(&mut peer, b"\n6\r\nsecond\r\n0\r\n\r\n");
    let follower = heard(&mut harness, |follower| !follower.finished.is_empty())?;

    assert!(matches!(follower.heard.first(), Some(Heard::Head(200))), "{:?}", follower.heard);
    assert_eq!(follower.bytes(), b"first-chunk!!!!!second");
    assert_eq!(follower.finished, [Finished::Whole]);

    Ok(())
}

#[test]
fn a_streamed_reader_that_holds_its_credit_holds_the_server_back_until_it_grants_more() -> Result<(), Unheard> {
    // Catches a client that keeps reading its connection, gathering the body, while its reader has no credit, so a
    // reader that falls behind does not slow the server and the body is held whole after all: the client then hands
    // on more at once than its window of chunks holds. Also one that, held for want of credit, never reads again once
    // credit comes, and bytes lost or reordered across the parts between.
    // One chunk of a kilobyte granted at a time, so what the client may hold while its reader has no credit is small
    // beside what the socket holds.
    let settings = HttpSettings { chunk_bytes: 1024, window: 1, ..HttpSettings::default() };
    let most_part = usize::try_from(settings.chunk_bytes * settings.window).unwrap_or(usize::MAX);
    let sockets = Sockets::new("credit");
    let (listener, at) = sockets.listen();
    let mut harness = host(settings)?;
    let client = connect(&mut harness, at)?;
    let mut peer = peer(&listener);
    let request = outgoing(&mut harness, Method::Get, "/containers/7/logs", b"")?;
    let follower = harness.root::<Follower>();
    let follow = Follow::new(request, Switch::Stay);
    harness.tell(follower, &Order::Follow { client, follow, pace: Pace::Holding })?;
    request_head(&mut harness, &mut peer);
    // One chunk far larger than the socket holds, in a pattern no read's length divides, so a part lost or read twice
    // shows.
    let payload: Vec<u8> = (0..1024 * 1024_u32).map(|index| u8::try_from(index % 251).unwrap_or(0)).collect();
    let mut response =
        format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n", payload.len()).into_bytes();
    response.extend_from_slice(&payload);
    response.extend_from_slice(b"\r\n0\r\n\r\n");
    let mut sent = 0;

    // The engine runs all it can before each write, so a client that read on without credit would have emptied the
    // socket before the server is seen held back.
    waiting::until(BUDGET, || {
        harness.settle();
        let blocked = write_some(&mut peer, &response, &mut sent) == Written::Blocked;
        let parts = harness.state(follower).map_or(0, |state| state.held.len());
        let out_of_credit = parts == usize::try_from(WINDOW).unwrap_or(usize::MAX);

        blocked && out_of_credit
    });
    let held = harness.state(follower)?.held.len();
    assert_eq!(held, usize::try_from(WINDOW).unwrap_or(usize::MAX), "the reader took its window, and holds it");
    assert!(sent < response.len(), "the server is held back once the reader's credit is spent: it sent {sent} bytes");

    harness.tell(follower, &Order::Release)?;
    waiting::until(BUDGET, || {
        harness.step();
        write_some(&mut peer, &response, &mut sent);

        harness.state(follower).is_ok_and(|state| !state.finished.is_empty())
    });
    let follower = harness.state(follower)?;
    assert!(follower.bytes() == payload, "every byte of the body is read, in order, once credit comes");
    assert_eq!(follower.finished, [Finished::Whole]);
    let largest = follower.heard.iter().map(Heard::length).max().unwrap_or(0);
    assert!(largest <= most_part, "no part holds more than the client's window of chunks: one held {largest} bytes");

    Ok(())
}

/// Whether a peer's write went in, or would wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Written {
    /// It wrote some bytes, or had none left to write.
    Took,
    /// The socket would wait: the kernel holds all it will.
    Blocked,
}

/// Writes what the socket takes of `payload` from `sent` on, counting in `sent` what it took.
fn write_some(peer: &mut UnixStream, payload: &[u8], sent: &mut usize) -> Written {
    match peer.write(&payload[*sent..]) {
        Ok(count) => {
            *sent += count;
            Written::Took
        }
        Err(error) if error.kind() == ErrorKind::WouldBlock => Written::Blocked,
        Err(error) => panic!("the peer writes: {error}"),
    }
}

#[test]
fn a_switched_connection_is_handed_over_raw_with_the_bytes_that_came_with_its_head_first() -> Result<(), Unheard> {
    // Catches bytes that arrived in the same read as the head lost, or parsed as HTTP; a request that asks to switch
    // without both the headers that ask it; a `200` whose body runs until the connection closes, as Docker answers an
    // attach it takes over without `Upgrade`, read as a body rather than handed over; writes through the handed
    // reference not reaching the server; and a switched stream that does not end when the server hangs up.
    let heads: [&[u8]; 2] = [
        b"HTTP/1.1 101 UPGRADED\r\nContent-Type: application/vnd.docker.raw-stream\r\nConnection: Upgrade\r\nUpgrade: tcp\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nContent-Type: application/vnd.docker.raw-stream\r\n\r\n",
    ];
    for (round, answer) in heads.into_iter().enumerate() {
        let sockets = Sockets::new(&format!("switch-{round}"));
        let (listener, at) = sockets.listen();
        let mut harness = host(HttpSettings::default())?;
        let client = connect(&mut harness, at)?;
        let mut peer = peer(&listener);
        let request = outgoing(&mut harness, Method::Post, "/containers/7/attach", b"")?;
        let switch = Switch::To { protocol: bounded!("tcp") };
        let follower = harness.root::<Follower>();
        harness.tell(follower, &Order::Follow { client, follow: Follow::new(request, switch), pace: Pace::Taking })?;
        let head = request_head(&mut harness, &mut peer);
        assert!(head.contains("\r\nconnection: upgrade\r\nupgrade: tcp\r\n"), "{head}");

        send(&mut peer, &[answer, b"\x01\0\0\0\0\0\0\x05hello"].concat());
        let follower_state = heard(&mut harness, |follower| follower.bytes().len() == 13)?;
        let Some(Heard::Switched { status, writing }) = follower_state.heard.first() else {
            panic!("the connection is handed over: {:?}", follower_state.heard);
        };
        let (status, writing) = (*status, *writing);
        assert_eq!(follower_state.bytes(), b"\x01\0\0\0\0\0\0\x05hello", "the raw bytes come whole, and first");

        let parts = vec![harness.put(b"stdin\n".to_vec())?];
        let wrote = harness.ask(writing, &Write { parts })?;
        assert_eq!(harness.answer(wrote)?, Answered::Yes(Wrote::Sent));
        let mut written = [0; 6];
        waiting::until(BUDGET, || peer.read_exact(&mut written).is_ok());
        assert_eq!(&written, b"stdin\n", "a write through the handed reference reaches the server");

        drop(peer);
        let follower_state = heard(&mut harness, |follower| !follower.finished.is_empty())?;
        assert_eq!(follower_state.finished, [Finished::Closed(HungUp::Peer)], "round {round}: status {status}");
    }

    Ok(())
}

#[test]
fn a_response_cut_off_mid_body_fails_and_its_client_closes() -> Result<(), Unheard> {
    // Catches a body cut short by a hang-up answered as whole, or never answered; and a client that stays to take
    // another request on a connection that is gone.
    let sockets = Sockets::new("cut");
    let (listener, at) = sockets.listen();
    let mut harness = host(HttpSettings::default())?;
    let client = connect(&mut harness, at)?;
    let mut peer = peer(&listener);
    let request = outgoing(&mut harness, Method::Get, "/version", b"")?;
    let fetching = harness.ask(client, &Fetch::new(request))?;
    request_head(&mut harness, &mut peer);

    send(&mut peer, b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nhalf");
    drop(peer);

    assert!(matches!(harness.answer(fetching)?, Answered::Yes(Fetched::Failed(Failure::HungUp(HungUp::Peer)))));
    let request = outgoing(&mut harness, Method::Get, "/version", b"")?;
    assert!(matches!(fetched(&mut harness, client, request)?, Answered::No(Unanswered::Ended)), "the client closed");

    Ok(())
}

#[test]
fn a_head_past_the_limit_fails_before_it_goes_further() -> Result<(), Unheard> {
    // Catches a response's head read past its limit and held without bound, and a client that stays on a connection
    // left mid-response.
    let settings = HttpSettings { most_reply_head_bytes: 256, ..HttpSettings::default() };
    let sockets = Sockets::new("long");
    let (listener, at) = sockets.listen();
    let mut harness = host(settings)?;
    let client = connect(&mut harness, at)?;
    let mut peer = peer(&listener);
    let request = outgoing(&mut harness, Method::Get, "/info", b"")?;
    let fetching = harness.ask(client, &Fetch::new(request))?;
    request_head(&mut harness, &mut peer);

    let long = format!("HTTP/1.1 200 OK\r\nX-Long: {}\r\nContent-Length: 0\r\n\r\n", "a".repeat(1024));
    send(&mut peer, long.as_bytes());

    let failed = harness.answer(fetching)?;
    assert!(matches!(failed, Answered::Yes(Fetched::Failed(Failure::TooLarge(Limit::Head)))), "{failed:?}");
    let request = outgoing(&mut harness, Method::Get, "/info", b"")?;
    assert!(matches!(fetched(&mut harness, client, request)?, Answered::No(Unanswered::Ended)), "the client closed");

    Ok(())
}

#[test]
fn a_secret_is_never_sent_over_plain_tcp_or_a_unix_socket() -> Result<(), Unheard> {
    // Catches a secret sent in the clear to a server not over TLS, or the store asked for it before the connection is
    // checked: the program serves no store, so a check made after asking would be answered unavailable; and a client
    // left busy by the refusal, or that wrote some of the refused request before the next.
    let Ok(listener) = TcpListener::bind(("127.0.0.1", 0)) else {
        panic!("the test binds a loopback port");
    };
    let Ok(address) = listener.local_addr() else {
        panic!("a bound listener has an address");
    };
    let sockets = Sockets::new("insecure");
    let (unix, at) = sockets.listen();
    let Ok(secret) = SecretName::new("anthropic/api-key") else {
        panic!("the name conforms");
    };
    let mut harness = host(HttpSettings::default())?;
    let tcp = connect(&mut harness, Peer::Tcp { host: bounded!("127.0.0.1"), port: address.port() })?;
    let socket = connect(&mut harness, at)?;
    let mut peer = peer(&unix);

    for client in [tcp, socket] {
        let request = outgoing(&mut harness, Method::Get, "/v1/messages", b"")?;
        let fetching = harness.ask(client, &Fetch::authenticated(request, SecretAuth::bearer(secret.clone())))?;

        let refused = harness.answer(fetching)?;
        assert!(matches!(refused, Answered::Yes(Fetched::Failed(Failure::Insecure))), "{refused:?}");
    }
    let request = outgoing(&mut harness, Method::Get, "/plain", b"")?;
    let _fetching = harness.ask(socket, &Fetch::new(request))?;
    let head = request_head(&mut harness, &mut peer);
    assert!(head.starts_with("GET /plain HTTP/1.1\r\n"), "only the next request was written: {head}");
    assert!(!head.to_ascii_lowercase().contains("authorization"), "{head}");

    Ok(())
}
