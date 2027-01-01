//! Sample dynamic WASM daemons and callers used by `aethereal-daemons` integration tests (ADR-0075).

use aethereal_actor::{
    Answered, Anywhere, Beginning, Fault, Later, Portability, Turn, Upgrade, Upgrades, actor, path, path_as, protocol,
};
#[cfg(daemon_v2)]
use aethereal_actor::{Portable, TakeOverError};
use aethereal_daemons::{DaemonList, Daemons, DaemonsQuery, ListDaemons, Stop, acknowledge_stop};
use aethereal_data::{ActorPath, Bound, Plain, Str, text};
use aethereal_tools::{Call, Called, Offer, Offered, ReplaceOffer, ToolSheet, ToolSpec, Tools};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.sample.no_config")]
pub struct NoConfig;

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.sample.singleton_config")]
pub struct SingletonConfig {
    pub label: Option<Str>,
    pub budget: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.sample.ping")]
pub struct Ping;

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.sample.pong")]
pub struct Pong {
    pub label: Str,
    pub budget: u32,
    pub version: u32,
    pub hits: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.sample.trigger_trap")]
pub struct TriggerTrap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.sample.trigger_fault")]
pub struct TriggerFault;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.sample.trigger_clean_close")]
pub struct TriggerCleanClose;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.sample.refresh_tools")]
pub struct RefreshTools;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.sample.tools_refreshed")]
pub struct ToolsRefreshed {
    pub offered: Offered,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.sample.offer_ctx")]
pub enum OfferCtx {
    Initial,
    Replace,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "aether.daemons.sample.ping_tool_input")]
#[tool(name = "sample_ping", output = Pong, doc = "Pings the sample singleton daemon.")]
pub struct SamplePingTool;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "aether.daemons.sample.ping_v2_tool_input")]
#[tool(name = "sample_ping_v2", output = Pong, doc = "Pings the upgraded v2 sample singleton daemon.")]
pub struct SamplePingV2Tool;

/// Singleton daemon (`parent = Daemons`, `key = ()`) that accepts optional JSON config, offers a direct tool to
/// `Tools`, and supports in-place ADR-0054 upgrade + `Tools::ReplaceOffer` in `cfg(daemon_v2)`.
#[cfg(not(daemon_v2))]
#[derive(Bound, Portability)]
#[kind(name = "aether.daemons.sample.singleton")]
pub struct SingletonDaemon {
    label: Str,
    budget: u32,
    hits: u32,
    pending_refresh: Option<aethereal_actor::Held<ToolsRefreshed>>,
}

#[cfg(daemon_v2)]
#[derive(Bound, Portability)]
#[kind(name = "aether.daemons.sample.singleton")]
pub struct SingletonDaemon {
    label: Str,
    budget: u32,
    hits: u32,
    upgraded_from_v1: bool,
    pending_refresh: Option<aethereal_actor::Held<ToolsRefreshed>>,
}

impl SingletonDaemon {
    const fn version() -> u32 {
        #[cfg(not(daemon_v2))]
        {
            1
        }
        #[cfg(daemon_v2)]
        {
            2
        }
    }

    fn tool_sheets() -> Vec<ToolSheet> {
        #[cfg(not(daemon_v2))]
        {
            vec![ToolSheet::json_spec::<SamplePingTool>()]
        }
        #[cfg(daemon_v2)]
        {
            vec![ToolSheet::json_spec::<SamplePingV2Tool>()]
        }
    }
}

#[actor(parent = Daemons, replaceable, depends(Tools))]
impl SingletonDaemon {
    fn begin(config: SingletonConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let label = config.label.unwrap_or_else(|| Str::from_static("default"));
        let budget = config.budget.unwrap_or(100);
        let offer = Offer { tools: Self::tool_sheets(), worker: turn.me().protocol() };
        turn.to(path::<Tools>(())).ask(&offer, &OfferCtx::Initial)?;

        #[cfg(not(daemon_v2))]
        let state = Self { label, budget, hits: 0, pending_refresh: None };
        #[cfg(daemon_v2)]
        let state = Self { label, budget, hits: 0, upgraded_from_v1: false, pending_refresh: None };

        Ok(state)
    }

    #[tell]
    fn stop(&mut self, _: Stop, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        acknowledge_stop(turn)
    }

