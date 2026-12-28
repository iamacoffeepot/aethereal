//! Offer-only live stage tool registry hosted by [`StageBus`](crate::StageBus).
//!
//! Stage guests remain at `CapabilityTier::Standard`: they never depend on `aether.tools` or `aether.mcp` and can
//! only offer tools scoped to their own `stage_id` through [`StageBus`](crate::StageBus). Subscribers receive live
//! [`StageToolsChanged`] snapshots on initial subscription, hot-reload replacement, explicit withdrawal, and
//! automatic worker-end cleanup.

use crate::is_void_stage;
use aethereal_actor::{Ended, Fault, ProtocolRef, Receives, Speaks, Subscribers, Turn};
use aethereal_data::{Bound, Plain, Str, text};
use aethereal_tools::{Offered, Table, ToolSheet, Tooling};
use std::collections::BTreeMap;

/// Maximum number of live tools one stage may offer simultaneously.
pub const MAX_STAGE_TOOLS_PER_STAGE: usize = 64;

/// Built-in stage-scoped discovery and dispatch tool names reserved by Bloomery's ACP bridge.
pub const RESERVED_STAGE_TOOL_NAMES: &[&str] = &["list_stage_tools", "call_stage_tool"];

/// Live worker endpoint currently serving one stage's offered tools.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.stage.tool_worker")]
pub enum StageToolWorker {
    /// No active worker is offering tools for this stage.
    #[default]
    Absent,
    /// Active stage actor speaking [`Tooling`].
    Active(ProtocolRef<Tooling>),
}

/// Registers or atomically replaces the live tools offered by `stage_id` on [`StageBus`](crate::StageBus).
///
/// Stages send this from `begin` and `upgrade` (or on mode changes). Answered with [`StageToolsOffered`].
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.stage.offer_tools")]
pub struct OfferStageTools {
    pub stage_id: Str,
    pub tools: Vec<ToolSheet>,
    pub worker: ProtocolRef<Tooling>,
}

/// Answer to [`OfferStageTools`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.tools_offered")]
pub enum StageToolsOffered {
    /// Tools validated and stored atomically under monotonically increasing `revision`.
    Accepted { revision: u64 },
    /// Offer rejected without changing the existing registered tools for this stage.
    Refused(Str),
}

/// Explicitly withdraws all live tools currently offered by `stage_id`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.withdraw_tools")]
pub struct WithdrawStageTools {
    pub stage_id: Str,
}

/// Subscribes the sender to live [`StageToolsChanged`] updates for `stage_id` alone.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.subscribe_tools")]
pub struct SubscribeStageTools {
    pub stage_id: Str,
}

/// Unsubscribes the sender from [`StageToolsChanged`] updates for `stage_id`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.unsubscribe_tools")]
pub struct UnsubscribeStageTools {
    pub stage_id: Str,
}

/// Subscribes the sender to live [`StageToolsChanged`] updates across all stages (used by host session bridges).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.subscribe_all_tools")]
pub struct SubscribeAllStageTools;

/// Unsubscribes the sender from all-stage [`StageToolsChanged`] updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.unsubscribe_all_tools")]
pub struct UnsubscribeAllStageTools;

/// Authoritative snapshot of one stage's live offered tools pushed on every registration, hot-reload, withdrawal, or
/// worker termination.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.stage.tools_changed")]
pub struct StageToolsChanged {
    pub stage_id: Str,
    pub revision: u64,
    pub tools: Vec<ToolSheet>,
    pub worker: StageToolWorker,
}

/// Mail heard by any subscriber of stage tool updates.
pub type StageToolsHearing = (StageToolsChanged,);

/// One stage's current live tool registration held by [`StageToolsRegistry`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.stage.tools_entry")]
struct StageToolsEntry {
    revision: u64,
    tools: Vec<ToolSheet>,
    worker: StageToolWorker,
}

/// Offer-only live stage tool registry owned by [`StageBus`](crate::StageBus).
#[derive(Default, Bound)]
#[kind(name = "bloomery.stage.tools_registry")]
pub struct StageToolsRegistry {
    entries: BTreeMap<Str, StageToolsEntry>,
    stage_subscribers: BTreeMap<Str, Subscribers<StageToolsHearing>>,
    all_subscribers: Subscribers<StageToolsHearing>,
}

