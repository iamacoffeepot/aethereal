//! What the text of HTTP's and TCP's mail costs (ADR-0062): heap allocations, bytes allocated, and time, for
//!
//! - a request and its response over loopback TCP, a client asking a stack (ADR-0035): six request headers, four
//!   response headers, and a small JSON body;
//! - a response's head of eight headers, as a client streams it, decoded from its mail and encoded again;
//! - a `Connect` and a `ConnectUnix` to `Tcp`, encoded and decoded.
//!
//! Run with `cargo run --release -p aethereal-chassis-headless --example http_strings`. Each line is the best of five
//! runs. The sizes the mail's values take inline come first.

#![allow(clippy::print_stdout)] // A bench prints its table.
#![allow(clippy::cast_precision_loss)] // A rate printed to two places loses nothing it shows.

use aethereal_actor::{
    Answered, Beginning, Bytes, Ended, Enough, Fault, Later, Level, More, Number, Open, Part, Reply as Replied, Slept,
    Speaks, Turn, actor,
};
use aethereal_chassis_headless::Headless;
use aethereal_chassis_headless::waiting::{self, BUDGET};
use aethereal_data::{Bare, Bound, Budget, Decode, Encode, Plain, Reader, Writer};
use aethereal_http::stack::{
    Answering, Binding, BodyRead, Deadline, FromStack, Gather, Gathered, InboundBody, Layers, Listened, OutboundBody,
    Outward, ParkedPart, ParkedResponse, PartStep, Request, Response, ResponseBody, Sending, Serving as StackServing,
    SourceEnd, Stack, StackSettings, layers,
};
use aethereal_http::{
    Client, Connect as HttpConnect, Connected, Fetch, Fetched, Header, Http, HttpSettings, Method, Outgoing, Peer,
    Reply, ReplyHead, Status,
};
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Host, Unbuilt};
use aethereal_tcp::{Accepting, Connect, ConnectUnix, Framing, HungUp, Listening, Reading, Shut, Tcp, Unbound, Wrote};
use std::alloc::{GlobalAlloc, Layout, System};
use std::error::Error;
use std::hint::black_box;
use std::mem::{self, size_of};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// Requests in a run of round trips.
const REQUESTS: u32 = 1_000;

/// Requests asked before the runs, so the connection, the pools, and the tables are warm.
const WARMING: u32 = 100;

/// Calls in a run of a codec.
const CALLS: u32 = 100_000;

/// Runs of each, the best kept.
const RUNS: usize = 5;

/// The body every response carries.
const JSON: &[u8] = br#"{"id":42,"name":"aethereal","ok":true,"tags":["engine","actors"]}"#;

/// Allocations made since the program began, and their bytes. Atomics, since the allocator is called from any of the
/// process's threads, which no mail orders: this is a native program, not an actor.
static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);
static ALLOCATED_BYTES: AtomicU64 = AtomicU64::new(0);

/// The system's allocator, counting each allocation and reallocation, and the bytes each asks for.
struct Counting;