    #[request]
    fn ping(&mut self, _: Ping) -> Result<Pong, Fault> {
        self.hits = self.hits.saturating_add(1);

        Ok(Pong { label: self.label.clone(), budget: self.budget, version: Self::version(), hits: self.hits })
    }

    #[tell]
    fn trap(&mut self, _: TriggerTrap) -> Result<(), Fault> {
        panic!("intentional singleton daemon trap");
    }

    #[tell]
    fn fault(&mut self, _: TriggerFault) -> Result<(), Fault> {
        Err(Fault::new(&TriggerFault)?)
    }

    #[tell]
    fn clean_close(&mut self, _: TriggerCleanClose, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }

    #[request]
    fn refresh_tools(&mut self, _: RefreshTools, turn: &mut Turn<'_, Self>) -> Result<Later<ToolsRefreshed>, Fault> {
        let (held, later) = turn.hold();
        self.pending_refresh = Some(held);
        let replace = ReplaceOffer { tools: Self::tool_sheets(), worker: turn.me().protocol() };
        turn.to(path::<Tools>(())).ask(&replace, &OfferCtx::Replace)?;

        Ok(later)
    }

    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Called, Fault> {
        let expected = if Self::version() == 1 {
            "sample_ping"
        } else {
            "sample_ping_v2"
        };
        if call.tool.as_str() != expected {
            return Ok(Called::Refused(text!("unknown tool `{}`", call.tool)));
        }
        self.hits = self.hits.saturating_add(1);
        let pong = Pong { label: self.label.clone(), budget: self.budget, version: Self::version(), hits: self.hits };
        let bytes = aethereal_data::to_bytes(&pong)?;

        Ok(Called::output(turn, bytes))
    }

    #[answer]
    fn offered(
        &mut self,
        (answered, ctx): (Answered<Offered>, OfferCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match ctx {
            OfferCtx::Initial => Ok(()),
            OfferCtx::Replace => {
                let Some(held) = self.pending_refresh.take() else {
                    return Ok(());
                };
                let offered = match answered {
                    Answered::Yes(offered) => offered,
                    Answered::No(_) => Offered::Full,
                };
                turn.answer(held, &ToolsRefreshed { offered })?;

                Ok(())
            }
        }
    }
}

impl Upgrades for SingletonDaemon {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }

