//! Live `#[agent]` WASM actor spawning (including replaceable singleton `HumanActor`) and native ADR-0076 same-slot
//! reactive `(tree_hash, crate)` hot-reload with rollback for [`Colony`] (Bloomery ADR-0005 §2.6–2.8, ADR-0006).
//!
//! Spawns live `AgentActor` instances on `Origin::Head` for `CodeSource::Inherit` agents (and `HumanActor` at `&()`)
//! once `ACTIVE_AGENTS` publishes to `Library`. For `Origin::Locked` branch swaps (and `Head <-> Locked` transitions),
//! validates `bloomery.agents` and completes `Library::StageBytes` BEFORE terminating the old generation, then spawns
//! the replacement at the exact same logical slot on `#[ended]` (letting ADR-0076 bump `Generation<K>` behind the same
//! logical [`ActorPath`]), rolling back automatically to last-known-good on spawn or `begin()` failure.

use super::super::code::{ResolvedCodeSource, effective_code_source, record_good_wasm};
use super::super::loader::AGENT_JOURNAL_DECODE_BUDGET_BYTES;
use super::super::roster::{AgentRecord, KnownGoodWasm};
use super::{Colony, OpeningAgentLibrary, ReadingAgents};
use aethereal_actor::{Answered, Bytes, Fault, Level, Origin, ProtocolRef, Refused, Spawn, Turn, path};
use aethereal_bloomery_agent::{
    AgentActor, AgentBundleManifest, AgentBus, AgentControl, AgentIdentity, AgentStateRestore, CodeSource,
    DeliverIdentity, SessionScope, SupervisionScope, colony_agent_path, colony_human_path, read_agent_manifest,
};
use aethereal_bloomery_agents::{HumanActor, HumanActorConfig, HumanMailbox};
use aethereal_bloomery_journal::{AgentId, ArtifactRead, Blob, HeadRef, Journal, ReadArtifact, Ref, Seq};
use aethereal_bloomery_tree::Tree;
use aethereal_data::{
    ActorId, ActorPath, Bound, Budget, Key, KeyName, Kind, KindName, PathSegment, Plain, Str, from_bytes, text,
};
use aethereal_library::{BytesStaged, Defaulted, Defaults, Library, StageBytes};

/// Normalized `(tree, crate_key)` index key for Sabi builds in `Journal`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Plain)]
#[kind(name = "bloomery.agent_bridge.tree_crate_key")]
pub struct TreeCrateKey {
    /// Immutable Merkle tree hash compiled by Sabi.
    pub tree: Ref<Tree>,
    /// Lowercase underscore-normalized crate name (for example `aethereal_bloomery_agents`).
    pub crate_key: Str,
}

impl Key for TreeCrateKey {}

impl TreeCrateKey {
    /// Builds a normalized lookup key for `(tree, target_or_crate_dir)`.
    #[must_use]
    pub fn new(tree: Ref<Tree>, target_or_crate_dir: &str) -> Self {
        Self { tree, crate_key: normalize_crate_key(target_or_crate_dir) }
    }
}

/// Recorded `BuildRequested` metadata indexed by its request `Seq` so `BuildCompleted` resolves its immutable `tree`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.requested_build")]
pub struct RequestedBuildRecord {
    /// Immutable Merkle tree compiled by this build.
    pub tree: Ref<Tree>,
    /// Sabi target crate name from `BuildRequested`.
    pub target: Str,
}

/// Recorded `BuildCompleted` metadata indexed by `(tree, crate_key)` in [`Colony`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.completed_build")]
pub struct CompletedBuildRecord {
    /// Journal sequence number of the `BuildRequested` entry.
    pub build: Seq,
    /// Sabi target crate name.
    pub target: Str,
    /// Immutable Merkle tree that was compiled.
    pub tree: Ref<Tree>,
    /// Content-addressed `.wasm` blob produced by the build.
    pub wasm: Ref<Blob>,
}

/// Recorded `BuildFailed` metadata indexed by request `Seq` in [`Colony`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.failed_build")]
pub struct FailedBuildRecord {
    pub target: Str,
    pub failed_crate: Str,
    pub detail: Str,
    pub diagnostics: Str,
}

/// Logical slot owned directly by [`Colony`] for spawning and same-slot ADR-0076 respawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Plain)]
#[kind(name = "bloomery.agent_bridge.swap_slot")]
pub enum SwapSlot {
    /// Replaceable singleton `HumanActor` (`&()`, logical path `.../human`).
    Human,
    /// Replaceable keyed root colony agent (`&u64::from(agent_id.raw())`).
    Agent(AgentId),
}

impl Key for SwapSlot {}

/// Which module origin a bridge-managed live `#[agent]` WASM actor is currently running on.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.active_actor_target")]
pub enum ActiveActorTarget {
    /// Running on the live published `Origin::Head` from `ACTIVE_AGENTS` (`Library` upgrades in place).
    Head,
    /// Running on a locked `Origin::Locked` module blob built from `(branch, tree, wasm)`.
    Locked { branch: HeadRef, tree: Ref<Tree>, wasm: Ref<Blob> },
}

/// Live `AgentActor` instance spawned and managed directly by [`Colony`].
#[derive(Bound)]
#[kind(name = "bloomery.agent_bridge.live_actor")]
pub struct LiveAgentActor {
    pub actor: ProtocolRef<AgentActor>,
    pub logical_path: ActorPath,
    pub concrete_path: ActorPath,
    pub target: ActiveActorTarget,
}