// SAFETY: every call is passed to the system's allocator unchanged; the counts beside it allocate nothing.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        ALLOCATED_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        // SAFETY: the caller's contract for `alloc` is passed on as it came.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: the caller's contract for `dealloc` is passed on as it came.
        unsafe { System.dealloc(pointer, layout) }
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        ALLOCATED_BYTES.fetch_add(new_size as u64, Ordering::Relaxed);
        // SAFETY: the caller's contract for `realloc` is passed on as it came.
        unsafe { System.realloc(pointer, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// The values each bench's mail is made of, spelled as the crates' types take them.
mod make {
    use aethereal_actor::Bytes;
    use aethereal_data::{bounded, text};
    use aethereal_http::{Header, Outgoing, Peer};
    use aethereal_tcp::{HostName, SocketPath};

    /// A host's name.
    pub fn host(name: &str) -> HostName {
        let Ok(host) = HostName::try_from_str(name) else {
            panic!("the bench's host fits");
        };

        host
    }

    /// A Unix socket's path.
    pub fn socket(path: &str) -> SocketPath {
        let Ok(path) = SocketPath::new(path) else {
            panic!("the bench's socket path is absolute and fits");
        };

        path
    }

    /// The loopback peer at `port`.
    pub fn loopback(port: u16) -> Peer {
        Peer::Tcp { host: bounded!("127.0.0.1"), port }
    }

    /// A request's six headers.
    pub fn request_headers() -> Vec<Header> {
        vec![
            Header::new(bounded!("accept"), text!("application/json")),
            Header::new(bounded!("accept-language"), text!("en-GB,en;q=0.9")),
            Header::new(bounded!("user-agent"), text!("aethereal-bench/1.0 (linux; x86_64)")),
            Header::new(bounded!("x-request-id"), text!("7f3a9c2e-01")),
            Header::new(bounded!("authorization"), text!("Bearer abc.def.ghi")),
            Header::new(bounded!("cache-control"), text!("no-cache")),
        ]
    }

    /// A `GET` of `/api/items` with the query `limit=10`, its six headers, and `body`, empty.
    pub fn request(body: Bytes) -> Outgoing {
        Outgoing {
            method: aethereal_http::Method::Get,
            path: text!("/api/items"),
            query: text!("limit=10"),
            headers: request_headers(),
            body,
        }
    }

    /// A response's four headers.
    pub fn response_headers() -> Vec<Header> {
        vec![
            Header::new(bounded!("content-type"), text!("application/json")),
            Header::new(bounded!("cache-control"), text!("private, max-age=0")),
            Header::new(bounded!("x-request-id"), text!("7f3a9c2e-01")),
            Header::new(bounded!("server"), text!("aethereal")),
        ]
    }

    /// A response's eight headers, as a client reads them.
    pub fn reply_headers() -> Vec<Header> {
        vec![
            Header::new(bounded!("content-type"), text!("application/json; charset=utf-8")),
            Header::new(bounded!("content-length"), text!("64")),
            Header::new(bounded!("cache-control"), text!("private, max-age=0")),
            Header::new(bounded!("date"), text!("Thu, 03 Dec 2026 12:00:00 GMT")),
            Header::new(bounded!("etag"), text!("\"33a64df5\"")),
            Header::new(bounded!("server"), text!("aethereal")),
            Header::new(bounded!("x-request-id"), text!("7f3a9c2e-01")),
            Header::new(bounded!("vary"), text!("accept-encoding")),
        ]
    }
}

/// [`Api`]'s settings: none.
#[derive(Debug, Default, Plain)]
#[kind(name = "aether.bench.http_strings.api_settings")]
#[settings]
struct ApiSettings {}

/// A handler that answers every request `200` with its four headers and the JSON body, put once.
#[derive(Bound)]
#[kind(name = "aether.bench.http_strings.api")]
struct Api {
    body: Bytes,
}

#[actor]
impl Api {
    fn begin(_: ApiSettings, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let Ok(body) = turn.put(JSON.to_vec()) else {
            panic!("the body fits the engine's blobs");
        };

        Ok(Self { body })
    }

    #[request]
    fn request(&mut self, _: Request<(), ()>, _: &mut Turn<'_, Self, FromStack>) -> Result<Response, Fault> {
        let headers = make::response_headers();

        Ok(Response { status: Status::Ok, headers, body: ResponseBody::Whole(self.body.clone()) })
    }
}

impl Bootstrap<Headless> for Api {
    const SECTION: &'static str = "api";
    type Settings = ApiSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: ApiSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Headless, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), settings)?;

        Ok(())
    }
}

/// The bench's stack: its one layer is the API, which handles every request.
#[derive(Bound)]
#[kind(name = "aether.bench.http_strings.stack")]
struct ApiStack {
    serving: StackServing<Self, (Api,)>,
}

impl Bootstrap<Headless> for ApiStack {
    const SECTION: &'static str = "api_stack";
    type Settings = StackSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: StackSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Headless, Self>,
    ) -> Result<(), Unbuilt> {
        settings.fit(cx)?;

        cx.begin(&(), settings)?;

        Ok(())
    }
}

#[actor(depends(Tcp, Api))]
impl ApiStack {
    fn begin(settings: StackSettings, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let layers: Layers<(Api,)> = layers(turn)?;

        Ok(Self { serving: StackServing::listen(turn, &settings, layers)? })
    }

    #[answer]
    fn listening(&mut self, listening: (Answered<Listening>, Binding), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let listened = self.serving.listened(listening, turn)?;
        if let Listened::Refused(_) | Listened::Unanswered(_) = listened {
            turn.log(Level::Error, format_args!("no port to serve on: {listened:?}"));
        }

        Ok(())
    }

    #[tell]
    fn accepting(&mut self, part: Part<Accepting>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.serving.accept(part, turn)
    }

    #[answer]
    fn unbound(&mut self, unbound: (Answered<Unbound>, Number), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.serving.unbound(unbound, turn)
    }

    #[tell]
    fn reading(&mut self, part: Part<Reading>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.serving.read(part, turn)
    }

    #[answer]
    fn hung_up(&mut self, hung_up: (Answered<HungUp>, Number), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.serving.hung_up(hung_up, turn)
    }

