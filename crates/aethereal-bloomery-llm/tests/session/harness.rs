//! The journal, the driver, and the reactors' root on one harness's engine, every job run inline as it is handed out
//! and every compiler's blocking turn pumped as the engine settles, over the journal's in-memory vault and executors
//! that replay each program run, view, and reaction through its guest's own runner, a fresh one at each call: a guest's
//! runner is held on one thread, and a run, a view, or a suspended reaction travels between threads. What the executors
//! know is fixed as they are made, so they hold no lock.
//!
//! An engine made [`Engine::with_https`] also runs `Tcp`, the HTTP root, `Tls`, and the outbound HTTPS effect's
//! handler, its connections carried over wires whose server the test plays with scripted records, as the handler's own
//! tests carry them, and its secrets lent from a store the test hands it (ADR-0036, ADR-0066, ADR-0067).

use crate::programs::{anthropic_bundle, providers_bundle, tools_bundle};
use aethereal_actor::{
    Actor, ActorRef, Answered, Cancels, Declared as DeclaredActor, Root, Service, Services, Table, WallTime,
};
use aethereal_bloomery_effects::https::{HttpsEffects, HttpsEffectsConfig};
use aethereal_bloomery_journal::memory::Memory;
use aethereal_bloomery_journal::{
    Append, Appended, ArtifactRead, Batch, Blob, Cause, EntriesRead, Entry, Head, Journal, JournalSettings, Journaled,
    ReadArtifact, ReadEntries, Ref, Seq, Symbol, Vault,
};
use aethereal_bloomery_llm::{SessionAnswer, SessionQuery, SessionReactor, SessionView};
use aethereal_bloomery_program::{
    CompiledProgramBundle, Declared, Driver, DriverSettings, ExecutionLimits, ExecutionStep, Executor, FaultReason,
    ProgramBundleCode, ProgramCompiler, ResumeInput, Run, StartRequest, Step, Suspended, SuspendedRun, decode,
};
use aethereal_bloomery_reactor::section::reactor::DeclaredReactor;
use aethereal_bloomery_reactor::section::view::DeclaredView;
use aethereal_bloomery_reactor::section::{reactor, view};
use aethereal_bloomery_reactor::{
    CompiledReactorBundle, CompiledViewBundle, LiveFold, LiveQuery, LiveSnapshot, LiveView, OpenedView, QueryView,
    REACTOR_SECTION_NAME, ReactionLimits, Reactor, ReactorBundleCode, ReactorCompiler, ReactorExecutionStep,
    ReactorExecutor, ReactorFaultReason, ReactorRef, ReactorResume, ReactorRun, ReactorSet, ReactorSettings,
    ReactorStart, Reactors, SubscriptionSet, SuspendedReaction, SuspendedReactor, VIEW_SECTION_NAME, View,
    ViewBundleCode, ViewCompiler, ViewExecutor, ViewFaultReason, ViewFoldResume, ViewFoldStep, ViewInstance,
    ViewLimits, ViewName, ViewQueried, ViewQueryReply, ViewRef, ViewRun, matches_subscriptions,
};
use aethereal_data::{
    ActorPath, Bare, Budget, Decode, Digest, Encode, Kind, KindId, PathSegment, Reader, Str, Writer, bounded,
    from_bytes, text, to_bytes,
};
use aethereal_http::{Http, HttpSettings};
use aethereal_secrets::SecretStore;
use aethereal_substrate::harness::{Harness, Jobbed, Requested, Steps, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Inline, Unbuilt};
use aethereal_tcp::{Connect as TcpConnect, SocketAddress, Tcp, TcpConfig};
use aethereal_tls::scripted::{Carrying, Deliver, Record, ScriptedConnector, Wire, WireConfig};
use aethereal_tls::{Carried, Tls, TlsConfig, TlsConnector, TlsSettings};
use std::collections::BTreeMap;
use std::sync::Arc;

desk!(
    /// A desk that keeps nothing: its jobs are run by the runner the test sets on its engine.
    struct Desk(());
);