/// Live replaceable singleton `HumanActor` managed directly by [`Colony`].
#[derive(Default, Bound)]
#[kind(name = "bloomery.agent_bridge.live_human_actor")]
pub enum LiveHumanActor {
    /// `ACTIVE_AGENTS` has not published `HumanActor` yet (or it is mid-respawn).
    #[default]
    Unspawned,
    /// Live `HumanActor` WASM instance serving `HumanMailbox` and `AgentActor`.
    Live {
        mailbox: ProtocolRef<HumanMailbox>,
        logical_path: ActorPath,
        concrete_path: ActorPath,
        target: ActiveActorTarget,
    },
}

/// Last `(tree, wasm)` candidate that failed manifest validation, `Library::StageBytes`, spawn, or `begin()` for one
/// slot, kept so reconciliation never spins in a retry loop while preserving the last-known-good actor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.failed_swap_target")]
pub struct FailedSwapTarget {
    pub tree: Ref<Tree>,
    pub wasm: Ref<Blob>,
}

/// Optional failure marker recorded if a queued respawn fails at spawn or `begin()`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.failed_swap_marker")]
pub enum FailedSwapMarker {
    #[default]
    None,
    Candidate(FailedSwapTarget),
}

/// Module origin queued for a same-slot ADR-0076 respawn once the old generation ends.
#[derive(Clone, Bound)]
#[kind(name = "bloomery.agent_bridge.swap_origin")]
pub enum SwapOrigin {
    Head,
    Locked(Bytes),
}

/// Last-known-good module state for automatic rollback if a candidate replacement fails to spawn or faults in `begin()`.
#[derive(Clone, Default, Bound)]
#[kind(name = "bloomery.agent_bridge.last_known_good")]
pub enum LastKnownGood {
    #[default]
    None,
    Head {
        actor_kind: KindName,
    },
    Locked {
        actor_kind: KindName,
        branch: HeadRef,
        tree: Ref<Tree>,
        wasm: Ref<Blob>,
        blob: Bytes,
    },
}

/// Same-slot ADR-0076 respawn waiting for the previous generation child to finish terminating (`#[ended]`).
#[derive(Bound)]
#[kind(name = "bloomery.agent_bridge.pending_respawn")]
pub struct PendingRespawn {
    pub slot: SwapSlot,
    pub next_actor_kind: KindName,
    pub next_origin: SwapOrigin,
    pub next_target: ActiveActorTarget,
    pub next_good_wasm: KnownGoodWasm,
    pub fail_marker: FailedSwapMarker,
    pub fallback: LastKnownGood,
}

/// Rollback guard held while a newly spawned candidate generation runs `begin()` before `AgentBusEvent::Registered`.
#[derive(Bound)]
#[kind(name = "bloomery.agent_bridge.awaiting_begin_rollback")]
pub struct AwaitingBeginRollback {
    pub slot: SwapSlot,
    pub next_good_wasm: KnownGoodWasm,
    pub next_lkg: LastKnownGood,
    pub fail_marker: FailedSwapMarker,
    pub fallback: LastKnownGood,
}

/// Ask context waiting for `Library::StageBytes` to validate and stage a branch `.wasm` candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.hot_swap_staging")]
pub struct HotSwapStaging {
    pub swap_id: u64,
}

/// Phase of one in-flight reactive `(tree_hash, crate)` hot-swap before the old actor is terminated.
#[derive(Bound)]
#[kind(name = "bloomery.agent_bridge.reactive_swap_phase")]
pub enum ReactiveSwapPhase {
    /// Reading the compiled `.wasm` artifact bytes from `Journal`.
    ReadingArtifact,
    /// Opening `Library` with `Defaults` so `StageBytes` can proceed.
    OpeningLibrary { actor_kind: KindName, blob: Bytes },
    /// Staging validated `.wasm` bytes via `Library::StageBytes`.
    Staging { actor_kind: KindName, blob: Bytes, retried_library: bool },
}

/// In-flight reactive `(tree_hash, crate)` hot-swap tracked per swap attempt.
#[derive(Bound)]
#[kind(name = "bloomery.agent_bridge.pending_reactive_swap")]
pub struct PendingReactiveSwap {
    pub slot: SwapSlot,
    pub branch: HeadRef,
    pub tree: Ref<Tree>,
    pub build: Seq,
    pub wasm: Ref<Blob>,
    pub phase: ReactiveSwapPhase,
}

impl Colony {
    /// Clears cached failed-swap markers for `root` and its descendants after an explicit code-source change or build.
    pub fn clear_failed_swaps_subtree(&mut self, root: AgentId) {
        if let Ok(subtree) = self.roster.active_subtree(root) {
            for id in subtree {
                self.failed_swaps.remove(&SwapSlot::Agent(id));
            }
        } else {
            self.failed_swaps.remove(&SwapSlot::Agent(root));
        }
    }

    /// Computes the authoritative [`AgentIdentity`] for `agent_id` using its canonical logical [`ActorPath`] and
    /// unforgeable ACP `ToolScope`s.
    pub fn identity_for(&self, agent_id: AgentId) -> AgentIdentity {
        let path = self.roster.get(agent_id).map_or_else(
            || {
                colony_agent_path(
                    self.roster.supervisor(),
                    aethereal_bloomery_agents::DefaultAgent::NAME,
                    u64::from(agent_id.raw()),
                )
            },
            |record| record.actor_path.clone(),
        );
        let own_scope =
            self.session_scopes.get(&agent_id).copied().map_or(SessionScope::Inactive, SessionScope::Active);
        let supervision = match self.roster.parent_id_of(agent_id) {
            None => SupervisionScope::Root,
            Some(parent) => {
                let parent_scope =
                    self.session_scopes.get(&parent).copied().map_or(SessionScope::Inactive, SessionScope::Active);
                SupervisionScope::Child { parent_scope }
            }
        };
        let policy = self.roster.get(agent_id).map_or(self.compaction.default_policy, |record| {
            self.compaction.policy_for(&record.provider, &record.model)
        });
        AgentIdentity { path, own_scope, supervision, policy }
    }