impl StageToolsRegistry {
    /// Creates an empty registry.
    #[must_use]
    pub const fn new() -> Self {
        Self { entries: BTreeMap::new(), stage_subscribers: BTreeMap::new(), all_subscribers: Subscribers::new() }
    }

    /// Validates and atomically replaces `offer.stage_id`'s offered tools, watches `offer.worker`, and notifies
    /// subscribers of that stage.
    pub fn offer<A: Receives<Ended>>(
        &mut self,
        offer: OfferStageTools,
        turn: &mut Turn<'_, A>,
    ) -> Result<StageToolsOffered, Fault> {
        let OfferStageTools { stage_id, tools, worker } = offer;
        let stage_id = match validate_offer(stage_id.as_str(), &tools, worker) {
            Ok(stage_id) => stage_id,
            Err(reason) => return Ok(StageToolsOffered::Refused(reason)),
        };

        let entry = self.entries.entry(stage_id.clone()).or_default();
        entry.revision = entry.revision.saturating_add(1);
        entry.tools = tools;
        entry.worker = StageToolWorker::Active(worker);
        let revision = entry.revision;
        let changed = StageToolsChanged {
            stage_id: stage_id.clone(),
            revision,
            tools: entry.tools.clone(),
            worker: entry.worker,
        };

        turn.watch(worker);
        self.broadcast(&stage_id, &changed, turn)?;
        Ok(StageToolsOffered::Accepted { revision })
    }

    /// Explicitly withdraws any live tools currently offered by `stage_id` and notifies subscribers.
    pub fn withdraw<A>(&mut self, stage_id: &str, turn: &mut Turn<'_, A>) -> Result<(), Fault> {
        let trimmed = stage_id.trim();
        let Some(entry) = self.entries.get_mut(trimmed) else {
            return Ok(());
        };
        if entry.tools.is_empty() && entry.worker == StageToolWorker::Absent {
            return Ok(());
        }
        entry.revision = entry.revision.saturating_add(1);
        entry.tools.clear();
        entry.worker = StageToolWorker::Absent;
        let stage_key = Str::copy_str(trimmed);
        let changed = StageToolsChanged {
            stage_id: stage_key.clone(),
            revision: entry.revision,
            tools: Vec::new(),
            worker: StageToolWorker::Absent,
        };
        self.broadcast(&stage_key, &changed, turn)
    }

    /// Subscribes `who` to live updates for `stage_id` alone and immediately sends the current snapshot.
    pub fn subscribe_stage<A: Receives<Ended>>(
        &mut self,
        stage_id: &str,
        turn: &mut Turn<'_, A, Speaks<StageToolsHearing>>,
    ) -> Result<(), Fault> {
        let trimmed = stage_id.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let who = *turn.from();
        let stage_key = Str::copy_str(trimmed);
        let added = self.stage_subscribers.entry(stage_key.clone()).or_default().subscribe(turn, who);
        if added {
            let snapshot = self.snapshot_for(&stage_key);
            turn.to(who).send(&snapshot)?;
        }
        Ok(())
    }

    /// Stops delivering updates for `stage_id` to `who`.
    pub fn unsubscribe_stage<A>(&mut self, stage_id: &str, turn: &Turn<'_, A, Speaks<StageToolsHearing>>) {
        let trimmed = stage_id.trim();
        let who = *turn.from();
        let should_prune = self.stage_subscribers.get_mut(trimmed).is_some_and(|subs| {
            let _ = subs.unsubscribe(who);
            subs.references().is_empty()
        });
        if should_prune {
            self.stage_subscribers.remove(trimmed);
        }
    }

    /// Subscribes `who` to updates for all stages and immediately sends snapshots for all currently active stages.
    pub fn subscribe_all<A: Receives<Ended>>(
        &mut self,
        turn: &mut Turn<'_, A, Speaks<StageToolsHearing>>,
    ) -> Result<(), Fault> {
        let who = *turn.from();
        if self.all_subscribers.subscribe(turn, who) {
            for (stage_id, entry) in &self.entries {
                if !entry.tools.is_empty() && matches!(entry.worker, StageToolWorker::Active(_)) {
                    let changed = StageToolsChanged {
                        stage_id: stage_id.clone(),
                        revision: entry.revision,
                        tools: entry.tools.clone(),
                        worker: entry.worker,
                    };
                    turn.to(who).send(&changed)?;
                }
            }
        }
        Ok(())
    }

