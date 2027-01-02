//! Shared real-Wasmtime test harness for `aethereal-daemons` integration tests (ADR-0075).

#![cfg(all(not(target_arch = "wasm32"), feature = "test-guest"))]
#![allow(dead_code, reason = "each integration test binary uses a subset of helpers")]

use aethereal_actor::{
    Actor, ActorRef, Answered, Beginning, Bytes, ErasedActorRef, Fault, ProtocolRef, Refused, Table, Turn, actor,
    path_as,
};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_chassis_headless::scratch::Scratch;
use aethereal_chassis_headless::{FileRoots, Headless};
use aethereal_daemons::{
    BatchResult, ConfigureDaemon, DaemonConfigured, DaemonEntry, DaemonEvent, DaemonId, DaemonList, DaemonPreset,
    DaemonSpec, Daemons, DaemonsControl, DaemonsQuery, DaemonsSettings, DaemonsTools, ListDaemons, RestartDaemon,
    RestartResult, StartBatch, StartDaemon, StartResult, StopDaemon, StopMode, StopResult, SubscribeDaemons,
    UnsubscribeDaemons,
};
use aethereal_data::{ActorPath, Bound, Budget, Json, KeyName, Kind, KindName, Plain, Str, from_bytes, to_bytes};
use aethereal_files::Files;
use aethereal_guest_daemons_sample::{CallerProto, CloseCaller, NoConfig};
use aethereal_library::{BytesPublished, Defaulted, Defaults, Library, PublishBytes};
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Program, Unbuilt};
use aethereal_tools::{CallTool, Called, Caller, ListTools, Sheets, Toolbox, Tools};
use std::sync::Arc;

/// Real compiled WASM module (`v1`) containing all sample daemons and callers.
pub const SAMPLE_WASM: &[u8] = include_bytes!(env!("AETHEREAL_GUEST_DAEMONS_SAMPLE"));

/// Real compiled WASM module (`v2`) with `cfg(daemon_v2)` for hot-upgrade, `ReplaceOffer`, and `OutOfDate` tests.
pub const SAMPLE_WASM_V2: &[u8] = include_bytes!(env!("AETHEREAL_GUEST_DAEMONS_SAMPLE_V2"));

/// Test root capturing `Daemons`'s provided `ProtocolRef<DaemonsControl>` so tests can exercise control requests.
#[derive(Bound)]
#[kind(name = "aether.daemons.test.control_bridge")]
pub struct ControlBridge {
    control: ProtocolRef<DaemonsControl>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "aether.daemons.test.control_bridge_config")]
pub struct ControlBridgeConfig {
    pub control: ProtocolRef<DaemonsControl>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.test.get_control")]
pub struct GetControl;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "aether.daemons.test.control_handle")]
pub struct ControlHandle {
    pub control: ErasedActorRef,
}

#[actor]
impl ControlBridge {
    fn begin(config: ControlBridgeConfig) -> Result<Self, Fault> {
        Ok(Self { control: config.control })
    }

    #[request]
    fn get_control(&mut self, _: GetControl) -> Result<ControlHandle, Fault> {
        Ok(ControlHandle { control: self.control.erase() })
    }
}

impl<H: Host> Bootstrap<H> for ControlBridge {
    const SECTION: &'static str = "test_control_bridge";
    type Settings = ();
    type Needs = (ProtocolRef<DaemonsControl>,);
    type Provides = ();

    async fn bootstrap((): (), (control,): Self::Needs, cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), ControlBridgeConfig { control })?;

        Ok(())
    }
}

/// Test root that spawns guest caller actors (`CallerActor`, `PinHolder`) so tests can observe live reliances.
#[derive(Plain)]
#[kind(name = "aether.daemons.test.caller_host")]
pub struct CallerHost {
    next: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.test.caller_host_config")]
pub struct CallerHostConfig;

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.test.spawn_caller")]
pub struct SpawnCaller {
    pub kind: KindName,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "aether.daemons.test.spawned_caller")]
pub struct SpawnedCaller {
    pub caller: Option<ErasedActorRef>,
}