    /// Computes the authoritative [`AgentIdentity`] for live singleton `HumanActor`.
    pub fn human_identity(&self) -> AgentIdentity {
        AgentIdentity {
            path: colony_human_path(self.roster.supervisor()),
            own_scope: SessionScope::Inactive,
            supervision: SupervisionScope::Root,
            policy: self.compaction.default_policy,
        }
    }

    /// Delivers the refreshed [`AgentIdentity`] to `agent_id` and its direct children when scopes or live bindings change.
    pub fn push_identity_and_children(&self, agent_id: AgentId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut targets = vec![agent_id];
        targets.extend(self.roster.children_of(agent_id));
        for id in targets {
            let Some(record) = self.roster.get(id) else {
                continue;
            };
            let identity = self.identity_for(id);
            turn.to(path::<AgentBus>(())).send(&DeliverIdentity { target: record.actor_path.clone(), identity })?;
        }
        Ok(())
    }

    /// Reconciles live `HumanActor` and every active roster agent against published `ACTIVE_AGENTS` and completed builds.
    pub fn reconcile_all_agents(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.reconcile_human(turn)?;
        let ids: Vec<AgentId> = self.roster.iter().filter(|r| r.is_active()).map(|r| r.agent_id).collect();
        for agent_id in ids {
            self.reconcile_agent(agent_id, turn)?;
        }
        Ok(())
    }

    /// Reconciles live replaceable singleton `HumanActor` against `self.human_code_source` and `ACTIVE_AGENTS`.
    pub fn reconcile_human(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let slot = SwapSlot::Human;
        if self.pending_respawns.iter().any(|(_, pending)| pending.slot == slot) {
            return Ok(());
        }
        match self.human_code_source.clone() {
            CodeSource::Inherit => {
                if !self.published_kinds.contains_key(&HumanActor::NAME) {
                    return Ok(());
                }
                if matches!(&self.live_human, LiveHumanActor::Live { target: ActiveActorTarget::Head, .. }) {
                    return Ok(());
                }
                self.schedule_or_spawn_slot(
                    slot,
                    HumanActor::NAME,
                    SwapOrigin::Head,
                    ActiveActorTarget::Head,
                    KnownGoodWasm::None,
                    FailedSwapMarker::None,
                    turn,
                )
            }
            CodeSource::Branch(branch) => {
                let completed_human = branch.to_symbol().ok().and_then(|symbol| {
                    let tree = *self.branch_trees.get(&symbol)?;
                    let crate_name = self.loader.human_manifest()?.crate_name.clone();
                    self.find_completed_build(tree, crate_name.as_str())
                });
                if let Some(completed) = completed_human {
                    let desired = ActiveActorTarget::Locked {
                        branch: branch.clone(),
                        tree: completed.tree,
                        wasm: completed.wasm,
                    };
                    if matches!(&self.live_human, LiveHumanActor::Live { target, .. } if *target == desired) {
                        return Ok(());
                    }
                    let fail_marker = FailedSwapTarget { tree: completed.tree, wasm: completed.wasm };
                    if self.failed_swaps.get(&slot) == Some(&fail_marker) {
                        return Ok(());
                    }
                    let already_in_flight = self.pending_swaps.values().any(|pending| {
                        pending.slot == slot && pending.tree == completed.tree && pending.wasm == completed.wasm
                    });
                    if already_in_flight {
                        return Ok(());
                    }
                    let swap_id = self.next_hot_swap_id;
                    self.next_hot_swap_id = self.next_hot_swap_id.saturating_add(1);
                    self.pending_swaps.insert(
                        swap_id,
                        PendingReactiveSwap {
                            slot,
                            branch,
                            tree: completed.tree,
                            build: completed.build,
                            wasm: completed.wasm,
                            phase: ReactiveSwapPhase::ReadingArtifact,
                        },
                    );
                    turn.to(path::<Journal>(())).ask(
                        &ReadArtifact { digest: completed.wasm.digest() },
                        &ReadingAgents::ReactiveSwapArtifact { swap_id },
                    )?;
                    return Ok(());
                }

                if matches!(self.live_human, LiveHumanActor::Unspawned)
                    && self.published_kinds.contains_key(&HumanActor::NAME)
                {
                    self.schedule_or_spawn_slot(
                        slot,
                        HumanActor::NAME,
                        SwapOrigin::Head,
                        ActiveActorTarget::Head,
                        KnownGoodWasm::None,
                        FailedSwapMarker::None,
                        turn,
                    )?;
                }
                Ok(())
            }
        }
    }