/// The journal begun as a host begins it.
impl Bootstrap<Desk> for Journal {
    const SECTION: &'static str = "journal";
    type Settings = JournalSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: JournalSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Desk, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), settings.config())?;

        Ok(())
    }
}

/// The driver begun as a host begins it, handed a compiler over the [`Guests`]' executor.
impl Bootstrap<Desk> for Driver {
    const SECTION: &'static str = "driver";
    type Settings = DriverSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: DriverSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Desk, Self>,
    ) -> Result<(), Unbuilt> {
        let config = settings.config().map_err(|unfit| Unbuilt::Failed(Box::new(unfit)))?;
        let compiler = cx.hand(ProgramCompiler::new(Arc::new(Guests::new())));
        cx.begin(&(), config.with_compiler(compiler))?;

        Ok(())
    }
}

/// The reactors' root begun as a host begins it, handed compilers over the [`Guests`]' executors.
impl Bootstrap<Desk> for Reactors {
    const SECTION: &'static str = "reactors";
    type Settings = ReactorSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: ReactorSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Desk, Self>,
    ) -> Result<(), Unbuilt> {
        let config = settings.config().map_err(|unfit| Unbuilt::Failed(Box::new(unfit)))?;
        let guests = Arc::new(Guests::new());
        let views = cx.hand(ViewCompiler::new(Arc::clone(&guests) as Arc<dyn ViewExecutor>));
        let reactors = cx.hand(ReactorCompiler::new(guests));
        cx.begin(&(), config.with_compilers(views, reactors))?;

        Ok(())
    }
}

/// The wall time an engine starts at.
pub const NOW: WallTime = WallTime::from_millis(1_700_000_000_000);

/// A view and a reactor bundle's code: the guests it declares, by its digest.
struct Guests {
    programs: BTreeMap<Digest, &'static [&'static Declared]>,
    view: &'static DeclaredView,
    reactor: &'static DeclaredReactor,
}

/// The view bundle's guests.
const VIEWS: &[&DeclaredView] = &[&DeclaredView::of::<SessionView>()];
/// The reactor bundle's guests.
const REACTORS: &[&DeclaredReactor] = &[&DeclaredReactor::of::<SessionReactor>()];

/// The bundle holding [`SessionView`].
pub fn view_bundle() -> Blob {
    const ROOM: usize = view::room(VIEWS);
    const LEN: usize = view::len::<ROOM>(VIEWS);
    static SECTION: [u8; LEN] = view::bytes::<LEN, ROOM>(VIEWS);
    Blob(module(VIEW_SECTION_NAME, &SECTION))
}

/// The bundle holding [`SessionReactor`].
pub fn reactor_bundle() -> Blob {
    const ROOM: usize = reactor::room(REACTORS);
    const LEN: usize = reactor::len::<ROOM>(REACTORS);
    static SECTION: [u8; LEN] = reactor::bytes::<LEN, ROOM>(REACTORS);
    Blob(module(REACTOR_SECTION_NAME, &SECTION))
}

/// `value` in unsigned LEB128, in the 5 bytes a section's size of any length fits.
fn leb(value: u32) -> Vec<u8> {
    (0..5)
        .map(|group| {
            let low = u8::try_from((value >> (7 * group)) & 0x7f).unwrap_or(0);
            let more = if group < 4 {
                0x80
            } else {
                0
            };
            low | more
        })
        .collect()
}

/// A module of version 1 holding one custom section named `name` holding `payload`: what a host reads a bundle's
/// declarations from.
pub fn module(name: &str, payload: &[u8]) -> Vec<u8> {
    let name_length = u8::try_from(name.len()).unwrap_or(u8::MAX);
    let contents = [vec![name_length], name.as_bytes().to_vec(), payload.to_vec()].concat();
    let size = u32::try_from(contents.len()).unwrap_or(u32::MAX);

    [b"\0asm\x01\0\0\0".to_vec(), vec![0], leb(size), contents].concat()
}