#[actor(spawns(CallerProto))]
impl CallerHost {
    fn begin(_: CallerHostConfig) -> Result<Self, Fault> {
        Ok(Self { next: 0 })
    }

    #[request]
    fn spawn_caller(&mut self, req: SpawnCaller, turn: &mut Turn<'_, Self>) -> Result<SpawnedCaller, Fault> {
        let slot = self.next;
        self.next += 1;
        let caller = match turn.spawn_named::<CallerProto>(&req.kind, &slot, &NoConfig) {
            Ok(caller) => Some(caller.erase()),
            Err(Refused::Missing(_) | Refused::Incompatible(_) | Refused::NoHead | Refused::KeyTaken) => None,
            Err(_) => None,
        };

        Ok(SpawnedCaller { caller })
    }
}

impl<H: Host> Bootstrap<H> for CallerHost {
    const SECTION: &'static str = "test_caller_host";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), CallerHostConfig)?;

        Ok(())
    }
}

/// Test root subscribed to `DaemonsQuery` that records every [`DaemonEvent`] in arrival order.
#[derive(Plain)]
#[kind(name = "aether.daemons.test.event_observer")]
pub struct EventObserver {
    pub events: Vec<DaemonEvent>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.test.event_observer_config")]
pub struct EventObserverConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.test.drain_events")]
pub struct DrainEvents;

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.test.observed_events")]
pub struct ObservedEvents {
    pub events: Vec<DaemonEvent>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.test.observer_subscription")]
pub enum ObserverSubscription {
    Subscribe,
    Unsubscribe,
}

#[actor(depends(Daemons as DaemonsQuery))]
impl EventObserver {
    fn begin(_: EventObserverConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path_as::<Daemons, DaemonsQuery>(())).send(&SubscribeDaemons)?;

        Ok(Self { events: Vec::new() })
    }

    #[tell]
    fn set_subscription(&mut self, mode: ObserverSubscription, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match mode {
            ObserverSubscription::Subscribe => {
                turn.to(path_as::<Daemons, DaemonsQuery>(())).send(&SubscribeDaemons)?;
            }
            ObserverSubscription::Unsubscribe => {
                turn.to(path_as::<Daemons, DaemonsQuery>(())).send(&UnsubscribeDaemons)?;
            }
        }

        Ok(())
    }

    #[tell]
    fn on_event(&mut self, event: DaemonEvent) -> Result<(), Fault> {
        self.events.push(event);

        Ok(())
    }

    #[request]
    fn drain(&mut self, _: DrainEvents) -> Result<ObservedEvents, Fault> {
        let events = core::mem::take(&mut self.events);

        Ok(ObservedEvents { events })
    }
}

impl<H: Host> Bootstrap<H> for EventObserver {
    const SECTION: &'static str = "test_event_observer";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), EventObserverConfig)?;

        Ok(())
    }
}

/// Ready-to-drive test environment with Wasmtime guest runtime, `Files`, `Library`, `Tools`, `Daemons`,
/// `DaemonsTools`, `ControlBridge`, `CallerHost`, and `EventObserver`.
pub struct Env {
    pub _scratch: Scratch,
    pub harness: Harness<Headless>,
    pub control: ProtocolRef<DaemonsControl>,
}