    #[answer]
    fn wrote(&mut self, wrote: (Answered<Wrote>, Sending), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.serving.wrote(wrote, turn)
    }

    #[answer]
    fn response(&mut self, answered: (Answered<Response>, Answering), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.serving.answered(answered, turn)
    }

    #[answer]
    fn slept(&mut self, slept: (Answered<Slept>, Deadline), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.serving.slept(slept, turn)
    }

    #[request]
    fn gather(&mut self, gather: Gather, turn: &mut Turn<'_, Self>) -> Result<Replied<Gathered>, Fault> {
        self.serving.gather(gather, turn)
    }

    #[tell]
    fn shut(&mut self, _: Shut, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.serving.shut(turn)
    }

    #[answer]
    fn outward(
        &mut self,
        returned: (Answered<Outward>, ParkedResponse),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.serving.returned(returned, turn)
    }

    #[answer]
    fn part_step(&mut self, passed: (Answered<PartStep>, ParkedPart), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.serving.passed(passed, turn)
    }

    #[request]
    fn open(
        &mut self,
        open: Open<InboundBody>,
        turn: &mut Turn<'_, Self, Speaks<(Part<InboundBody>,)>>,
    ) -> Result<Later<BodyRead>, Fault> {
        self.serving.open_body(open, turn)
    }

    #[tell]
    fn more(&mut self, more: More, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.serving.grant_body(&more, turn)
    }

    #[tell]
    fn enough(&mut self, enough: Enough, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.serving.stop_reading(&enough, turn)
    }

    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.serving.lose_reader(&ended, turn)
    }

    #[tell]
    fn outbound_body(&mut self, part: Part<OutboundBody>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.serving.take_part(part, turn)
    }

    #[answer]
    fn source_end(&mut self, ended: (Answered<SourceEnd>, Number), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.serving.end_source(ended, turn)
    }
}

impl Stack for ApiStack {}

/// What a run cost each of its calls: allocations, bytes allocated, and nanoseconds.
#[derive(Clone, Copy)]
struct Cost {
    allocations: f64,
    bytes: f64,
    nanos: f64,
}

/// What `run` costs each of its `calls`, counted across the process.
#[allow(clippy::disallowed_methods)] // A native bench outside the engine, which times itself.
fn measured(calls: u32, run: impl FnOnce()) -> Cost {
    let allocations = ALLOCATIONS.load(Ordering::Relaxed);
    let bytes = ALLOCATED_BYTES.load(Ordering::Relaxed);
    let started = Instant::now();
    run();
    let nanos = started.elapsed().as_nanos() as f64;
    let calls = f64::from(calls);

    Cost {
        allocations: (ALLOCATIONS.load(Ordering::Relaxed) - allocations) as f64 / calls,
        bytes: (ALLOCATED_BYTES.load(Ordering::Relaxed) - bytes) as f64 / calls,
        nanos: nanos / calls,
    }
}

/// The best of `RUNS` runs, by time; allocations and bytes are the same in each.
fn best(mut run: impl FnMut() -> Cost) -> Cost {
    let costs: Vec<Cost> = (0..RUNS).map(|_| run()).collect();

    costs.into_iter().min_by(|a, b| a.nanos.total_cmp(&b.nanos)).unwrap_or(Cost {
        allocations: 0.0,
        bytes: 0.0,
        nanos: 0.0,
    })
}

/// A request to `client`, answered whole and checked.
fn round_trip(harness: &mut Harness<Headless>, client: aethereal_actor::ActorRef<Client>, body: &Bytes) {
    let Ok(fetching) = harness.ask(client, &Fetch { request: make::request(body.clone()) }) else {
        panic!("the client is asked");
    };
    let Ok(Answered::Yes(Fetched::Whole(Reply { status, headers, .. }))) = harness.answer(fetching) else {
        panic!("the response is read whole");
    };
    assert_eq!(status, 200);
    assert_eq!(headers.len(), 5, "four headers and its length");
}

/// Round trips over loopback, a client asking a stack.
fn round_trips() -> Result<Cost, Unheard> {
    let http = HttpSettings::default();
    let stack = StackSettings::default();
    let read_limit = http.most_read_bytes().max(stack.most_read_bytes());
    let engine = EngineSettings { read_limit: read_limit.try_into().unwrap_or(u32::MAX), ..EngineSettings::default() };
    let program = Headless::program()
        .with_engine(engine)
        .root::<Tcp>()
        .root_with::<Http>(http)
        .root::<Api>()
        .root_with::<ApiStack>(stack);
    let mut harness = Harness::of(program)?;
    let api_stack = harness.root::<ApiStack>();
    let mut bound = None;
    waiting::until(BUDGET, || {
        harness.step();
        bound = harness.state(api_stack).ok().and_then(|stack| stack.serving.port());

        bound.is_some()
    });
    let Some(port) = bound else {
        panic!("the stack binds its port");
    };
    let http = harness.root::<Http>();
    let connecting = harness.ask(http, &HttpConnect { peer: make::loopback(port) })?;
    let Answered::Yes(Connected::Open { client }) = harness.answer(connecting)? else {
        panic!("the client connects");
    };
    let body = harness.put(Vec::new())?;
    for _ in 0..WARMING {
        round_trip(&mut harness, client, &body);
    }

    Ok(best(|| {
        measured(REQUESTS, || {
            for _ in 0..REQUESTS {
                round_trip(&mut harness, client, &body);
            }
        })
    }))
}