/// The reference a batch gives `value`.
pub fn reference<K: Kind + Encode<Journaled>>(value: &K) -> Ref<K> {
    let Ok(reference) = Batch::new().stage(value) else {
        panic!("a value stages");
    };
    reference
}

impl Guests {
    /// Every bundle of the tests.
    fn new() -> Self {
        let programs = [tools_bundle(), providers_bundle(), anthropic_bundle()]
            .into_iter()
            .map(|(blob, declared)| (reference(&blob).digest(), declared));
        let [view] = VIEWS else {
            panic!("the view bundle holds one view");
        };
        let [reactor] = REACTORS else {
            panic!("the reactor bundle holds one reactor");
        };

        Self { programs: programs.collect(), view, reactor }
    }
}

/// A run suspended: what it was started on, and each answer it was resumed with since.
struct ProgramReplay {
    declared: &'static Declared,
    request: StartRequest,
    answers: Vec<ResumeInput>,
}

impl ProgramReplay {
    /// Replays the run, and answers with its step, suspending it again when it waits.
    fn step(self) -> ExecutionStep {
        let mut run = Run::new();
        let mut step = self.declared.start(&mut run, self.request.input_ref, &self.request.input_bytes);
        for answer in &self.answers {
            step = run.resume(answer.clone());
        }

        match step {
            Step::Read(targets) => ExecutionStep::NeedRead { run: SuspendedRun::new(self), targets },
            Step::Effect(call) => ExecutionStep::NeedEffect { run: SuspendedRun::new(self), call },
            Step::Done { result, batch } => ExecutionStep::Done { result, batch },
            Step::Fault(detail) => ExecutionStep::Fault { reason: FaultReason::Failed, detail },
        }
    }
}

impl Suspended for ProgramReplay {
    fn resume(mut self: Box<Self>, input: ResumeInput, _: &dyn Cancels) -> ExecutionStep {
        self.answers.push(input);
        self.step()
    }
}

/// A program bundle's code: its programs.
struct ProgramCode(&'static [&'static Declared]);

impl CompiledProgramBundle for ProgramCode {
    fn start(&self, request: StartRequest, _: ExecutionLimits, _: &dyn Cancels) -> ExecutionStep {
        let Some(&declared) = self.0.iter().find(|declared| declared.name() == request.name) else {
            return ExecutionStep::Fault { reason: FaultReason::UnknownProgram, detail: text!("no such program") };
        };

        ProgramReplay { declared, request, answers: Vec::new() }.step()
    }
}

impl Executor for Guests {
    fn compile(&self, bundle_digest: Digest, _: &[u8]) -> Result<ProgramBundleCode, Str> {
        let programs = self.programs.get(&bundle_digest).ok_or_else(|| text!("unknown program bundle"))?;

        Ok(ProgramBundleCode::new(ProgramCode(programs)))
    }
}

/// One call that changed a view.
enum ViewCall {
    Fold(Vec<Entry>),
    Resume(ViewFoldResume),
}

/// A view as each call has left it, replayed through a fresh runner.
struct ViewReplay {
    declared: &'static DeclaredView,
    calls: Vec<ViewCall>,
}

impl ViewReplay {
    /// The view, as its calls so far left it.
    fn rebuilt(&self) -> ViewRun {
        let mut run = self.declared.open();
        for call in &self.calls {
            let _ = match call {
                ViewCall::Fold(entries) => run.fold_batch(entries.clone()),
                ViewCall::Resume(input) => run.resume(input.clone()),
            };
        }
        run
    }

    /// The view's step on `call`, which it then keeps.
    fn call(&mut self, call: ViewCall) -> LiveFold {
        let mut run = self.rebuilt();
        let step = match &call {
            ViewCall::Fold(entries) => run.fold_batch(entries.clone()),
            ViewCall::Resume(input) => run.resume(input.clone()),
        };
        self.calls.push(call);

        match step {
            ViewFoldStep::Read(targets) => LiveFold::Read(targets),
            ViewFoldStep::ReadSchema(kind_id) => LiveFold::ReadSchema(kind_id),
            ViewFoldStep::Done => LiveFold::Done,
            ViewFoldStep::Fault { entry, detail } => LiveFold::Fault { reason: ViewFaultReason::Failed, entry, detail },
        }
    }
}