impl Env {
    /// Boots a fresh engine with the provided [`DaemonsSettings`] without publishing any guest module yet, waiting
    /// until `Library` finishes its initial `Code` scan (via an empty `Defaults` barrier).
    pub fn boot(test_name: &str, settings: DaemonsSettings) -> Result<Self, Unheard> {
        let scratch = Scratch::new(test_name);
        let roots = FileRoots {
            assets: scratch.named("assets"),
            save: scratch.named("save"),
            code: scratch.named("code"),
            cache: scratch.named("cache"),
            readers: 2,
        };

        let program: Program<Headless, _> = Headless::program()
            .with_guests(Arc::new(Runtime::default()))
            .root_with::<Files>(roots)
            .root::<Library>()
            .root::<Tools>()
            .root_with::<Daemons>(settings)
            .root::<Toolbox<(DaemonsTools,), Tools>>()
            .root::<ControlBridge>()
            .root::<CallerHost>()
            .root::<EventObserver>();

        let mut harness = Harness::of(program)?;
        let bridge = harness.root::<ControlBridge>();
        let asked = harness.ask(bridge, &GetControl)?;
        let Answered::Yes(ControlHandle { control }) = harness.answer(asked)? else {
            panic!("ControlBridge must return DaemonsControl handle");
        };
        let control = ProtocolRef::<DaemonsControl>::found(control.seated());

        let mut env = Self { _scratch: scratch, harness, control };
        // Synchronize until `Library` opens after its initial `Code` scan and `Daemons` has registered its hook.
        let library = env.harness.root::<Library>();
        let open = env.harness.ask(library, &Defaults { modules: Vec::new() })?;
        assert!(matches!(env.harness.answer(open)?, Answered::Yes(Defaulted::Taken { published: 0, kept: 0 })));

        Ok(env)
    }

    /// Boots a fresh engine with the provided [`DaemonsSettings`] and publishes `SAMPLE_WASM` (`v1`).
    pub fn with_settings(test_name: &str, settings: DaemonsSettings) -> Result<Self, Unheard> {
        let mut env = Self::boot(test_name, settings)?;
        env.publish_defaults(SAMPLE_WASM)?;

        Ok(env)
    }

    /// Boots a fresh engine with fast manual-control test settings (`autostart: false`) and `SAMPLE_WASM` published.
    ///
    /// The crash window never lapses: this engine runs on real time, so a bounded one would ask each daemon to crash as
    /// often as the test says before a busy machine lets the window pass.
    pub fn new(test_name: &str) -> Result<Self, Unheard> {
        Self::with_settings(
            test_name,
            DaemonsSettings {
                base_backoff_nanos: 10_000_000,
                max_backoff_nanos: 40_000_000,
                crash_window_nanos: u64::MAX,
                most_crashes_in_window: 3,
                autostart: false,
                presets: Default::default(),
            },
        )
    }

    /// Publishes initial `wasm` via `Library::Defaults` and returns the raw [`Defaulted`] answer.
    pub fn publish_defaults_raw(&mut self, wasm: &[u8]) -> Result<Defaulted, Unheard> {
        let library = self.harness.root::<Library>();
        let blob: Bytes = self.harness.put(wasm.to_vec())?;
        let asked = self.harness.ask(library, &Defaults { modules: vec![blob] })?;
        match self.harness.answer(asked)? {
            Answered::Yes(defaulted) => Ok(defaulted),
            Answered::No(why) => panic!("Defaults unanswered: {why:?}"),
        }
    }

    /// Publishes initial `wasm` via `Library::Defaults` and asserts `Defaulted::Taken`.
    pub fn publish_defaults(&mut self, wasm: &[u8]) -> Result<(), Unheard> {
        match self.publish_defaults_raw(wasm)? {
            Defaulted::Taken { .. } => {
                self.harness.step();
                Ok(())
            }
            other => panic!("expected Defaulted::Taken, got {other:?}"),
        }
    }

    /// Publishes one compiled WASM module through `Library::PublishBytes` and returns the raw [`BytesPublished`].
    pub fn publish_bytes_raw(&mut self, wasm: &[u8]) -> Result<BytesPublished, Unheard> {
        let library = self.harness.root::<Library>();
        let blob: Bytes = self.harness.put(wasm.to_vec())?;
        let asked = self.harness.ask(library, &PublishBytes { modules: vec![blob] })?;
        match self.harness.answer(asked)? {
            Answered::Yes(published) => Ok(published),
            Answered::No(why) => panic!("PublishBytes unanswered: {why:?}"),
        }
    }

    /// Publishes one compiled WASM module through `Library::PublishBytes` and settles the step.
    pub fn publish_bytes(&mut self, wasm: &[u8]) -> Result<(), Unheard> {
        match self.publish_bytes_raw(wasm)? {
            BytesPublished::Published { .. } => {
                self.harness.step();
                Ok(())
            }
            other => panic!("expected BytesPublished::Published, got {other:?}"),
        }
    }

