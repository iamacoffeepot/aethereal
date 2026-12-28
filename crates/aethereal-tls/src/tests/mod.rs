//! The capability on a bare engine: the outside plays `Tcp`, carrying each connection over a [`Wire`] whose peer the
//! test plays with scripted records, and a runner of the test's own runs each job inline but for the handshake's
//! sleep, which it holds until the test lets its time come (ADR-0036).

mod handshake;
mod open;
mod root;

use crate::scripted::{Carrying, Deliver, Hang, Record, ScriptedConnector, Wire, WireConfig};
use crate::{AlpnProtocol, Carried, Connect, Connected, Tls, TlsConfig, TlsConnector, TlsDialed, TlsSettings};
use aethereal_actor::{
    Actor, ActorRef, Answered, Beginning, Declared, Fault, JobId, JobType, Number, Part, ProtocolRef, Root, Services,
    Sleep, Streamed, Streams, Table, Taken, Time, Timer, Turn, actor,
};
use aethereal_data::{ActorPath, Bound, KindId, PathSegment, Plain, bounded};
use aethereal_substrate::harness::{Asked, Bench, Harness, Requested, Steps, Unheard};
use aethereal_substrate::{Engine, Inline, Jobs, Taken as Handed};
use aethereal_tcp::{Connect as TcpConnect, Framing, HungUp, Read, Reading, SocketAddress, Tcp, TcpConfig};
use core::mem;
use core::num::{NonZeroU32, NonZeroUsize};
use core::task::{Context, Poll, Waker};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

/// A timer whose every time has come: what a sleep the test lets go of is driven on.
struct Passed;

impl Timer for Passed {
    fn now(&self) -> Time {
        Time::from_nanos(u64::MAX)
    }

    fn wake_at(&self, _: Time, _: Waker) {}
}

/// Runs each job inline, as it is handed out, but for each sleep, which it holds until the test rings: a handshake's
/// deadline comes when the test says, and never before.
struct HeldSleeps {
    inline: Inline,
    services: Arc<Services>,
    held: Mutex<Vec<(JobId, JobType, Handed)>>,
}

impl HeldSleeps {
    /// Runs jobs that reach `services`.
    fn new(services: Services) -> Self {
        let services = Arc::new(services);

        Self { inline: Inline::new(Arc::clone(&services)), services, held: Mutex::default() }
    }

    /// Lets every sleep held run, its time come.
    fn ring(&self) {
        let held = mem::take(&mut *self.held.lock().unwrap_or_else(PoisonError::into_inner));
        for (_, of, job) in held {
            let Handed { bytes, lent, limit, finish } = job;
            let mut future = of.drive(bytes, lent, limit, Arc::new(Passed), Arc::clone(&self.services));
            let Poll::Ready(outcome) = future.as_mut().poll(&mut Context::from_waker(Waker::noop())) else {
                panic!("a sleep whose time has come is ready");
            };
            finish.done(outcome);
        }
    }
}

impl Jobs for HeldSleeps {
    fn start(&self, id: JobId, of: JobType, job: Handed) {
        if of.kind() != KindId::of::<Sleep>() {
            self.inline.start(id, of, job);
            return;
        }
        self.held.lock().unwrap_or_else(PoisonError::into_inner).push((id, of, job));
    }

    /// A sleep cancelled is let go of unrung: its connection's handshake has ended.
    fn stop(&self, id: JobId) {
        self.held.lock().unwrap_or_else(PoisonError::into_inner).retain(|(held, _, _)| *held != id);
    }

    fn most(&self) -> usize {
        usize::MAX
    }
}

/// How a test's reader takes its frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.tls.taking")]
enum Taking {
    /// Each one granted back as it comes.
    Freely,
    /// None granted back until the test says.
    Held,
}

/// What a test's reader is made from: the stream it reads, its window, and how it takes.
#[derive(Bound)]
#[kind(name = "aether.test.tls.reader_config")]
struct ReaderConfig {
    from: ProtocolRef<Streamed<Reading>>,
    window: u32,
    taking: Taking,
}

/// Told a test's reader: grant back `parts` held.
#[derive(Debug, Plain)]
#[kind(name = "aether.test.tls.grant")]
struct Grant {
    parts: u32,
}

/// Where a test's reader's stream stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Stood {
    Reading,
    Ended(HungUp),
}

/// A test's reader: reads a connection's stream into its state.
#[derive(Bound)]
#[kind(name = "aether.test.tls.reader")]
struct Reader {
    streams: Streams<Reading, ()>,
    number: Number,
    taking: Taking,
    frames: Vec<Vec<u8>>,
    stood: Stood,
}