    #[cfg(daemon_v2)]
    fn take_over(old: Portable<Self>) -> Result<Self, TakeOverError> {
        let Some(label) = old.form.label? else {
            return Err(TakeOverError::missing("label"));
        };
        let Some(budget) = old.form.budget? else {
            return Err(TakeOverError::missing("budget"));
        };
        let Some(hits) = old.form.hits? else {
            return Err(TakeOverError::missing("hits"));
        };

        Ok(Self { label, budget, hits, upgraded_from_v1: true, pending_refresh: None })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.sample.dep_check")]
pub struct DepCheck;

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.sample.dep_status")]
pub struct DepStatus {
    pub self_hits: u32,
    pub upstream: Pong,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.sample.dep_ctx")]
pub struct DepCtx;

/// Singleton daemon depending on [`SingletonDaemon`].
#[derive(Bound, Portability)]
#[kind(name = "aether.daemons.sample.dependent")]
pub struct DependentDaemon {
    hits: u32,
    pending: Option<aethereal_actor::Held<DepStatus>>,
}

#[actor(parent = Daemons, replaceable, depends(SingletonDaemon))]
impl DependentDaemon {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self { hits: 0, pending: None })
    }

    #[tell]
    fn stop(&mut self, _: Stop, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        acknowledge_stop(turn)
    }

    #[request]
    fn check(&mut self, _: DepCheck, turn: &mut Turn<'_, Self>) -> Result<Later<DepStatus>, Fault> {
        self.hits = self.hits.saturating_add(1);
        let (held, later) = turn.hold();
        self.pending = Some(held);
        turn.to(path::<SingletonDaemon>(())).ask(&Ping, &DepCtx)?;

        Ok(later)
    }

    #[answer]
    fn upstream_pong(
        &mut self,
        (answered, _): (Answered<Pong>, DepCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.pending.take() else {
            return Ok(());
        };
        let upstream = match answered {
            Answered::Yes(pong) => pong,
            Answered::No(why) => Pong { label: text!("unanswered:{why:?}"), budget: 0, version: 0, hits: 0 },
        };
        turn.answer(held, &DepStatus { self_hits: self.hits, upstream })?;

        Ok(())
    }
}

impl Upgrades for DependentDaemon {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

/// Optional configuration for [`LeafDaemon`] allowing tests to trigger a Wave-2 `begin` trap.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.sample.leaf_config")]
pub struct LeafConfig {
    pub fail_in_begin: Option<bool>,
}

/// Third-tier singleton daemon depending on [`DependentDaemon`] (forming `Singleton -> Dependent -> Leaf`).
#[derive(Bound, Portability)]
#[kind(name = "aether.daemons.sample.leaf")]
pub struct LeafDaemon {
    pending: Option<aethereal_actor::Held<DepStatus>>,
}

#[actor(parent = Daemons, replaceable, depends(DependentDaemon))]
impl LeafDaemon {
    fn begin(config: LeafConfig) -> Result<Self, Fault> {
        if config.fail_in_begin.unwrap_or(false) {
            panic!("intentional leaf fail_in_begin trap");
        }

        Ok(Self { pending: None })
    }

    #[tell]
    fn stop(&mut self, _: Stop, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        acknowledge_stop(turn)
    }

    #[request]
    fn check(&mut self, _: DepCheck, turn: &mut Turn<'_, Self>) -> Result<Later<DepStatus>, Fault> {
        let (held, later) = turn.hold();
        self.pending = Some(held);
        turn.to(path::<DependentDaemon>(())).ask(&DepCheck, &DepCtx)?;

        Ok(later)
    }

    #[answer]
    fn upstream_status(
        &mut self,
        (answered, _): (Answered<DepStatus>, DepCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.pending.take() else {
            return Ok(());
        };
        let status = match answered {
            Answered::Yes(status) => status,
            Answered::No(why) => DepStatus {
                self_hits: 0,
                upstream: Pong { label: text!("unanswered:{why:?}"), budget: 0, version: 0, hits: 0 },
            },
        };
        turn.answer(held, &status)?;

        Ok(())
    }
}

impl Upgrades for LeafDaemon {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.sample.instanced_config")]
pub struct InstancedConfig {
    pub tag: Option<Str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.sample.get_identity")]
pub struct GetIdentity;

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.sample.identity")]
pub struct Identity {
    pub key: u64,
    pub generation: u64,
    pub tag: Str,
    pub path: ActorPath,
}

/// Instanced replaceable daemon (`parent = Daemons`, `key = u64`, `replaceable`) reading logical `turn.key()` and
/// concrete `turn.generation()` in `begin`.
#[derive(Plain, Portability)]
#[kind(name = "aether.daemons.sample.instanced")]
pub struct InstancedDaemon {
    key: u64,
    generation: u64,
    tag: Str,
    path: ActorPath,
}

#[actor(parent = Daemons, key = u64, replaceable)]
impl InstancedDaemon {
    fn begin(config: InstancedConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self {
            key: turn.key().unwrap_or(0),
            generation: turn.generation().unwrap_or(0),
            tag: config.tag.unwrap_or_else(|| Str::from_static("untagged")),
            path: turn.path().clone(),
        })
    }

    #[tell]
    fn stop(&mut self, _: Stop, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        acknowledge_stop(turn)
    }

    #[request]
    fn get_identity(&mut self, _: GetIdentity) -> Result<Identity, Fault> {
        Ok(Identity { key: self.key, generation: self.generation, tag: self.tag.clone(), path: self.path.clone() })
    }
}

impl Upgrades for InstancedDaemon {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

/// Daemon that intentionally ignores [`Stop`] to exercise `Unresponsive` vs `StopMode::Force` (`terminate_child`).
#[derive(Plain, Portability)]
#[kind(name = "aether.daemons.sample.wedged")]
pub struct WedgedDaemon;

#[actor(parent = Daemons, replaceable)]
impl WedgedDaemon {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn stop(&mut self, _: Stop) -> Result<(), Fault> {
        // Intentionally ignore graceful shutdown to test grace timeout and forced eviction.
        Ok(())
    }

    #[request]
    fn ping(&mut self, _: Ping) -> Result<Pong, Fault> {
        Ok(Pong { label: Str::from_static("wedged"), budget: 0, version: 1, hits: 1 })
    }
}

impl Upgrades for WedgedDaemon {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.sample.crashy_config")]
pub struct CrashyConfig {
    pub fail_in_begin: Option<bool>,
}

/// Daemon that can trap in `begin`, trap on `TriggerTrap`, or cleanly close on `TriggerCleanClose`.
#[derive(Plain, Portability)]
#[kind(name = "aether.daemons.sample.crashy")]
pub struct CrashyDaemon {
    hits: u32,
}

#[actor(parent = Daemons, replaceable)]
impl CrashyDaemon {
    fn begin(config: CrashyConfig) -> Result<Self, Fault> {
        if config.fail_in_begin.unwrap_or(false) {
            panic!("intentional fail_in_begin trap");
        }

        Ok(Self { hits: 0 })
    }

    #[tell]
    fn stop(&mut self, _: Stop, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        acknowledge_stop(turn)
    }

    #[tell]
    fn trap(&mut self, _: TriggerTrap) -> Result<(), Fault> {
        panic!("intentional crashy daemon trap");
    }

    #[tell]
    fn clean_close(&mut self, _: TriggerCleanClose, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }

    #[request]
    fn ping(&mut self, _: Ping) -> Result<Pong, Fault> {
        self.hits = self.hits.saturating_add(1);

        Ok(Pong { label: Str::from_static("crashy"), budget: 0, version: 1, hits: self.hits })
    }
}

impl Upgrades for CrashyDaemon {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.sample.hold_ping")]
pub struct HoldPing;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.sample.hold_pong")]
pub struct HoldPong {
    pub version: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.sample.set_defer_upgrade")]
pub struct SetDeferUpgrade {
    pub defer: bool,
}

/// Daemon that can defer in-place ADR-0054 upgrades (`Upgrade::Later`) while a holder depends on it, so `ListDaemons`
/// reports `CodeStatus::OutOfDate { running, head, pinned_by }` until deferred upgrade is released.
#[derive(Plain, Portability)]
#[kind(name = "aether.daemons.sample.pinned")]
pub struct PinnedDaemon {
    defer: bool,
}

#[actor(parent = Daemons, replaceable)]
impl PinnedDaemon {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self { defer: false })
    }

    #[tell]
    fn stop(&mut self, _: Stop, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        acknowledge_stop(turn)
    }

    #[tell]
    fn set_defer(&mut self, msg: SetDeferUpgrade) -> Result<(), Fault> {
        self.defer = msg.defer;

        Ok(())
    }

    #[request]
    fn hold_ping(&mut self, _: HoldPing) -> Result<HoldPong, Fault> {
        let version = {
            #[cfg(not(daemon_v2))]
            {
                1
            }
            #[cfg(daemon_v2)]
            {
                2
            }
        };

        Ok(HoldPong { version })
    }

    #[request]
    fn ping(&mut self, _: Ping) -> Result<Pong, Fault> {
        let version = {
            #[cfg(not(daemon_v2))]
            {
                1
            }
            #[cfg(daemon_v2)]
            {
                2
            }
        };

        Ok(Pong { label: Str::from_static("pinned"), budget: 0, version, hits: 1 })
    }
}

impl Upgrades for PinnedDaemon {
    fn upgrade(&self) -> Upgrade {
        if self.defer {
            Upgrade::Later
        } else {
            Upgrade::Now
        }
    }
}

/// Protocol spoken by helper caller actors spawned by tests to hold live reliances on daemons.
#[protocol(CloseCaller)]
pub struct CallerProto;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.sample.close_caller")]
pub struct CloseCaller;

/// Guest actor declaring `depends(SingletonDaemon)` to test `StopMode::Unused` (`InUse { holders }`).
#[derive(Plain, Portability)]
#[kind(name = "aether.daemons.sample.caller")]
pub struct CallerActor;

#[actor(parent = Anywhere, key = u64, depends(SingletonDaemon))]
impl CallerActor {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn close_caller(&mut self, _: CloseCaller, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }
}

impl Upgrades for CallerActor {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

/// Guest actor declaring `depends(PinnedDaemon)` on `v1` (which handles `HoldPing`), pinning `PinnedDaemon` behind
/// `v2` so `ListDaemons` reports `CodeStatus::OutOfDate`.
#[derive(Plain, Portability)]
#[kind(name = "aether.daemons.sample.pin_holder")]
pub struct PinHolder;

#[actor(parent = Anywhere, key = u64, depends(PinnedDaemon))]
impl PinHolder {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn close_caller(&mut self, _: CloseCaller, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }
}

impl Upgrades for PinHolder {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.sample.query_daemons_now")]
pub struct QueryDaemonsNow;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.sample.query_ctx")]
pub struct QueryCtx;

/// Guest daemon declaring `depends(Daemons as DaemonsQuery)` to verify ambient read-only query access from WASM.
#[derive(Bound, Portability)]
#[kind(name = "aether.daemons.sample.query_guest")]
pub struct QueryGuest {
    pending: Option<aethereal_actor::Held<DaemonList>>,
}

#[actor(parent = Daemons, replaceable, depends(Daemons as DaemonsQuery))]
impl QueryGuest {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self { pending: None })
    }

    #[tell]
    fn stop(&mut self, _: Stop, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        acknowledge_stop(turn)
    }

    #[request]
    fn query_now(&mut self, _: QueryDaemonsNow, turn: &mut Turn<'_, Self>) -> Result<Later<DaemonList>, Fault> {
        let (held, later) = turn.hold();
        self.pending = Some(held);
        turn.to(path_as::<Daemons, DaemonsQuery>(())).ask(&ListDaemons, &QueryCtx)?;

        Ok(later)
    }

    #[answer]
    fn got_list(
        &mut self,
        (answered, _): (Answered<DaemonList>, QueryCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.pending.take() else {
            return Ok(());
        };
        let list = match answered {
            Answered::Yes(list) => list,
            Answered::No(_) => DaemonList { daemons: Vec::new() },
        };
        turn.answer(held, &list)?;

        Ok(())
    }
}

impl Upgrades for QueryGuest {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

/// Actor with `parent = Daemons` that omits `Supervised` (`Stop`), to test `StartRefused::NotSupervised`.
#[derive(Plain, Portability)]
#[kind(name = "aether.daemons.sample.unsupervised")]
pub struct UnsupervisedActor;

#[actor(parent = Daemons, replaceable)]
impl UnsupervisedActor {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }
}

impl Upgrades for UnsupervisedActor {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

/// Actor with `parent = Daemons` speaking [`Supervised`] but omitting `replaceable`, to test
/// `StartRefused::NotReplaceable`.
#[derive(Plain, Portability)]
#[kind(name = "aether.daemons.sample.permanent")]
pub struct PermanentDaemon;

#[actor(parent = Daemons)]
impl PermanentDaemon {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn stop(&mut self, _: Stop, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        acknowledge_stop(turn)
    }
}

impl Upgrades for PermanentDaemon {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

/// Actor that speaks `Supervised` but declares `parent = Anywhere`, to test `StartRefused::WrongParent`.
#[derive(Plain, Portability)]
#[kind(name = "aether.daemons.sample.wrong_parent")]
pub struct WrongParentActor;

#[actor(parent = Anywhere, replaceable)]
impl WrongParentActor {
    fn begin(_: NoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn stop(&mut self, _: Stop, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        acknowledge_stop(turn)
    }
}

impl Upgrades for WrongParentActor {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }
}

#[cfg(not(daemon_v2))]
aethereal_actor::guest!(
    SingletonDaemon,
    DependentDaemon,
    LeafDaemon,
    InstancedDaemon,
    WedgedDaemon,
    CrashyDaemon,
    PinnedDaemon,
    CallerActor,
    PinHolder,
    QueryGuest,
    PermanentDaemon,
    UnsupervisedActor,
    WrongParentActor
);

#[cfg(daemon_v2)]
aethereal_actor::guest!(
    SingletonDaemon,
    DependentDaemon,
    LeafDaemon,
    InstancedDaemon,
    WedgedDaemon,
    CrashyDaemon,
    PinnedDaemon,
    CallerActor,
    PinHolder,
    QueryGuest,
    PermanentDaemon,
    UnsupervisedActor,
    WrongParentActor
);