    /// Registers or updates a [`DaemonPreset`] via `DaemonsControl::ConfigureDaemon`.
    pub fn configure_daemon(&mut self, kind: KindName, preset: DaemonPreset) -> Result<DaemonConfigured, Unheard> {
        let asked = self.harness.ask(self.control, &ConfigureDaemon { kind, preset })?;
        match self.harness.answer(asked)? {
            Answered::Yes(configured) => Ok(configured),
            Answered::No(why) => panic!("ConfigureDaemon unanswered: {why:?}"),
        }
    }

    /// Sends `StartDaemon` via the capability-gated `DaemonsControl` ref.
    pub fn start_daemon(&mut self, spec: DaemonSpec) -> Result<StartResult, Unheard> {
        let asked = self.harness.ask(self.control, &StartDaemon(spec))?;
        match self.harness.answer(asked)? {
            Answered::Yes(result) => Ok(result),
            Answered::No(why) => panic!("StartDaemon unanswered: {why:?}"),
        }
    }

    /// Sends `StartBatch` via the capability-gated `DaemonsControl` ref.
    pub fn start_batch(&mut self, specs: Vec<DaemonSpec>) -> Result<BatchResult, Unheard> {
        let asked = self.harness.ask(self.control, &StartBatch(specs))?;
        match self.harness.answer(asked)? {
            Answered::Yes(result) => Ok(result),
            Answered::No(why) => panic!("StartBatch unanswered: {why:?}"),
        }
    }

    /// Sends `StopDaemon` via the capability-gated `DaemonsControl` ref.
    pub fn stop_daemon(&mut self, kind: KindName, key: Option<KeyName>, mode: StopMode) -> Result<StopResult, Unheard> {
        let asked = self.harness.ask(self.control, &StopDaemon { kind, key, mode })?;
        match self.harness.answer(asked)? {
            Answered::Yes(result) => Ok(result),
            Answered::No(why) => panic!("StopDaemon unanswered: {why:?}"),
        }
    }

    /// Sends `RestartDaemon` via the capability-gated `DaemonsControl` ref.
    pub fn restart_daemon(
        &mut self,
        kind: KindName,
        key: Option<KeyName>,
        mode: StopMode,
    ) -> Result<RestartResult, Unheard> {
        let asked = self.harness.ask(self.control, &RestartDaemon { kind, key, mode })?;
        match self.harness.answer(asked)? {
            Answered::Yes(result) => Ok(result),
            Answered::No(why) => panic!("RestartDaemon unanswered: {why:?}"),
        }
    }

    /// Queries `ListDaemons` at ambient `path::<Daemons>(())`.
    pub fn list_daemons(&mut self) -> Result<DaemonList, Unheard> {
        let daemons = self.harness.root::<Daemons>();
        let asked = self.harness.ask(daemons, &ListDaemons)?;
        match self.harness.answer(asked)? {
            Answered::Yes(list) => Ok(list),
            Answered::No(why) => panic!("ListDaemons unanswered: {why:?}"),
        }
    }

    /// Parks until `EventObserver` has recorded an event matching `predicate` (pure state read, zero polling race).
    pub fn wait_for_event(&mut self, mut predicate: impl FnMut(&DaemonEvent) -> bool) -> Result<(), Unheard> {
        let observer = self.harness.root::<EventObserver>();
        self.harness.wait_until(|harness| {
            let state = harness.state::<EventObserver>(observer)?;
            Ok(state.events.iter().any(&mut predicate).then_some(()))
        })
    }

    /// Drains all [`DaemonEvent`]s recorded by `EventObserver` so far.
    pub fn drain_events(&mut self) -> Result<Vec<DaemonEvent>, Unheard> {
        let observer = self.harness.root::<EventObserver>();
        let asked = self.harness.ask(observer, &DrainEvents)?;
        match self.harness.answer(asked)? {
            Answered::Yes(ObservedEvents { events }) => Ok(events),
            Answered::No(why) => panic!("EventObserver unanswered: {why:?}"),
        }
    }