    /// Reconciles one roster agent against its effective [`CodeSource`], spawning on `Origin::Head` or staging a
    /// verified `Origin::Locked` branch swap at the exact same logical slot.
    pub fn reconcile_agent(&mut self, agent_id: AgentId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(record) = self.roster.get(agent_id).cloned() else {
            return Ok(());
        };
        if !record.is_active() {
            return Ok(());
        }
        // Only root agents are directly spawned under Colony; child agents are owned by their supervising actor.
        if self.roster.parent_path_of(agent_id).is_some() {
            return Ok(());
        }
        let slot = SwapSlot::Agent(agent_id);
        if self.pending_respawns.iter().any(|(_, pending)| pending.slot == slot) {
            return Ok(());
        }

        let effective = match effective_code_source(&self.roster, agent_id) {
            Ok(resolved) => resolved,
            Err(_) => return Ok(()),
        };

        match effective {
            ResolvedCodeSource::EngineMain => {
                let Some(actor_kind) = self.resolve_published_actor_kind(&record.archetype) else {
                    return Ok(());
                };
                if self.live_actors.get(&agent_id).is_some_and(|live| live.target == ActiveActorTarget::Head) {
                    return Ok(());
                }
                self.schedule_or_spawn_slot(
                    slot,
                    actor_kind,
                    SwapOrigin::Head,
                    ActiveActorTarget::Head,
                    KnownGoodWasm::None,
                    FailedSwapMarker::None,
                    turn,
                )
            }
            ResolvedCodeSource::Branch { branch, .. } => {
                let completed_agent = branch.to_symbol().ok().and_then(|symbol| {
                    let tree = *self.branch_trees.get(&symbol)?;
                    let crate_name = self.loader.manifest_for(&record.archetype)?.crate_name.clone();
                    self.find_completed_build(tree, crate_name.as_str())
                });
                if let Some(completed) = completed_agent {
                    let desired = ActiveActorTarget::Locked {
                        branch: branch.clone(),
                        tree: completed.tree,
                        wasm: completed.wasm,
                    };
                    if self.live_actors.get(&agent_id).is_some_and(|live| live.target == desired) {
                        return Ok(());
                    }
                    let fail_marker = FailedSwapTarget { tree: completed.tree, wasm: completed.wasm };
                    if self.failed_swaps.get(&slot) == Some(&fail_marker) {
                        return Ok(());
                    }
                    let already_in_flight = self.pending_swaps.values().any(|pending| {
                        pending.slot == slot && pending.tree == completed.tree && pending.wasm == completed.wasm
                    });
                    if already_in_flight {
                        return Ok(());
                    }

                    let swap_id = self.next_hot_swap_id;
                    self.next_hot_swap_id = self.next_hot_swap_id.saturating_add(1);
                    self.pending_swaps.insert(
                        swap_id,
                        PendingReactiveSwap {
                            slot,
                            branch,
                            tree: completed.tree,
                            build: completed.build,
                            wasm: completed.wasm,
                            phase: ReactiveSwapPhase::ReadingArtifact,
                        },
                    );
                    turn.to(path::<Journal>(())).ask(
                        &ReadArtifact { digest: completed.wasm.digest() },
                        &ReadingAgents::ReactiveSwapArtifact { swap_id },
                    )?;
                    return Ok(());
                }

                // No completed build for `(branch_tree, crate)` yet: keep any existing live actor running untouched,
                // or spawn the published baseline so the agent's tools remain live while waiting for the build.
                let fallback_kind = if self.live_actors.contains_key(&agent_id) {
                    None
                } else {
                    self.resolve_published_actor_kind(&record.archetype)
                };
                if let Some(actor_kind) = fallback_kind {
                    self.schedule_or_spawn_slot(
                        slot,
                        actor_kind,
                        SwapOrigin::Head,
                        ActiveActorTarget::Head,
                        KnownGoodWasm::None,
                        FailedSwapMarker::None,
                        turn,
                    )?;
                }
                Ok(())
            }
        }
    }

    /// Validates a fetched candidate `.wasm` artifact's `bloomery.agents` manifest and stages it via
    /// `Library::StageBytes` BEFORE touching the currently running actor.
    pub fn finish_reactive_swap_artifact_read(
        &mut self,
        swap_id: u64,
        answered: Answered<ArtifactRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(mut pending) = self.pending_swaps.remove(&swap_id) else {
            return Ok(());
        };
        let fail_marker = FailedSwapTarget { tree: pending.tree, wasm: pending.wasm };

        let payload = match answered {
            Answered::Yes(ArtifactRead::Found { payload, .. }) => payload,
            Answered::Yes(_) => {
                turn.log(
                    Level::Warn,
                    format_args!(
                        "reactive swap for {:?} build {} `.wasm` artifact missing from Journal; keeping previous live actor",
                        pending.slot,
                        pending.build.value(),
                    ),
                );
                self.failed_swaps.insert(pending.slot, fail_marker);
                return Ok(());
            }
            Answered::No(why) => {
                turn.log(
                    Level::Warn,
                    format_args!(
                        "reactive swap for {:?} build {} could not read `.wasm` artifact ({why:?}); keeping previous live actor",
                        pending.slot,
                        pending.build.value(),
                    ),
                );
                self.failed_swaps.insert(pending.slot, fail_marker);
                return Ok(());
            }
        };

        let raw = turn.read(&payload);
        let budget_bytes = raw.len().saturating_mul(4).max(AGENT_JOURNAL_DECODE_BUDGET_BYTES);
        let mut budget = Budget::new(budget_bytes);
        let wasm = match from_bytes::<Blob>(raw, &mut budget) {
            Ok(Blob(bytes)) => bytes,
            Err(_) => raw.to_vec(),
        };

        let manifest = match read_agent_manifest(&wasm) {
            Ok(manifest) => manifest,
            Err(error) => {
                turn.log(
                    Level::Warn,
                    format_args!(
                        "reactive swap for {:?} build {} rejected by `bloomery.agents` manifest ({error}); keeping previous live actor",
                        pending.slot,
                        pending.build.value(),
                    ),
                );
                self.failed_swaps.insert(pending.slot, fail_marker);
                return Ok(());
            }
        };

        let desired_archetype = match pending.slot {
            SwapSlot::Human => HumanActor::NAME,
            SwapSlot::Agent(agent_id) => match self.roster.get(agent_id) {
                Some(record) => record.archetype.clone(),
                None => return Ok(()),
            },
        };
        let Some(actor_kind) = resolve_manifest_actor_kind(&desired_archetype, &manifest) else {
            turn.log(
                Level::Warn,
                format_args!(
                    "reactive swap for {:?} build {} does not declare `{desired_archetype}`; keeping previous live actor",
                    pending.slot,
                    pending.build.value(),
                ),
            );
            self.failed_swaps.insert(pending.slot, fail_marker);
            return Ok(());
        };

        let Ok(blob) = turn.put(wasm) else {
            turn.log(
                Level::Warn,
                format_args!(
                    "reactive swap for {:?} build {} `.wasm` could not be placed in transport; keeping previous live actor",
                    pending.slot,
                    pending.build.value(),
                ),
            );
            self.failed_swaps.insert(pending.slot, fail_marker);
            return Ok(());
        };

        pending.phase = ReactiveSwapPhase::Staging { actor_kind, blob: blob.clone(), retried_library: false };
        self.pending_swaps.insert(swap_id, pending);
        turn.to(path::<Library>(())).ask(&StageBytes { module: blob }, &HotSwapStaging { swap_id })?;
        Ok(())
    }