/// `value` decoded from `bytes` and encoded again into `out`, which is kept from call to call.
fn decode_encode<T: Plain>(bytes: &[u8], out: &mut Vec<u8>) {
    let mut budget = Budget::new(1 << 20);
    let mut reader = Reader::<Bare>::new(bytes, &mut budget, ());
    let Ok(value) = T::decode(&mut reader) else {
        panic!("the bench's mail decodes");
    };
    let mut writer = Writer::<Bare>::appending(mem::take(out), ());
    let Ok(()) = black_box(&value).encode(&mut writer) else {
        panic!("the bench's mail encodes");
    };
    *out = writer.into_bytes();
    out.clear();
}

/// A response's head of eight headers, decoded and encoded again.
fn reply_heads() -> Cost {
    let head = ReplyHead { status: 200, headers: make::reply_headers() };
    let Ok(bytes) = aethereal_data::to_bytes(&head) else {
        panic!("the head encodes");
    };
    let mut out = Vec::with_capacity(bytes.len());

    best(|| {
        measured(CALLS, || {
            for _ in 0..CALLS {
                decode_encode::<ReplyHead>(black_box(&bytes), &mut out);
            }
        })
    })
}

/// A `Connect` and a `ConnectUnix`, each encoded and decoded.
fn connects() -> Cost {
    let framing = Framing::Chunks { most_bytes: 1 << 16 };
    let connect = Connect { host: make::host("api.example.com"), port: 443, framing };
    let unix = ConnectUnix { path: make::socket("/var/run/docker.sock"), framing };
    let mut out = Vec::with_capacity(256);

    best(|| {
        measured(CALLS, || {
            for _ in 0..CALLS {
                let mut writer = Writer::<Bare>::appending(mem::take(&mut out), ());
                let Ok(()) = black_box(&connect).encode(&mut writer) else {
                    panic!("a connect encodes");
                };
                out = writer.into_bytes();
                let mut budget = Budget::new(1 << 20);
                let mut reader = Reader::<Bare>::new(&out, &mut budget, ());
                let Ok(decoded) = Connect::decode(&mut reader) else {
                    panic!("a connect decodes");
                };
                black_box(decoded);
                out.clear();

                let mut writer = Writer::<Bare>::appending(mem::take(&mut out), ());
                let Ok(()) = black_box(&unix).encode(&mut writer) else {
                    panic!("a connect to a socket encodes");
                };
                out = writer.into_bytes();
                let mut budget = Budget::new(1 << 20);
                let mut reader = Reader::<Bare>::new(&out, &mut budget, ());
                let Ok(decoded) = ConnectUnix::decode(&mut reader) else {
                    panic!("a connect to a socket decodes");
                };
                black_box(decoded);
                out.clear();
            }
        })
    })
}

fn main() -> Result<(), Box<dyn Error>> {
    println!(
        "size_of Header={} HostName={} SocketPath={} Peer={} tcp::Connect={} ConnectUnix={} ReplyHead={} Outgoing={}",
        size_of::<Header>(),
        size_of::<aethereal_tcp::HostName>(),
        size_of::<aethereal_tcp::SocketPath>(),
        size_of::<Peer>(),
        size_of::<Connect>(),
        size_of::<ConnectUnix>(),
        size_of::<ReplyHead>(),
        size_of::<Outgoing>(),
    );
    let _ = Method::Get;

    let trips = round_trips().map_err(|unheard| format!("a round trip was not heard: {unheard:?}"))?;
    let heads = reply_heads();
    let connects = connects();

    println!("bench                          allocations  bytes      nanos");
    for (name, cost) in [
        ("round_trip (per request)", trips),
        ("reply_head decode+encode", heads),
        ("connect+connect_unix codec", connects),
    ] {
        println!("{name:<30} {:>11.2}  {:>9.1}  {:>9.1}", cost.allocations, cost.bytes, cost.nanos);
    }

    Ok(())
}