    /// Tells `EventObserver` to subscribe to or unsubscribe from `DaemonsQuery` and settles delivery.
    pub fn set_observer_subscription(&mut self, mode: ObserverSubscription) -> Result<(), Unheard> {
        let observer = self.harness.root::<EventObserver>();
        self.harness.tell(observer, &mode)?;
        self.harness.settle();
        Ok(())
    }

    /// Spawns a guest caller (`CallerActor` or `PinHolder`) beneath `CallerHost`.
    pub fn spawn_caller(&mut self, kind: KindName) -> Result<ProtocolRef<CallerProto>, Unheard> {
        let host = self.harness.root::<CallerHost>();
        let asked = self.harness.ask(host, &SpawnCaller { kind })?;
        match self.harness.answer(asked)? {
            Answered::Yes(SpawnedCaller { caller: Some(caller) }) => {
                self.harness.step();
                Ok(ProtocolRef::<CallerProto>::found(caller.seated()))
            }
            other => panic!("failed to spawn guest caller: {other:?}"),
        }
    }

    /// Closes a spawned guest caller and steps until its ending folds into `Table`.
    pub fn close_caller(&mut self, caller: ProtocolRef<CallerProto>) -> Result<(), Unheard> {
        self.harness.tell(caller, &CloseCaller)?;
        self.harness.step();
        self.harness.step();
        self.harness.step();
        Ok(())
    }

    /// Resolves a live actor by its logical binding or concrete [`ActorPath`] as an [`ActorRef<A>`].
    pub fn resolve<A: Actor>(&mut self, actor_path: &ActorPath) -> Option<ActorRef<A>> {
        let table = self.harness.host().engine().table();
        Table::resolve_binding(table, actor_path).or_else(|| Table::resolve(table, actor_path)).map(ActorRef::found)
    }

    /// Lists all tool sheets currently registered in `Tools`.
    pub fn list_tools(&mut self) -> Result<Sheets, Unheard> {
        let tools = self.harness.root::<Tools>();
        let asked = self.harness.ask(tools, &ListTools)?;
        match self.harness.answer(asked)? {
            Answered::Yes(sheets) => Ok(sheets),
            Answered::No(why) => panic!("ListTools unanswered: {why:?}"),
        }
    }

    /// Calls a registered tool by name through `Tools::CallTool` and decodes its typed output.
    pub fn call_tool<I, O>(&mut self, name: &str, input: &I) -> Result<Result<O, Str>, Unheard>
    where
        I: Kind + Plain,
        O: Kind + Plain,
    {
        let sheets = self.list_tools()?;
        let bytes = to_bytes(input).expect("tool input encodes");
        let blob = self.harness.put(bytes)?;
        let tools = self.harness.root::<Tools>();
        let asked = self.harness.ask(
            tools,
            &CallTool { tool: Str::copy_str(name), revision: sheets.revision, input: blob, caller: Caller::Owner },
        )?;
        let Answered::Yes(called) = self.harness.answer(asked)? else {
            panic!("CallTool unanswered for `{name}`");
        };
        match called {
            Called::Output(out) => {
                let raw = self.harness.read(&out).expect("output blob readable").to_vec();
                let decoded = from_bytes::<O>(&raw, &mut Budget::new(1 << 20)).expect("tool output decodes");
                Ok(Ok(decoded))
            }
            Called::Refused(why) => Ok(Err(why)),
            Called::Image { .. } => panic!("unexpected image output from `{name}`"),
        }
    }

    /// Finds an entry in `ListDaemons` by `id`.
    pub fn find_daemon(&mut self, id: &DaemonId) -> Result<Option<DaemonEntry>, Unheard> {
        let list = self.list_daemons()?;
        Ok(list.daemons.into_iter().find(|entry| entry.kind == id.kind && entry.key == id.key))
    }
}

/// Parses a JSON literal into [`Json`] for concise test specs.
pub fn json(text: &str) -> Json {
    Json::parse(text, &mut Budget::new(text.len().saturating_add(1024))).expect("valid test JSON")
}