    /// Retries `Library::StageBytes` once `Library` finishes opening with `Defaults`.
    pub fn finish_reactive_swap_library_opened(
        &mut self,
        swap_id: u64,
        answered: &Answered<Defaulted>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(mut pending) = self.pending_swaps.remove(&swap_id) else {
            return Ok(());
        };
        let fail_marker = FailedSwapTarget { tree: pending.tree, wasm: pending.wasm };
        if !matches!(answered, Answered::Yes(Defaulted::Taken { .. })) {
            turn.log(
                Level::Warn,
                format_args!(
                    "Library could not open for {:?} reactive swap ({answered:?}); keeping previous live actor",
                    pending.slot,
                ),
            );
            self.failed_swaps.insert(pending.slot, fail_marker);
            return Ok(());
        }
        let ReactiveSwapPhase::OpeningLibrary { actor_kind, blob } = pending.phase else {
            self.failed_swaps.insert(pending.slot, fail_marker);
            return Ok(());
        };
        pending.phase = ReactiveSwapPhase::Staging { actor_kind, blob: blob.clone(), retried_library: true };
        self.pending_swaps.insert(swap_id, pending);
        turn.to(path::<Library>(())).ask(&StageBytes { module: blob }, &HotSwapStaging { swap_id })?;
        Ok(())
    }

    /// Initiates same-slot ADR-0076 respawn once `Library::StageBytes` succeeds, keeping the previous live actor
    /// intact if staging fails or if the slot's desired target already moved on.
    pub fn finish_reactive_swap_staged(
        &mut self,
        swap_id: u64,
        answered: Answered<BytesStaged>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(mut pending) = self.pending_swaps.remove(&swap_id) else {
            return Ok(());
        };
        let fail_marker = FailedSwapTarget { tree: pending.tree, wasm: pending.wasm };
        let ReactiveSwapPhase::Staging { actor_kind, blob: module_blob, retried_library } = pending.phase else {
            self.failed_swaps.insert(pending.slot, fail_marker);
            return Ok(());
        };

        match answered {
            Answered::Yes(BytesStaged::Unopened) if !retried_library => {
                pending.phase = ReactiveSwapPhase::OpeningLibrary { actor_kind, blob: module_blob };
                self.pending_swaps.insert(swap_id, pending);
                turn.to(path::<Library>(()))
                    .ask(&Defaults { modules: Vec::new() }, &OpeningAgentLibrary::HotSwap { swap_id })?;
                Ok(())
            }
            Answered::Yes(BytesStaged::Staged { kinds }) => {
                if !kinds.contains(&actor_kind) {
                    turn.log(
                        Level::Warn,
                        format_args!(
                            "staged build {} for {:?} does not export `{actor_kind}` (exported: {kinds:?}); keeping previous live actor",
                            pending.build.value(),
                            pending.slot,
                        ),
                    );
                    self.failed_swaps.insert(pending.slot, fail_marker);
                    return Ok(());
                }

                if !self.slot_still_wants_locked(pending.slot, &pending.branch, pending.tree) {
                    return match pending.slot {
                        SwapSlot::Human => self.reconcile_human(turn),
                        SwapSlot::Agent(id) => self.reconcile_agent(id, turn),
                    };
                }

                let target = ActiveActorTarget::Locked {
                    branch: pending.branch.clone(),
                    tree: pending.tree,
                    wasm: pending.wasm,
                };
                self.schedule_or_spawn_slot(
                    pending.slot,
                    actor_kind,
                    SwapOrigin::Locked(module_blob),
                    target,
                    KnownGoodWasm::Verified(pending.wasm),
                    FailedSwapMarker::Candidate(fail_marker),
                    turn,
                )
            }
            other => {
                turn.log(
                    Level::Warn,
                    format_args!(
                        "Library::StageBytes refused build {} for {:?} ({other:?}); keeping previous live actor",
                        pending.build.value(),
                        pending.slot,
                    ),
                );
                self.failed_swaps.insert(pending.slot, fail_marker);
                Ok(())
            }
        }
    }