#[actor(key = u64)]
impl Reader {
    fn begin(config: ReaderConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let window = NonZeroU32::new(config.window).unwrap_or(NonZeroU32::MIN);
        let mut streams = Streams::new(window);
        let number = streams.open(turn, config.from, Read, ())?;

        Ok(Self { streams, number, taking: config.taking, frames: Vec::new(), stood: Stood::Reading })
    }

    #[tell]
    fn part(&mut self, part: Part<Reading>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let taken = match self.taking {
            Taking::Freely => self.streams.part(turn, part)?,
            Taking::Held => self.streams.part_held(turn, part),
        };
        if let Some(Taken { value, .. }) = taken {
            self.frames.push(turn.read(&value.bytes).to_vec());
        }

        Ok(())
    }

    #[tell]
    fn grant(&mut self, grant: Grant, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(parts) = NonZeroU32::new(grant.parts) {
            self.streams.grant(turn, self.number, parts)?;
        }

        Ok(())
    }

    #[answer]
    fn ended(
        &mut self,
        (answered, number): (Answered<HungUp>, Number),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.streams.answered(turn, &answered, number)?;
        let how = match answered {
            Answered::Yes(how) => how,
            Answered::No(_) => HungUp::Reset,
        };
        self.stood = Stood::Ended(how);

        Ok(())
    }
}

/// What a test's caller is made from: the root it asks.
#[derive(Bound)]
#[kind(name = "aether.test.tls.caller_config")]
struct CallerConfig {
    tls: ActorRef<Tls>,
}

/// Told a test's caller: ask the root `connect`.
#[derive(Debug, Plain)]
#[kind(name = "aether.test.tls.dial")]
struct Dial {
    connect: Connect,
}

/// Told a test's caller: end.
#[derive(Debug, Plain)]
#[kind(name = "aether.test.tls.leave")]
struct Leave;

/// What a test's caller keeps for its connect.
#[derive(Debug, Plain)]
#[kind(name = "aether.test.tls.calling")]
struct Calling;

/// What a test's caller heard of its connect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
enum Heard {
    Nothing,
    Open(ActorRef<TlsDialed>),
    Other,
}

/// A test's caller: asks the root to connect, keeps what it heard, and ends when told, so the root sees an asker end.
#[derive(Bound)]
#[kind(name = "aether.test.tls.caller")]
struct Caller {
    tls: ActorRef<Tls>,
    heard: Heard,
}

#[actor(key = u64)]
impl Caller {
    fn begin(config: CallerConfig) -> Result<Self, Fault> {
        Ok(Self { tls: config.tls, heard: Heard::Nothing })
    }

    #[tell]
    fn dial(&mut self, dial: Dial, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(self.tls).ask(&dial.connect, &Calling)?;

        Ok(())
    }

    #[tell]
    fn leave(&mut self, _: Leave, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }

    #[answer]
    fn connected(&mut self, (answered, Calling): (Answered<Connected>, Calling)) -> Result<(), Fault> {
        self.heard = match answered {
            Answered::Yes(Connected::Open { connection, .. }) => Heard::Open(connection),
            _ => Heard::Other,
        };

        Ok(())
    }
}

/// The settings a test runs with: the defaults, but a small chunk, so a long message crosses several.
fn settings() -> TlsSettings {
    TlsSettings { chunk_bytes: 64, ..TlsSettings::default() }
}

/// A bare engine running the root with `settings`, its sessions made by `connector`, or by none when there is
/// none, its connections carried by the outside, and the test's peer on the far side of each wire.
struct Rig {
    harness: Harness<Bench>,
    jobs: Arc<HeldSleeps>,
    tls: ActorRef<Tls>,
    /// The wires made, by key, and how many of the bytes each was written the test has read.
    wires: BTreeMap<u64, usize>,
    next: u64,
}

/// Where a test's wire reached.
const PEER: SocketAddress = SocketAddress::V4 { octets: [192, 0, 2, 7], port: 443 };

impl Rig {
    /// The rig, with `settings`, sessions made by `connector`.
    fn new(settings: TlsSettings, connector: Option<ScriptedConnector>) -> Result<Self, Unheard> {
        let serve = |connector| Services::none().with::<dyn TlsConnector>(Arc::new(connector));
        let services = connector.map_or_else(Services::none, serve);
        let jobs = Arc::new(HeldSleeps::new(services));
        let tcp = TcpConfig {
            interface: bounded!("127.0.0.1"),
            most_listeners: 1,
            most_connections: 1,
            most_unsent_bytes: 1 << 20,
        };
        let Ok(setup) = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 24, 0)
            .with_jobs(Arc::clone(&jobs) as Arc<dyn Jobs>)
            .add_root::<Tcp>(&(), tcp)
        else {
            panic!("the TCP root is made");
        };
        let mut harness = Harness::bare(setup.ready())?;
        harness.add_root::<Tls>(&(), TlsConfig::carried(settings, harness.protocol::<Carrying>()))?;
        let tls = harness.root::<Tls>();