    /// Stops delivering all-stage updates to `who`.
    pub fn unsubscribe_all<A>(&mut self, turn: &Turn<'_, A, Speaks<StageToolsHearing>>) {
        let _ = self.all_subscribers.unsubscribe(*turn.from());
    }

    /// Cleans up ended subscribers and automatically withdraws tools for any stage whose watched worker ended.
    pub fn ended<A>(&mut self, ended: &Ended, turn: &mut Turn<'_, A>) -> Result<(), Fault> {
        self.all_subscribers.ended(ended);
        let mut empty_buckets = Vec::new();
        for (stage_id, subs) in &mut self.stage_subscribers {
            subs.ended(ended);
            if subs.references().is_empty() {
                empty_buckets.push(stage_id.clone());
            }
        }
        for stage_id in empty_buckets {
            self.stage_subscribers.remove(&stage_id);
        }

        let gone = ended.actor().id();
        let mut withdrawn = Vec::new();
        for (stage_id, entry) in &mut self.entries {
            let matches_worker = match entry.worker {
                StageToolWorker::Active(worker) => worker.id() == gone,
                StageToolWorker::Absent => false,
            };
            if matches_worker {
                entry.revision = entry.revision.saturating_add(1);
                entry.tools.clear();
                entry.worker = StageToolWorker::Absent;
                withdrawn.push(StageToolsChanged {
                    stage_id: stage_id.clone(),
                    revision: entry.revision,
                    tools: Vec::new(),
                    worker: StageToolWorker::Absent,
                });
            }
        }

        for changed in withdrawn {
            self.broadcast(&changed.stage_id, &changed, turn)?;
        }
        Ok(())
    }

    fn snapshot_for(&self, stage_id: &Str) -> StageToolsChanged {
        self.entries.get(stage_id).map_or_else(
            || StageToolsChanged {
                stage_id: stage_id.clone(),
                revision: 0,
                tools: Vec::new(),
                worker: StageToolWorker::Absent,
            },
            |entry| StageToolsChanged {
                stage_id: stage_id.clone(),
                revision: entry.revision,
                tools: entry.tools.clone(),
                worker: entry.worker,
            },
        )
    }

    fn broadcast<A>(&self, stage_id: &Str, changed: &StageToolsChanged, turn: &mut Turn<'_, A>) -> Result<(), Fault> {
        if let Some(subs) = self.stage_subscribers.get(stage_id) {
            if !subs.references().is_empty() {
                turn.to(subs).send(changed)?;
            }
        }
        if !self.all_subscribers.references().is_empty() {
            turn.to(&self.all_subscribers).send(changed)?;
        }
        Ok(())
    }
}