    fn slot_still_wants_locked(&self, slot: SwapSlot, branch: &HeadRef, tree: Ref<Tree>) -> bool {
        let desired_branch = match slot {
            SwapSlot::Human => match &self.human_code_source {
                CodeSource::Branch(b) => b.clone(),
                CodeSource::Inherit => return false,
            },
            SwapSlot::Agent(agent_id) => {
                let Some(record) = self.roster.get(agent_id) else {
                    return false;
                };
                if !record.is_active() {
                    return false;
                }
                match effective_code_source(&self.roster, agent_id) {
                    Ok(ResolvedCodeSource::Branch { branch: b, .. }) => b,
                    _ => return false,
                }
            }
        };
        if desired_branch != *branch {
            return false;
        }
        branch.to_symbol().ok().and_then(|sym| self.branch_trees.get(&sym).copied()) == Some(tree)
    }

    /// Either spawns immediately at the logical slot (when vacant) or terminates the currently bound child generation
    /// first and queues a [`PendingRespawn`] so `on_ended` spawns the replacement at the exact same logical slot
    /// (native ADR-0076 generation bump, zero `next_spawn_slot`).
    #[allow(clippy::too_many_arguments, reason = "same-slot respawn carries typed origin, target, and rollback guard")]
    fn schedule_or_spawn_slot(
        &mut self,
        slot: SwapSlot,
        actor_kind: KindName,
        origin: SwapOrigin,
        target: ActiveActorTarget,
        good_wasm: KnownGoodWasm,
        fail_marker: FailedSwapMarker,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let fallback = self.last_known_good.get(&slot).cloned().unwrap_or(LastKnownGood::None);
        let existing_child = match slot {
            SwapSlot::Human => match &self.live_human {
                LiveHumanActor::Live { mailbox, .. } => Some(mailbox.erase()),
                LiveHumanActor::Unspawned => None,
            },
            SwapSlot::Agent(agent_id) => self.live_actors.get(&agent_id).map(|live| live.actor.erase()),
        };

        if let Some(old_ref) = existing_child {
            let old_id = old_ref.id();
            let pending = PendingRespawn {
                slot,
                next_actor_kind: actor_kind,
                next_origin: origin,
                next_target: target,
                next_good_wasm: good_wasm,
                fail_marker,
                fallback,
            };
            if turn.terminate_child(old_ref) {
                self.pending_respawns.push((old_id, pending));
                return Ok(());
            }
            // Old child already ended before this turn: clear stale handle and spawn immediately at the same slot.
            match slot {
                SwapSlot::Human => self.live_human = LiveHumanActor::Unspawned,
                SwapSlot::Agent(id) => {
                    self.live_actors.remove(&id);
                }
            }
            return self.execute_slot_spawn(pending, turn);
        }

        self.execute_slot_spawn(
            PendingRespawn {
                slot,
                next_actor_kind: actor_kind,
                next_origin: origin,
                next_target: target,
                next_good_wasm: good_wasm,
                fail_marker,
                fallback,
            },
            turn,
        )
    }

    /// Completes a queued same-slot respawn when the retiring generation finishes terminating, or rolls back to
    /// last-known-good if a newly spawned candidate generation faults during `begin()`.
    ///
    /// Returns `true` when `ended_id` belonged to a pending respawn or rollback guard.
    pub fn handle_hot_swap_child_ended(&mut self, ended_id: ActorId, turn: &mut Turn<'_, Self>) -> Result<bool, Fault> {
        if let Some(idx) = self.pending_respawns.iter().position(|(id, _)| *id == ended_id) {
            let (_, pending) = self.pending_respawns.swap_remove(idx);
            self.execute_slot_spawn(pending, turn)?;
            return Ok(true);
        }

        if let Some(idx) = self.awaiting_begin_rollback.iter().position(|(id, _)| *id == ended_id) {
            let (_, guard) = self.awaiting_begin_rollback.swap_remove(idx);
            turn.log(
                Level::Warn,
                format_args!(
                    "candidate generation for {:?} ended before completing `begin()`; rolling back to last-known-good",
                    guard.slot,
                ),
            );
            if let FailedSwapMarker::Candidate(marker) = guard.fail_marker {
                self.failed_swaps.insert(guard.slot, marker);
            }
            self.respawn_fallback(guard.slot, guard.fallback, turn)?;
            return Ok(true);
        }

        Ok(false)
    }