        Ok(Self { harness, jobs, tls, wires: BTreeMap::new(), next: 0 })
    }

    /// The rig with the test's settings, sessions made by a scripted connector.
    fn scripted() -> Result<Self, Unheard> {
        Self::new(settings(), Some(ScriptedConnector::new()))
    }

    /// A connect to `host`, offering HTTP/1.1, its plaintext framed as `framing`.
    fn connect_to(host: &str, framing: Framing) -> Connect {
        let Ok(host) = aethereal_tcp::HostName::try_from_str(host) else {
            panic!("the test's host fits");
        };

        Connect { host, port: 443, alpn: vec![AlpnProtocol::HTTP_1_1], framing }
    }

    /// Asks the root `connect`.
    fn ask(&mut self, connect: &Connect) -> Result<Asked<Connected>, Unheard> {
        self.harness.ask(self.tls, connect)
    }

    /// Waits for the root to ask its carrier to dial, and answers with a new wire.
    fn carry(&mut self) -> Result<ActorRef<Wire>, Unheard> {
        let asked: Requested<TcpConnect> = self.harness.asked()?;
        let key = self.next;
        self.next += 1;
        self.harness.add_root::<Wire>(&key, WireConfig)?;
        let wire = self.wire(key);
        self.wires.insert(key, 0);
        self.harness.reply(asked, &Carried { transport: Wire::transport(wire), peer: PEER })?;
        self.harness.settle();

        Ok(wire)
    }

    /// The wire keyed `key`.
    fn wire(&mut self, key: u64) -> ActorRef<Wire> {
        keyed(&mut self.harness, key)
    }

    /// The records written to `wire` since last read, settled first.
    fn written(&mut self, wire: ActorRef<Wire>, key: u64) -> Result<Vec<Record>, Unheard> {
        self.harness.settle();
        let read = self.wires.get(&key).copied().unwrap_or(0);
        let written = self.harness.state(wire)?.written().to_vec();
        self.wires.insert(key, written.len());

        Ok(Record::decode_all(&written[read..]).unwrap_or_else(|_| panic!("the client wrote whole records")))
    }

    /// Delivers `records` over `wire` as one chunk of ciphertext, and settles.
    fn deliver(&mut self, wire: ActorRef<Wire>, records: &[Record]) -> Result<(), Unheard> {
        let bytes = self.harness.put(Record::encode_all(records))?;
        self.harness.tell(wire, &Deliver { bytes })?;
        self.harness.settle();

        Ok(())
    }

    /// Ends `wire`'s read stream `how`, once what was delivered is read, and settles.
    fn hang(&mut self, wire: ActorRef<Wire>, how: HungUp) -> Result<(), Unheard> {
        self.harness.tell(wire, &Hang { how })?;
        self.harness.settle();

        Ok(())
    }

    /// Connects to `host` with `framing`, carried over a new wire keyed as answered, whose server finishes the
    /// handshake picking HTTP/1.1: the connection, its wire and its wire's key.
    fn open(&mut self, framing: Framing) -> Result<(ActorRef<TlsDialed>, ActorRef<Wire>, u64), Unheard> {
        let asked = self.ask(&Self::connect_to("example.test", framing))?;
        let key = self.next;
        let wire = self.carry()?;
        let _hello = self.written(wire, key)?;
        self.deliver(wire, &[Record::ServerDone { alpn: String::from("http/1.1") }])?;
        let Answered::Yes(Connected::Open { connection, .. }) = self.harness.answer(asked)? else {
            panic!("the connection opened");
        };
        let _finished = self.written(wire, key)?;

        Ok((connection, wire, key))
    }

    /// A reader of `connection`, keyed `key`, with `window` and taking as `taking`, its stream opened and settled.
    fn reader(
        &mut self,
        key: u64,
        connection: ActorRef<TlsDialed>,
        window: u32,
        taking: Taking,
    ) -> Result<ActorRef<Reader>, Unheard> {
        let config = ReaderConfig { from: connection.protocol(), window, taking };
        self.harness.add_root::<Reader>(&key, config)?;
        let reader = keyed(&mut self.harness, key);
        self.harness.settle();

        Ok(reader)
    }
}

/// The root of type `T` keyed `key`, which stands.
fn keyed<T: Actor<Key = u64> + Root>(harness: &mut Harness<Bench>, key: u64) -> ActorRef<T> {
    let path = ActorPath::from_root(&PathSegment::new(T::NAME, &key));
    let Some(seated) = Steps::engine(harness.host()).table().found(&path, Declared::of::<T>().key()) else {
        panic!("the root {} keyed {key} stands", T::NAME);
    };

    ActorRef::found(seated)
}