/// Validates an [`OfferStageTools`] request using [`Table`] so stage tool naming, schemas, and flags follow the exact
/// same rules as `Mcp`.
fn validate_offer(stage_id: &str, tools: &[ToolSheet], worker: ProtocolRef<Tooling>) -> Result<Str, Str> {
    let trimmed = stage_id.trim();
    if trimmed.is_empty() {
        return Err(Str::from_static("stage_id must not be empty"));
    }
    if is_void_stage(trimmed) {
        return Err(Str::from_static("the built-in void stage cannot offer stage tools"));
    }
    if tools.is_empty() {
        return Err(Str::from_static("at least one tool sheet is required; use WithdrawStageTools to clear"));
    }
    for sheet in tools {
        if RESERVED_STAGE_TOOL_NAMES.contains(&sheet.name.as_str()) {
            return Err(text!("tool name `{}` is reserved for Bloomery stage tool discovery", sheet.name));
        }
    }

    let mut table = Table::new();
    match table.take(tools.to_vec(), worker, MAX_STAGE_TOOLS_PER_STAGE) {
        Offered::Yes => Ok(Str::copy_str(trimmed)),
        Offered::Taken => Err(text!("duplicate tool name in stage `{trimmed}` offer")),
        Offered::BadName => Err(text!("invalid tool name in stage `{trimmed}` offer")),
        Offered::NotAnObject => Err(text!("stage `{trimmed}` tool input schema must describe a JSON object")),
        Offered::BadFlags => Err(text!("stage `{trimmed}` tool flags do not match its input schema")),
        Offered::Full => Err(text!("stage `{trimmed}` exceeded the limit of {MAX_STAGE_TOOLS_PER_STAGE} tools")),
        Offered::Unwritable => Err(text!("stage `{trimmed}` tool schema could not be written as JSON Schema")),
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::{
        OfferStageTools, StageToolWorker, StageToolsChanged, StageToolsOffered, SubscribeStageTools,
        UnsubscribeStageTools, WithdrawStageTools,
    };
    use crate::{StageBus, StageBusConfig};
    use aethereal_actor::{Actor, ActorRef, Answered, Beginning, Declared, Fault, Root, Table as _, Turn, actor, path};
    use aethereal_data::{ActorPath, Bound, Budget, Json, PathSegment, Plain, Schema, SchemaNodes, Str};
    use aethereal_substrate::Engine;
    use aethereal_substrate::harness::{Bench, Harness, Steps, Unheard};
    use aethereal_tools::{Call, Called, Output, ToolFlag, ToolInput, ToolSheet, Typed};
    use std::num::NonZeroUsize;

    #[derive(Debug, Plain)]
    #[kind(name = "bloomery.stage.test.note_input")]
    struct NoteInput {
        pitch: u8,
        beat: u32,
    }

    #[derive(Debug, Plain)]
    #[kind(name = "bloomery.stage.test.note_output")]
    struct NoteOutput {
        accepted: bool,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.stage.test.worker_config")]
    struct StageWorkerConfig;

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.stage.test.close_worker")]
    struct CloseWorker;

    #[derive(Bound)]
    #[kind(name = "bloomery.stage.test.worker")]
    struct StageWorker;

    #[actor(key = u64)]
    impl StageWorker {
        #[allow(clippy::unnecessary_wraps, reason = "actor begin returns Result")]
        fn begin(_: StageWorkerConfig, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            Ok(Self)
        }

        #[request]
        #[allow(clippy::unnecessary_wraps, reason = "actor request returns Result")]
        fn call(&mut self, _: Call) -> Result<Called, Fault> {
            Ok(Called::Refused(Str::from_static("test stub")))
        }

        #[tell]
        #[allow(clippy::unnecessary_wraps, reason = "actor tell returns Result")]
        fn close_now(&mut self, _: CloseWorker, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            turn.close();
            Ok(())
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.stage.test.listener_config")]
    struct ListenerConfig {
        stage_id: Str,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.stage.test.unsub_now")]
    struct UnsubNow;

    #[derive(Bound)]
    #[kind(name = "bloomery.stage.test.listener")]
    struct ToolsListener {
        stage_id: Str,
        updates: Vec<StageToolsChanged>,
    }

    #[actor(key = u64, depends(StageBus))]
    impl ToolsListener {
        fn begin(config: ListenerConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            turn.to(path::<StageBus>(())).send(&SubscribeStageTools { stage_id: config.stage_id.clone() })?;
            Ok(Self { stage_id: config.stage_id, updates: Vec::new() })
        }

        #[tell]
        #[allow(clippy::unnecessary_wraps, reason = "actor tell returns Result")]
        fn on_changed(&mut self, changed: StageToolsChanged) -> Result<(), Fault> {
            self.updates.push(changed);
            Ok(())
        }

        #[tell]
        fn unsub(&mut self, _: UnsubNow, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            turn.to(path::<StageBus>(())).send(&UnsubscribeStageTools { stage_id: self.stage_id.clone() })?;
            Ok(())
        }
    }

    fn keyed_root<T: Actor<Key = u64> + Root>(harness: &mut Harness<Bench>, key: u64) -> ActorRef<T> {
        let actor_path = ActorPath::from_root(&PathSegment::new(T::NAME, &key));
        let Some(seated) = harness.host().engine().table().found(&actor_path, Declared::of::<T>().key()) else {
            panic!("missing keyed root {} ({key})", T::NAME);
        };
        ActorRef::found(seated)
    }

    fn note_sheet(name: &'static str) -> ToolSheet {
        ToolSheet::json::<NoteInput>(
            Str::from_static(name),
            Str::from_static("Insert a note into the score."),
            Output::Value(SchemaNodes::of(&NoteOutput::SHAPE)),
        )
    }

    fn bench_harness() -> Result<Harness<Bench>, Unheard> {
        let setup = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 20, 0).with_cycle::<()>();
        let engine = setup
            .add_root::<StageBus>(&(), StageBusConfig)?
            .add_root::<StageWorker>(&1, StageWorkerConfig)?
            .add_root::<StageWorker>(&2, StageWorkerConfig)?
            .add_root::<ToolsListener>(&1, ListenerConfig { stage_id: Str::from_static("stage-1") })?
            .add_root::<ToolsListener>(&2, ListenerConfig { stage_id: Str::from_static("stage-2") })?
            .ready();
        let mut harness = Harness::bare(engine)?;
        harness.settle();
        Ok(harness)
    }

    #[test]
    fn stage_bus_refuses_invalid_reserved_empty_and_bad_flag_offers() -> Result<(), Unheard> {
        // Catches invalid, empty, void, reserved-name, non-object, or bad-flag stage tool offers being accepted or
        // broadcasting updates to subscribers.
        let mut harness = bench_harness()?;
        let bus = harness.root::<StageBus>();
        let worker1 = keyed_root::<StageWorker>(&mut harness, 1);
        let listener1 = keyed_root::<ToolsListener>(&mut harness, 1);
        assert_eq!(harness.state(listener1)?.updates.len(), 1);

        let bad_offers = vec![
            OfferStageTools { stage_id: Str::empty(), tools: vec![note_sheet("ok")], worker: worker1.protocol() },
            OfferStageTools {
                stage_id: Str::from_static("void"),
                tools: vec![note_sheet("ok")],
                worker: worker1.protocol(),
            },
            OfferStageTools { stage_id: Str::from_static("stage-1"), tools: Vec::new(), worker: worker1.protocol() },
            OfferStageTools {
                stage_id: Str::from_static("stage-1"),
                tools: vec![note_sheet("list_stage_tools")],
                worker: worker1.protocol(),
            },
            OfferStageTools {
                stage_id: Str::from_static("stage-1"),
                tools: vec![note_sheet("call_stage_tool")],
                worker: worker1.protocol(),
            },
            OfferStageTools {
                stage_id: Str::from_static("stage-1"),
                tools: vec![note_sheet("bad name with spaces")],
                worker: worker1.protocol(),
            },
            OfferStageTools {
                stage_id: Str::from_static("stage-1"),
                tools: vec![ToolSheet {
                    name: Str::from_static("scalar_input"),
                    description: Str::from_static("Not an object."),
                    input: ToolInput::JsonSchema(
                        Json::parse(r#"{"type":"string"}"#, &mut Budget::new(1024)).expect("valid json"),
                    ),
                    flags: Vec::new(),
                    output: Output::Json,
                }],
                worker: worker1.protocol(),
            },
            OfferStageTools {
                stage_id: Str::from_static("stage-1"),
                tools: vec![ToolSheet {
                    name: Str::from_static("bad_flag_tool"),
                    description: Str::from_static("Mismatched flag."),
                    input: ToolInput::Schema(SchemaNodes::of(&NoteInput::SHAPE)),
                    flags: vec![ToolFlag {
                        field: Str::from_static("nonexistent_field"),
                        typed: Typed::Long { long: Str::from_static("bogus") },
                        doc: Str::empty(),
                    }],
                    output: Output::Json,
                }],
                worker: worker1.protocol(),
            },
        ];

        for offer in bad_offers {
            let asked = harness.ask(bus, &offer)?;
            let answer = harness.answer(asked)?;
            assert!(matches!(answer, Answered::Yes(StageToolsOffered::Refused(_))), "must refuse: {answer:?}");
        }
        assert_eq!(harness.state(listener1)?.updates.len(), 1, "refused offers never broadcast");
        Ok(())
    }

    #[test]
    fn stage_bus_hot_reloads_isolates_and_cleans_up_on_worker_end() -> Result<(), Unheard> {
        // Catches cross-stage subscriber leakage, old worker termination wiping out a hot-swapped worker's tools, or
        // ended active workers leaving stale tools registered on StageBus.
        let mut harness = bench_harness()?;
        let bus = harness.root::<StageBus>();
        let worker1 = keyed_root::<StageWorker>(&mut harness, 1);
        let worker2 = keyed_root::<StageWorker>(&mut harness, 2);
        let listener1 = keyed_root::<ToolsListener>(&mut harness, 1);
        let listener2 = keyed_root::<ToolsListener>(&mut harness, 2);

        assert_eq!(harness.state(listener1)?.updates.len(), 1);
        assert_eq!(harness.state(listener1)?.updates[0].revision, 0);
        assert!(harness.state(listener1)?.updates[0].tools.is_empty());
        assert_eq!(harness.state(listener2)?.updates.len(), 1);

        let asked = harness.ask(
            bus,
            &OfferStageTools {
                stage_id: Str::from_static("stage-1"),
                tools: vec![note_sheet("piano_insert_note")],
                worker: worker1.protocol(),
            },
        )?;
        assert_eq!(harness.answer(asked)?, Answered::Yes(StageToolsOffered::Accepted { revision: 1 }));
        harness.settle();

        assert_eq!(harness.state(listener1)?.updates.len(), 2);
        assert_eq!(harness.state(listener1)?.updates[1].revision, 1);
        assert_eq!(harness.state(listener1)?.updates[1].tools[0].name.as_str(), "piano_insert_note");
        assert_eq!(harness.state(listener1)?.updates[1].worker, StageToolWorker::Active(worker1.protocol()));
        assert_eq!(harness.state(listener2)?.updates.len(), 1, "stage-2 listener must not see stage-1 tools");

        let asked = harness.ask(
            bus,
            &OfferStageTools {
                stage_id: Str::from_static("stage-1"),
                tools: vec![note_sheet("piano_transpose")],
                worker: worker2.protocol(),
            },
        )?;
        assert_eq!(harness.answer(asked)?, Answered::Yes(StageToolsOffered::Accepted { revision: 2 }));
        harness.settle();

        assert_eq!(harness.state(listener1)?.updates.len(), 3);
        assert_eq!(harness.state(listener1)?.updates[2].revision, 2);
        assert_eq!(harness.state(listener1)?.updates[2].tools[0].name.as_str(), "piano_transpose");
        assert_eq!(harness.state(listener1)?.updates[2].worker, StageToolWorker::Active(worker2.protocol()));

        harness.tell(worker1, &CloseWorker)?;
        harness.settle();
        assert_eq!(harness.state(listener1)?.updates.len(), 3, "ending superseded worker must not clear active tools");

        harness.tell(worker2, &CloseWorker)?;
        harness.settle();
        assert_eq!(harness.state(listener1)?.updates.len(), 4);
        assert_eq!(harness.state(listener1)?.updates[3].revision, 3);
        assert!(harness.state(listener1)?.updates[3].tools.is_empty());
        assert_eq!(harness.state(listener1)?.updates[3].worker, StageToolWorker::Absent);

        harness.tell(bus, &WithdrawStageTools { stage_id: Str::from_static("stage-1") })?;
        harness.settle();
        assert_eq!(harness.state(listener1)?.updates.len(), 4);

        harness.tell(listener1, &UnsubNow)?;
        harness.settle();
        Ok(())
    }

    #[test]
    fn stage_bus_explicit_withdraw_clears_tools_and_increments_revision() -> Result<(), Unheard> {
        // Catches explicit WithdrawStageTools failing to bump revision or broadcast an empty snapshot.
        let mut harness = bench_harness()?;
        let bus = harness.root::<StageBus>();
        let worker1 = keyed_root::<StageWorker>(&mut harness, 1);
        let listener1 = keyed_root::<ToolsListener>(&mut harness, 1);

        let asked = harness.ask(
            bus,
            &OfferStageTools {
                stage_id: Str::from_static("stage-1"),
                tools: vec![note_sheet("piano_play")],
                worker: worker1.protocol(),
            },
        )?;
        assert_eq!(harness.answer(asked)?, Answered::Yes(StageToolsOffered::Accepted { revision: 1 }));
        harness.settle();

        harness.tell(bus, &WithdrawStageTools { stage_id: Str::from_static("stage-1") })?;
        harness.settle();

        let updates = &harness.state(listener1)?.updates;
        assert_eq!(updates.len(), 3);
        assert_eq!(updates[2].revision, 2);
        assert!(updates[2].tools.is_empty());
        assert_eq!(updates[2].worker, StageToolWorker::Absent);

        // Re-registering after withdrawal continues incrementing monotonically (revision 3).
        let asked = harness.ask(
            bus,
            &OfferStageTools {
                stage_id: Str::from_static("stage-1"),
                tools: vec![note_sheet("piano_stop")],
                worker: worker1.protocol(),
            },
        )?;
        assert_eq!(harness.answer(asked)?, Answered::Yes(StageToolsOffered::Accepted { revision: 3 }));
        Ok(())
    }
}