    /// Confirms a newly spawned generation after `AgentBusEvent::Registered` arrives, promoting its `(origin, blob)`
    /// to last-known-good and updating its concrete `ActorPath` (including ADR-0076 generation suffix).
    pub fn confirm_generation_registered(
        &mut self,
        logical: &ActorPath,
        concrete: &ActorPath,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let LiveHumanActor::Live { mailbox, logical_path, concrete_path, .. } = &mut self.live_human {
            if *logical_path == *logical {
                *concrete_path = concrete.clone();
                let actor_id = mailbox.id();
                if let Some(idx) = self.awaiting_begin_rollback.iter().position(|(id, _)| *id == actor_id) {
                    let (_, guard) = self.awaiting_begin_rollback.swap_remove(idx);
                    self.last_known_good.insert(guard.slot, guard.next_lkg);
                    self.failed_swaps.remove(&guard.slot);
                }
                self.flush_pending_human_notices(turn)?;
                self.request_human_inbox_refresh(turn)?;
                return Ok(());
            }
        }

        if let Some(agent_id) = self.roster.find_by_actor_path(logical) {
            if let Some(live) = self.live_actors.get_mut(&agent_id) {
                if live.logical_path == *logical {
                    live.concrete_path = concrete.clone();
                    let actor_id = live.actor.id();
                    if let Some(idx) = self.awaiting_begin_rollback.iter().position(|(id, _)| *id == actor_id) {
                        let (_, guard) = self.awaiting_begin_rollback.swap_remove(idx);
                        self.last_known_good.insert(guard.slot, guard.next_lkg);
                        self.failed_swaps.remove(&guard.slot);
                        if let KnownGoodWasm::Verified(wasm) = guard.next_good_wasm {
                            let _ = record_good_wasm(&mut self.roster, agent_id, wasm);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn execute_slot_spawn(&mut self, pending: PendingRespawn, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let next_lkg = match (&pending.next_origin, &pending.next_target) {
            (SwapOrigin::Head, _) => LastKnownGood::Head { actor_kind: pending.next_actor_kind.clone() },
            (SwapOrigin::Locked(blob), ActiveActorTarget::Locked { branch, tree, wasm }) => LastKnownGood::Locked {
                actor_kind: pending.next_actor_kind.clone(),
                branch: branch.clone(),
                tree: *tree,
                wasm: *wasm,
                blob: blob.clone(),
            },
            (SwapOrigin::Locked(_), ActiveActorTarget::Head) => {
                LastKnownGood::Head { actor_kind: pending.next_actor_kind.clone() }
            }
        };
        let origin = match &pending.next_origin {
            SwapOrigin::Head => Origin::Head,
            SwapOrigin::Locked(blob) => Origin::Locked(blob),
        };

        match pending.slot {
            SwapSlot::Human => {
                let spawned = turn.spawn_named_from::<HumanMailbox>(
                    origin,
                    &pending.next_actor_kind,
                    &(),
                    &HumanActorConfig::default(),
                );
                let mailbox = match spawned {
                    Ok(mailbox) => mailbox,
                    Err(refused) => {
                        turn.log(
                            Level::Warn,
                            format_args!(
                                "failed to spawn HumanActor `{}` ({refused:?}); rolling back to last-known-good",
                                pending.next_actor_kind,
                            ),
                        );
                        if let FailedSwapMarker::Candidate(marker) = pending.fail_marker {
                            self.failed_swaps.insert(SwapSlot::Human, marker);
                        }
                        return self.respawn_fallback(SwapSlot::Human, pending.fallback, turn);
                    }
                };
                let logical_path = colony_human_path(turn.path());
                turn.watch(mailbox);
                let identity = self.human_identity();
                turn.to(mailbox).send(&identity)?;
                let state_key = self.normalize_saved_state_path(&logical_path);
                if let Some(raw_state) = self.saved_actor_states.get(&state_key) {
                    if let Ok(state_envelope) = turn.put(raw_state.clone()) {
                        turn.to(mailbox).send(&AgentStateRestore { state_envelope })?;
                    }
                }
                self.live_human = LiveHumanActor::Live {
                    mailbox,
                    logical_path: logical_path.clone(),
                    concrete_path: logical_path,
                    target: pending.next_target,
                };
                self.awaiting_begin_rollback.push((
                    mailbox.id(),
                    AwaitingBeginRollback {
                        slot: SwapSlot::Human,
                        next_good_wasm: pending.next_good_wasm,
                        next_lkg,
                        fail_marker: pending.fail_marker,
                        fallback: pending.fallback,
                    },
                ));
                self.flush_pending_human_notices(turn)?;
                self.request_human_inbox_refresh(turn)?;
                self.publish_colony_snapshot(turn)
            }
            SwapSlot::Agent(agent_id) => {
                let key = u64::from(agent_id.raw());
                let spawned = spawn_keyed_agent_actor(turn, origin, &pending.next_actor_kind, key);
                let (new_actor, segment) = match spawned {
                    Ok(pair) => pair,
                    Err(refused) => {
                        turn.log(
                            Level::Warn,
                            format_args!(
                                "failed to spawn `{}` for agent {agent_id} ({refused:?}); rolling back to last-known-good",
                                pending.next_actor_kind,
                            ),
                        );
                        if let FailedSwapMarker::Candidate(marker) = pending.fail_marker {
                            self.failed_swaps.insert(SwapSlot::Agent(agent_id), marker);
                        }
                        return self.respawn_fallback(SwapSlot::Agent(agent_id), pending.fallback, turn);
                    }
                };

                let logical_path = turn.path().child(&segment).unwrap_or_else(|_| turn.path().clone());
                let _ = self.roster.bind_actor(agent_id, logical_path.clone());
                turn.watch(new_actor);
                let identity = self.identity_for(agent_id);
                turn.to(new_actor).send(&identity)?;
                let is_held = self.roster.get(agent_id).is_some_and(AgentRecord::is_held);
                let state_key = self.normalize_saved_state_path(&logical_path);
                if let Some(raw_state) = self.saved_actor_states.get(&state_key) {
                    if let Ok(state_envelope) = turn.put(raw_state.clone()) {
                        turn.to(new_actor).send(&AgentStateRestore { state_envelope })?;
                        // An agent's own code may save that it was paused, and the resume since have reached nobody.
                        if !is_held {
                            turn.to(new_actor).send(&AgentControl::Resume)?;
                        }
                    }
                }
                // A pause sent while the slot stood empty reached nobody. It goes ahead of all other mail, and after
                // the saved state, which may predate it.
                if is_held {
                    turn.to(new_actor).send(&AgentControl::Pause)?;
                }

                self.live_actors.insert(
                    agent_id,
                    LiveAgentActor {
                        actor: new_actor,
                        logical_path: logical_path.clone(),
                        concrete_path: logical_path,
                        target: pending.next_target,
                    },
                );
                self.awaiting_begin_rollback.push((
                    new_actor.id(),
                    AwaitingBeginRollback {
                        slot: SwapSlot::Agent(agent_id),
                        next_good_wasm: pending.next_good_wasm,
                        next_lkg,
                        fail_marker: pending.fail_marker,
                        fallback: pending.fallback,
                    },
                ));
                self.publish_colony_snapshot(turn)
            }
        }
    }

    fn respawn_fallback(
        &mut self,
        slot: SwapSlot,
        fallback: LastKnownGood,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match fallback {
            LastKnownGood::None => Ok(()),
            LastKnownGood::Head { actor_kind } => self.execute_slot_spawn(
                PendingRespawn {
                    slot,
                    next_actor_kind: actor_kind,
                    next_origin: SwapOrigin::Head,
                    next_target: ActiveActorTarget::Head,
                    next_good_wasm: KnownGoodWasm::None,
                    fail_marker: FailedSwapMarker::None,
                    fallback: LastKnownGood::None,
                },
                turn,
            ),
            LastKnownGood::Locked { actor_kind, branch, tree, wasm, blob } => self.execute_slot_spawn(
                PendingRespawn {
                    slot,
                    next_actor_kind: actor_kind,
                    next_origin: SwapOrigin::Locked(blob),
                    next_target: ActiveActorTarget::Locked { branch, tree, wasm },
                    next_good_wasm: KnownGoodWasm::Verified(wasm),
                    fail_marker: FailedSwapMarker::None,
                    fallback: LastKnownGood::None,
                },
                turn,
            ),
        }
    }

    /// Resolves the published `KindName` in `self.published_kinds` for `archetype`, upgrading the lightweight
    /// `bloomery.agent.default` stub onto the editable `bloomery.agents.default_agent` when published.
    fn resolve_published_actor_kind(&self, archetype: &KindName) -> Option<KindName> {
        if self.published_kinds.contains_key(archetype) {
            return Some(archetype.clone());
        }
        if *archetype == aethereal_bloomery_agent::DefaultAgent::NAME
            && self.published_kinds.contains_key(&aethereal_bloomery_agents::DefaultAgent::NAME)
        {
            return Some(aethereal_bloomery_agents::DefaultAgent::NAME);
        }
        None
    }

    /// Looks up a completed Sabi build for `(tree, crate_dir_or_name)`.
    pub fn find_completed_build(&self, tree: Ref<Tree>, crate_dir_or_name: &str) -> Option<CompletedBuildRecord> {
        let key = TreeCrateKey::new(tree, crate_dir_or_name);
        self.completed_by_tree.get(&key).cloned()
    }
}

/// Normalizes a crate directory or crate name (`-` -> `_`, lowercase, trailing leaf) into a canonical lookup key.
#[must_use]
pub fn normalize_crate_key(crate_dir_or_name: &str) -> Str {
    let trimmed = crate_dir_or_name.trim().trim_end_matches('/');
    let leaf = trimmed.rsplit('/').next().unwrap_or(trimmed);
    let mut normalized = String::with_capacity(leaf.len());
    for ch in leaf.chars() {
        if ch == '-' {
            normalized.push('_');
        } else {
            normalized.push(ch.to_ascii_lowercase());
        }
    }
    Str::from_owned(normalized)
}

/// Resolves the exported `actor_kind` inside `manifest` matching `archetype` (upgrading the lightweight
/// `bloomery.agent.default` stub smoothly onto the real editable `bloomery.agents.default_agent`).
fn resolve_manifest_actor_kind(archetype: &KindName, manifest: &AgentBundleManifest) -> Option<KindName> {
    if manifest.agent(archetype).is_some() {
        return Some(archetype.clone());
    }
    if *archetype == aethereal_bloomery_agent::DefaultAgent::NAME
        && manifest.agent(&aethereal_bloomery_agents::DefaultAgent::NAME).is_some()
    {
        return Some(aethereal_bloomery_agents::DefaultAgent::NAME);
    }
    None
}

/// Spawns one keyed `#[agent]` guest instance from `origin` (`Origin::Head` or `Origin::Locked`) at its stable
/// logical key `slot_key` (`u64::from(agent_id.raw())`).
fn spawn_keyed_agent_actor(
    turn: &mut Turn<'_, Colony>,
    origin: Origin<'_>,
    actor_kind: &KindName,
    slot_key: u64,
) -> Result<(ProtocolRef<AgentActor>, PathSegment), Refused> {
    let segment = PathSegment::new(actor_kind.clone(), &slot_key);
    if *actor_kind == aethereal_bloomery_agents::DefaultAgent::NAME {
        let actor = turn.spawn_named_from::<AgentActor>(
            origin,
            actor_kind,
            &slot_key,
            &aethereal_bloomery_agents::DefaultAgentConfig::default(),
        )?;
        return Ok((actor, segment));
    }
    if *actor_kind == aethereal_bloomery_agents::BuildMedic::NAME {
        let actor = turn.spawn_named_from::<AgentActor>(
            origin,
            actor_kind,
            &slot_key,
            &aethereal_bloomery_agents::BuildMedicConfig::default(),
        )?;
        return Ok((actor, segment));
    }
    if *actor_kind == aethereal_bloomery_agent::DefaultAgent::NAME {
        let actor = turn.spawn_named_from::<AgentActor>(
            origin,
            actor_kind,
            &slot_key,
            &aethereal_bloomery_agent::DefaultAgentConfig,
        )?;
        return Ok((actor, segment));
    }

    let key = KeyName::parse(text!("{slot_key}").as_str());
    let raw_segment = match key.as_ref() {
        Some(key_name) => PathSegment::instanced(actor_kind.clone(), key_name.clone()),
        None => PathSegment::new(actor_kind.clone(), &()),
    };
    let actor = turn.spawn_named_raw_from::<AgentActor>(origin, actor_kind, key.as_ref(), &[])?;
    Ok((actor, raw_segment))
}