impl LiveView for ViewReplay {
    fn fold_batch(&mut self, entries: Vec<Entry>, _: &dyn Cancels) -> LiveFold {
        self.call(ViewCall::Fold(entries))
    }

    fn resume(&mut self, input: ViewFoldResume, _: &dyn Cancels) -> LiveFold {
        self.call(ViewCall::Resume(input))
    }

    fn query(&mut self, query: &[u8], _: &dyn Cancels) -> LiveQuery {
        LiveQuery::Reply(self.rebuilt().query(query))
    }

    fn snapshot(&mut self, _: &dyn Cancels) -> LiveSnapshot {
        self.rebuilt().snapshot().map_or(LiveSnapshot::Unavailable, LiveSnapshot::Snapshot)
    }

    fn restore(&mut self, bytes: &[u8], _: &dyn Cancels) -> Result<(), aethereal_bloomery_program::FaultError> {
        self.rebuilt().restore(bytes)
    }
}

/// The view bundle's code.
struct ViewCode(&'static DeclaredView);

impl CompiledViewBundle for ViewCode {
    fn open(&self, name: ViewName, _: ViewLimits, _: &dyn Cancels) -> OpenedView {
        if self.0.name() != name {
            return OpenedView::Fault { reason: ViewFaultReason::UnknownView, detail: text!("no such view") };
        }

        OpenedView::Ready(ViewInstance::new(ViewReplay { declared: self.0, calls: Vec::new() }))
    }
}

impl ViewExecutor for Guests {
    fn compile(&self, _: Digest, _: &[u8]) -> Result<ViewBundleCode, Str> {
        Ok(ViewBundleCode::new(ViewCode(self.view)))
    }
}

/// A suspended reaction: what it was started on, and each answer it was resumed with since.
struct ReactionReplay {
    declared: &'static DeclaredReactor,
    entry: Entry,
    answers: Vec<ReactorResume>,
}

impl ReactionReplay {
    /// Replays the reaction, and answers with its step, suspending it again when it waits.
    fn step(self) -> ReactorExecutionStep {
        let mut run = ReactorRun::new();
        let mut step = self.declared.start(&mut run, self.entry.clone());
        for answer in &self.answers {
            step = run.resume(answer.clone());
        }

        ReactorExecutionStep::of_guest(step, move || SuspendedReaction::new(self))
    }
}

impl SuspendedReactor for ReactionReplay {
    fn resume(mut self: Box<Self>, input: &ReactorResume, _: &dyn Cancels) -> ReactorExecutionStep {
        self.answers.push(input.clone());
        self.step()
    }
}

/// The reactor bundle's code.
struct ReactorCode(&'static DeclaredReactor);

impl CompiledReactorBundle for ReactorCode {
    fn start(&self, request: ReactorStart, _: ReactionLimits, _: &dyn Cancels) -> ReactorExecutionStep {
        if self.0.name() != request.name {
            return ReactorExecutionStep::Fault {
                reason: ReactorFaultReason::UnknownReactor,
                detail: text!("no such reactor"),
            };
        }

        ReactionReplay { declared: self.0, entry: request.entry, answers: Vec::new() }.step()
    }
}

impl ReactorExecutor for Guests {
    fn compile(&self, _: Digest, _: &[u8]) -> Result<ReactorBundleCode, Str> {
        Ok(ReactorBundleCode::new(ReactorCode(self.reactor)))
    }
}

/// An engine running the journal, the driver, and the reactors' root with the session's view and reactor deployed.
pub struct Engine {
    harness: Harness<Desk>,
    wires: u64,
}

/// Where each wire the test carries reached.
const PEER: SocketAddress = SocketAddress::V4 { octets: [192, 0, 2, 7], port: 443 };

impl Engine {
    /// An engine over a fresh vault at [`NOW`], the session's view and reactor deployed.
    pub fn new() -> Result<Self, Unheard> {
        Self::deployed(Self::harness(Services::none())?)
    }

    /// An engine as [`Engine::new`] makes, also serving outbound HTTPS, with the secrets `secrets` keeps.
    pub fn with_https(secrets: Arc<dyn SecretStore>) -> Result<Self, Unheard> {
        let connector: Arc<dyn TlsConnector> = Arc::new(ScriptedConnector::new());
        let services = Services::none().with::<dyn SecretStore>(secrets).with::<dyn TlsConnector>(connector);
        let mut harness = Self::harness(services)?;
        let tcp = TcpConfig {
            interface: bounded!("127.0.0.1"),
            most_listeners: 1,
            most_connections: 4,
            most_unsent_bytes: 1 << 20,
        };
        harness.add_root::<Tcp>(&(), tcp)?;
        harness.add_root::<Http>(&(), HttpSettings::default())?;
        let tls = TlsConfig::carried(TlsSettings::default(), harness.protocol::<Carrying>());
        harness.add_root::<Tls>(&(), tls)?;
        harness.add_root::<HttpsEffects>(&(), HttpsEffectsConfig)?;

        Self::deployed(harness)
    }

    /// A harness running the journal, the driver, and the reactors' root at [`NOW`], its jobs served `services`
    /// beside the guests' own.
    fn harness(services: Services) -> Result<Harness<Desk>, Unheard> {
        let vault: Arc<dyn Vault> = Arc::new(Memory::default());
        let services = Service::<dyn Vault>::of(vault).added_to(services);
        let journal = JournalSettings {
            most_artifact_bytes: 1 << 20,
            most_batch_events: 64,
            most_read_entries: 64,
            ..JournalSettings::default()
        };
        let reactors = ReactorSettings::default();
        let program = Desk::program()
            .with_cycle::<()>()
            .root_with::<Journal>(journal)
            .root_with::<Driver>(DriverSettings::default())
            .root_with::<Reactors>(reactors);
        let mut harness = Harness::of(program)?;
        harness.set_wall_time(NOW);
        Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
        Steps::engine(harness.host()).record_jobs();

        Ok(harness)
    }

    /// An engine of `harness`, settled, the session's view and reactor deployed.
    fn deployed(harness: Harness<Desk>) -> Result<Self, Unheard> {
        let mut engine = Self { harness, wires: 0 };
        engine.settle();
        engine.commit(&deployment())?;

        Ok(engine)
    }

    /// Sets the wall time the driver's clock reads.
    pub fn set_wall_time(&mut self, wall_time: WallTime) {
        self.harness.set_wall_time(wall_time);
    }

    /// Appends `batch` at the head as it is, which commits, and steps until nothing is left to run.
    pub fn commit(&mut self, batch: &Batch) -> Result<(), Unheard> {
        let journal = self.harness.root::<Journal>();
        let expect_head = self.log()?.last().map_or(Seq::ZERO, |entry| entry.seq);
        let batch = self.harness.put(to_bytes(batch)?)?;
        let asked = self.harness.ask(journal, &Append { expect_head, batch })?;
        let Answered::Yes(appended) = self.harness.answer(asked)? else {
            panic!("the journal answers every append");
        };
        assert!(matches!(appended, Appended::Committed { .. }), "the batch commits, not {appended:?}");
        self.settle();

        Ok(())
    }

    /// Commits a batch of the seeded events `events`.
    pub fn seed<K: Kind + Encode<Journaled>>(&mut self, events: &[K]) -> Result<(), Unheard> {
        let mut batch = Batch::new();
        for event in events {
            assert_eq!(batch.event(event, Cause::Seed), Ok(()));
        }
        self.commit(&batch)
    }

    /// Steps until nothing is left to run, pumping each compiler's blocking turn. A job run inline finishes into the
    /// engine's feed, which only the next step brings: so it settles again until a settle hands out no job.
    fn settle(&mut self) {
        loop {
            self.harness.settle_blocking();
            let started = Steps::engine(self.harness.host())
                .take_jobbed()
                .into_iter()
                .any(|jobbed| matches!(jobbed, Jobbed::Started { .. }));
            if !started {
                return;
            }
        }
    }

    /// Plays the server of the next connection the engine dials: carries it over a wire of its own, completes its
    /// handshake, reads the request written on it, and answers it with `response`, an HTTP/1.1 response whole. Answers
    /// with the server dialed, its host and port, and the request's text, head and body.
    pub fn serve(&mut self, response: &[u8]) -> Result<((String, u16), String), Unheard> {
        let dial: Requested<TcpConnect> = self.harness.asked()?;
        let dialed = (dial.request.host.to_string(), dial.request.port);
        let key = self.wires;
        self.wires += 1;
        self.harness.add_root::<Wire>(&key, WireConfig)?;
        let wire = self.keyed::<Wire>(key);
        self.harness.reply(dial, &Carried { transport: Wire::transport(wire), peer: PEER })?;
        self.deliver(wire, &[Record::ServerDone { alpn: String::from("http/1.1") }])?;
        let written = self.harness.state(wire)?.written().to_vec();
        let Ok(records) = Record::decode_all(&written) else {
            panic!("whole records were written");
        };
        let sent: Vec<u8> = records
            .into_iter()
            .flat_map(|record| match record {
                Record::Data(bytes) => bytes,
                _ => Vec::new(),
            })
            .collect();
        self.deliver(wire, &[Record::Data(response.to_vec())])?;

        Ok((dialed, String::from_utf8_lossy(&sent).into_owned()))
    }

    /// Delivers `records` over `wire`, and settles.
    fn deliver(&mut self, wire: ActorRef<Wire>, records: &[Record]) -> Result<(), Unheard> {
        let bytes = self.harness.put(Record::encode_all(records))?;
        self.harness.tell(wire, &Deliver { bytes })?;
        self.settle();

        Ok(())
    }

    /// The root of type `T` keyed `key`, which stands.
    fn keyed<T: Actor<Key = u64> + Root>(&mut self, key: u64) -> ActorRef<T> {
        let path = ActorPath::from_root(&PathSegment::new(T::NAME, &key));
        let Some(seated) = Steps::engine(self.harness.host()).table().found(&path, DeclaredActor::of::<T>().key())
        else {
            panic!("the root {} keyed {key} stands", T::NAME);
        };

        ActorRef::found(seated)
    }

    /// Every entry of the log.
    pub fn log(&mut self) -> Result<Vec<Entry>, Unheard> {
        let journal = self.harness.root::<Journal>();
        let mut entries: Vec<Entry> = Vec::new();
        loop {
            let since = entries.last().map_or(Seq::ZERO, |entry| entry.seq);
            let asked = self.harness.ask(journal, &ReadEntries { since, limit: 64 })?;
            let Answered::Yes(EntriesRead::Read { entries: page, .. }) = self.harness.answer(asked)? else {
                panic!("the journal reads its log");
            };
            let bytes = self.harness.read(&page).map(<[u8]>::to_vec).unwrap_or_default();
            let page = from_bytes::<Vec<Entry>>(&bytes, &mut Budget::new(1 << 24))?;
            if page.is_empty() {
                return Ok(entries);
            }
            entries.extend(page);
        }
    }

    /// The events of `K` in the log, each with its entry.
    pub fn events<K: Kind + Decode<Journaled>>(&mut self) -> Result<Vec<(Entry, K)>, Unheard> {
        Ok(events_in(&self.log()?))
    }

    /// The artifact `reference` names, as the journal keeps it.
    pub fn artifact<K: Kind + Decode<Journaled>>(&mut self, reference: Ref<K>) -> Result<K, Unheard> {
        let journal = self.harness.root::<Journal>();
        let asked = self.harness.ask(journal, &ReadArtifact { digest: reference.digest() })?;
        let Answered::Yes(ArtifactRead::Found { kind_id, payload, .. }) = self.harness.answer(asked)? else {
            panic!("the journal keeps the artifact");
        };
        assert_eq!(kind_id, KindId::of::<K>(), "the artifact is of the kind its reference says");
        let bytes = self.harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default();
        let Ok(artifact) = decode::<K>(&bytes) else {
            panic!("the artifact reads");
        };

        Ok(artifact)
    }

    /// The bare bytes the live session view answers `query` with.
    pub fn ask_bytes(&mut self, query: &SessionQuery) -> Result<Vec<u8>, Unheard> {
        let reactors = self.harness.root::<Reactors>();
        let query = self.harness.put(bare(query))?;
        let asked = self.harness.ask(reactors, &QueryView { view: SessionView::NAME, query })?;
        self.settle();
        let Answered::Yes(ViewQueried::Answer { kind_key, kind_id, payload }) = self.harness.answer(asked)? else {
            panic!("the session view answers every query");
        };
        assert_eq!(kind_key, SessionAnswer::KEY);
        assert_eq!(kind_id, KindId::of::<SessionAnswer>());

        Ok(self.harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default())
    }

    /// What the live session view answers `query`.
    pub fn ask(&mut self, query: &SessionQuery) -> Result<SessionAnswer, Unheard> {
        Ok(unbare(&self.ask_bytes(query)?))
    }
}

/// The events of `K` in `entries`, each with its entry.
pub fn events_in<K: Kind + Decode<Journaled>>(entries: &[Entry]) -> Vec<(Entry, K)> {
    entries
        .iter()
        .filter(|entry| entry.kind_key == K::KEY)
        .filter_map(|entry| Some((entry.clone(), decode::<K>(&entry.payload).ok()?)))
        .collect()
}

/// The bare bytes the session view answers `query` with, folded afresh from `entries` alone, as a host replaying the
/// log rebuilds it.
pub fn replayed(entries: &[Entry], query: &SessionQuery) -> Vec<u8> {
    let subscribed: Vec<Entry> = entries
        .iter()
        .filter(|entry| matches_subscriptions(entry, <SessionView as View>::Subscribes::SUBSCRIPTIONS))
        .cloned()
        .collect();
    let mut run = DeclaredView::of::<SessionView>().open();
    assert!(matches!(run.fold_batch(subscribed), ViewFoldStep::Done), "the view folds the log");
    let ViewQueryReply::Answer { payload, .. } = run.query(&bare(query)) else {
        panic!("the view answers");
    };

    payload
}

/// `value`'s bare bytes: a view's query and answer as they cross into and out of its module.
fn bare<T: Encode<Bare>>(value: &T) -> Vec<u8> {
    let mut out = Writer::<Bare>::new(());
    assert_eq!(value.encode(&mut out), Ok(()));
    out.into_bytes()
}

/// The `T` the bare bytes `bytes` hold.
pub fn unbare<T: Decode<Bare>>(bytes: &[u8]) -> T {
    let mut budget = Budget::new(bytes.len().saturating_mul(64).max(1024));
    let mut reader = Reader::<Bare>::new(bytes, &mut budget, ());
    let Ok(value) = T::decode(&mut reader) else {
        panic!("the bare bytes read");
    };
    value
}

/// A batch deploying the session's view and reactor through the reactors' default head.
fn deployment() -> Batch {
    let mut batch = Batch::new();
    let staged = batch.stage(&view_bundle()).and_then(|views| Ok((views, batch.stage(&reactor_bundle())?)));
    let Ok((views, reactors)) = staged else {
        panic!("the bundles stage");
    };
    let mut set = ReactorSet::default();
    set.views.insert(SessionView::NAME, ViewRef { bundle: views, name: SessionView::NAME });
    set.reactors.insert(SessionReactor::NAME, ReactorRef::of::<SessionReactor>(reactors));
    let Ok(set) = batch.stage(&set) else {
        panic!("the set stages");
    };
    let head = Head::<ReactorSet>::new(Symbol::new("reactors/active"));
    assert_eq!(batch.event(&head.move_to(set).into_event(), Cause::Seed), Ok(()));

    batch
}
