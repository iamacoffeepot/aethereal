//! Live `#[agent]` WASM actor spawning and reactive `(tree_hash, crate)` hot-reload for [`AgentBridge`]
//! (Bloomery ADR-0005 §2.6–2.8).
//!
//! Spawns live `AgentActor` instances on `Origin::Head` for `CodeSource::Inherit` agents once `ACTIVE_AGENTS` has
//! published to `Library`, and reactively stages and swaps locked `Origin::Locked` instances whenever a `Branch(head)`
//! agent's branch tree matches a completed Sabi build in `Journal` (covering both branch advances and reverts),
//! keeping the previous live actor intact on any manifest, staging, or spawn failure.

use super::super::code::{ResolvedCodeSource, effective_code_source, record_good_wasm, resolve_builtin_agent_source};
use super::super::loader::AGENT_JOURNAL_DECODE_BUDGET_BYTES;
use super::super::roster::{AgentLineage, KnownGoodWasm};
use super::{AgentBridge, OpeningAgentLibrary, ReadingAgents};
use aethereal_actor::{Answered, Bytes, Fault, Level, Origin, ProtocolRef, Refused, Spawn, Turn, path};
use aethereal_bloomery_agent::{
    AgentActor, AgentBundleManifest, AgentBus, AgentControl, AgentIdentity, BindAgentActor, DeliverIdentity,
    SessionScope, SupervisionScope, read_agent_manifest,
};
use aethereal_bloomery_journal::{AgentId, ArtifactRead, Blob, HeadRef, Journal, ReadArtifact, Ref, Seq};
use aethereal_bloomery_tree::Tree;
use aethereal_data::{
    ActorPath, Bound, Budget, Key, KeyName, Kind, KindName, PathSegment, Plain, Str, from_bytes, text,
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

/// Recorded `BuildCompleted` metadata indexed by `(tree, crate_key)` in [`AgentBridge`].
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

/// Recorded `BuildFailed` metadata indexed by request `Seq` in [`AgentBridge`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.failed_build")]
pub struct FailedBuildRecord {
    pub target: Str,
    pub failed_crate: Str,
    pub detail: Str,
}

/// Which module origin a bridge-managed live `#[agent]` WASM actor is currently running on.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.active_actor_target")]
pub enum ActiveActorTarget {
    /// Running on the live published `Origin::Head` from `ACTIVE_AGENTS` (`Library` upgrades in place).
    Head,
    /// Running on a locked `Origin::Locked` module blob built from `(branch, tree, wasm)`.
    Locked { branch: HeadRef, tree: Ref<Tree>, wasm: Ref<Blob> },
}

/// Live `AgentActor` instance spawned and managed directly by [`AgentBridge`].
#[derive(Bound)]
#[kind(name = "bloomery.agent_bridge.live_actor")]
pub struct LiveAgentActor {
    pub actor: ProtocolRef<AgentActor>,
    pub path: ActorPath,
    pub target: ActiveActorTarget,
}

/// Last `(tree, wasm)` candidate that failed manifest validation, `Library::StageBytes`, or spawn for an agent, kept
/// so reconciliation never spins in a retry loop while keeping the previous live actor untouched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.failed_swap_target")]
pub struct FailedSwapTarget {
    pub tree: Ref<Tree>,
    pub wasm: Ref<Blob>,
}

/// Ask context for `Library::StageBytes` during a reactive `(tree, crate)` branch hot-reload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_bridge.hot_swap_staging")]
pub struct HotSwapStaging {
    pub swap_id: u64,
}

/// Typed state-machine phase for one in-flight reactive swap.
#[derive(Bound)]
#[kind(name = "bloomery.agent_bridge.reactive_swap_phase")]
pub enum ReactiveSwapPhase {
    /// Waiting for `Journal::ReadArtifact` to return the candidate `.wasm` blob.
    ReadingArtifact,
    /// Waiting for `Library::Defaults` before retrying `Library::StageBytes`.
    OpeningLibrary { actor_kind: KindName, blob: Bytes },
    /// Waiting for `Library::StageBytes` to compile and commit the locked `.wasm` blob.
    Staging { actor_kind: KindName, blob: Bytes, retried_library: bool },
}

/// In-flight reactive swap reading a candidate `.wasm` from `Journal` and staging it via `Library::StageBytes`.
#[derive(Bound)]
#[kind(name = "bloomery.agent_bridge.pending_reactive_swap")]
pub struct PendingReactiveSwap {
    pub agent_id: AgentId,
    pub branch: HeadRef,
    pub tree: Ref<Tree>,
    pub build: Seq,
    pub wasm: Ref<Blob>,
    pub phase: ReactiveSwapPhase,
}

impl AgentBridge {
    /// Allocates a unique slot key for spawning a fresh `AgentActor` instance without colliding with prior instances.
    fn alloc_spawn_slot(&mut self) -> u64 {
        let slot = self.next_spawn_slot;
        self.next_spawn_slot = self.next_spawn_slot.saturating_add(1);
        slot
    }

    /// Computes authoritative [`AgentIdentity`] for `agent_id` from current ACP session scopes and supervision parent.
    pub(super) fn identity_for(&self, agent_id: AgentId) -> AgentIdentity {
        let own_scope =
            self.session_scopes.get(&agent_id).copied().map_or(SessionScope::Inactive, SessionScope::Active);
        let supervision = match self.roster.get(agent_id).map(|record| record.lineage) {
            Some(AgentLineage::Child { parent }) => {
                let parent_scope =
                    self.session_scopes.get(&parent).copied().map_or(SessionScope::Inactive, SessionScope::Active);
                SupervisionScope::Child { parent_scope }
            }
            Some(AgentLineage::Root) | None => SupervisionScope::Root,
        };
        AgentIdentity { agent_id, own_scope, supervision }
    }

    /// Delivers fresh [`AgentIdentity`] to `agent_id`'s live actor (directly if bridge-managed, else via `AgentBus`).
    pub(super) fn deliver_identity(&self, agent_id: AgentId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let identity = self.identity_for(agent_id);
        if let Some(live) = self.live_actors.get(&agent_id) {
            turn.to(live.actor).send(&identity)?;
        } else {
            turn.to(path::<AgentBus>(())).send(&DeliverIdentity { target: agent_id, identity })?;
        }
        Ok(())
    }

    /// Delivers fresh [`AgentIdentity`] to `agent_id` and every direct child (whose `parent_scope` is `agent_id`'s
    /// own session scope).
    pub(super) fn deliver_identity_and_children(
        &self,
        agent_id: AgentId,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.deliver_identity(agent_id, turn)?;
        let children: Vec<AgentId> = self.roster.get(agent_id).map(|r| r.children.clone()).unwrap_or_default();
        for child_id in children {
            self.deliver_identity(child_id, turn)?;
        }
        Ok(())
    }

    /// Clears cached failed-swap suppression for `agent_id` and all its active descendants (e.g. after a code source
    /// switch or new build).
    pub(super) fn clear_failed_swaps_subtree(&mut self, root: AgentId) {
        if let Ok(ids) = self.roster.active_subtree(root) {
            for id in ids {
                self.failed_swaps.remove(&id);
            }
        } else {
            self.failed_swaps.remove(&root);
        }
    }

    /// Reconciles every non-archived agent in the roster against published `ACTIVE_AGENTS` heads and completed Sabi
    /// builds keyed by `(tree_hash, crate)`.
    pub(super) fn reconcile_all_agents(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let ids: Vec<AgentId> = self.roster.iter().map(|record| record.agent_id).collect();
        for agent_id in ids {
            self.reconcile_agent(agent_id, turn)?;
        }
        Ok(())
    }

    /// Reconciles one agent's live `AgentActor` WASM instance with its effective [`ResolvedCodeSource`].
    pub(super) fn reconcile_agent(&mut self, agent_id: AgentId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(record) = self.roster.get(agent_id).cloned() else {
            return Ok(());
        };
        if record.is_archived() {
            return Ok(());
        }

        let Ok(resolved) = effective_code_source(&self.roster, agent_id) else {
            return Ok(());
        };
        let is_externally_bound = record.actor_path.is_bound() && !self.live_actors.contains_key(&agent_id);

        match resolved {
            ResolvedCodeSource::EngineMain => {
                if is_externally_bound {
                    return Ok(());
                }
                if self.live_actors.get(&agent_id).is_some_and(|live| live.target == ActiveActorTarget::Head) {
                    return Ok(());
                }
                let Some(actor_kind) = self.resolve_published_actor_kind(&record.archetype) else {
                    return Ok(());
                };
                self.spawn_and_swap_actor(
                    agent_id,
                    Origin::Head,
                    &actor_kind,
                    ActiveActorTarget::Head,
                    KnownGoodWasm::None,
                    turn,
                )?;
                Ok(())
            }
            ResolvedCodeSource::Branch { branch, .. } => {
                let branch_tree = branch.to_symbol().ok().and_then(|sym| self.branch_trees.get(&sym).copied());
                let crate_dir = resolve_builtin_agent_source(record.archetype.as_str()).1;
                let matching = branch_tree.and_then(|tree| self.find_completed_build(tree, crate_dir));

                if let Some(completed) = matching {
                    let desired = ActiveActorTarget::Locked {
                        branch: branch.clone(),
                        tree: completed.tree,
                        wasm: completed.wasm,
                    };
                    if self.live_actors.get(&agent_id).is_some_and(|live| live.target == desired) {
                        return Ok(());
                    }
                    let fail_marker = FailedSwapTarget { tree: completed.tree, wasm: completed.wasm };
                    if self.failed_swaps.get(&agent_id) == Some(&fail_marker) {
                        return Ok(());
                    }
                    let already_in_flight = self.pending_swaps.values().any(|pending| {
                        pending.agent_id == agent_id && pending.tree == completed.tree && pending.wasm == completed.wasm
                    });
                    if already_in_flight {
                        return Ok(());
                    }

                    let swap_id = self.next_hot_swap_id;
                    self.next_hot_swap_id = self.next_hot_swap_id.saturating_add(1);
                    self.pending_swaps.insert(
                        swap_id,
                        PendingReactiveSwap {
                            agent_id,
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
                if !record.actor_path.is_bound()
                    && let Some(actor_kind) = self.resolve_published_actor_kind(&record.archetype)
                {
                    self.spawn_and_swap_actor(
                        agent_id,
                        Origin::Head,
                        &actor_kind,
                        ActiveActorTarget::Head,
                        KnownGoodWasm::None,
                        turn,
                    )?;
                }
                Ok(())
            }
        }
    }

    /// Validates a fetched candidate `.wasm` artifact's `bloomery.agents` manifest and stages it via
    /// `Library::StageBytes` without modifying `ACTIVE_AGENTS` or `engine/main`.
    pub(super) fn finish_reactive_swap_artifact_read(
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
                        "reactive swap for agent {} build {} `.wasm` artifact missing from Journal; keeping previous live actor",
                        pending.agent_id,
                        pending.build.value(),
                    ),
                );
                self.failed_swaps.insert(pending.agent_id, fail_marker);
                return Ok(());
            }
            Answered::No(why) => {
                turn.log(
                    Level::Warn,
                    format_args!(
                        "reactive swap for agent {} build {} could not read `.wasm` artifact ({why:?}); keeping previous live actor",
                        pending.agent_id,
                        pending.build.value(),
                    ),
                );
                self.failed_swaps.insert(pending.agent_id, fail_marker);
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
                        "reactive swap for agent {} build {} failed `bloomery.agents` validation ({error}); keeping previous live actor",
                        pending.agent_id,
                        pending.build.value(),
                    ),
                );
                self.failed_swaps.insert(pending.agent_id, fail_marker);
                return Ok(());
            }
        };

        let Some(record) = self.roster.get(pending.agent_id) else {
            return Ok(());
        };
        let Some(actor_kind) = resolve_manifest_actor_kind(&record.archetype, &manifest) else {
            turn.log(
                Level::Warn,
                format_args!(
                    "reactive swap for agent {} build {} does not declare `{}` in `bloomery.agents`; keeping previous live actor",
                    pending.agent_id,
                    pending.build.value(),
                    record.archetype,
                ),
            );
            self.failed_swaps.insert(pending.agent_id, fail_marker);
            return Ok(());
        };

        let Ok(module_blob) = turn.put(wasm) else {
            turn.log(
                Level::Warn,
                format_args!(
                    "reactive swap for agent {} build {} could not buffer `.wasm` blob; keeping previous live actor",
                    pending.agent_id,
                    pending.build.value(),
                ),
            );
            self.failed_swaps.insert(pending.agent_id, fail_marker);
            return Ok(());
        };

        pending.phase = ReactiveSwapPhase::Staging { actor_kind, blob: module_blob.clone(), retried_library: false };
        self.pending_swaps.insert(swap_id, pending);
        turn.to(path::<Library>(())).ask(&StageBytes { module: module_blob }, &HotSwapStaging { swap_id })?;
        Ok(())
    }

    /// Retries `Library::StageBytes` once after `Library::Defaults` opens the guest library.
    pub(super) fn finish_reactive_swap_library_ready(
        &mut self,
        swap_id: u64,
        answered: Answered<Defaulted>,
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
                    "Library could not open for agent {} reactive swap ({answered:?}); keeping previous live actor",
                    pending.agent_id,
                ),
            );
            self.failed_swaps.insert(pending.agent_id, fail_marker);
            return Ok(());
        }
        let ReactiveSwapPhase::OpeningLibrary { actor_kind, blob } = pending.phase else {
            self.failed_swaps.insert(pending.agent_id, fail_marker);
            return Ok(());
        };
        pending.phase = ReactiveSwapPhase::Staging { actor_kind, blob: blob.clone(), retried_library: true };
        self.pending_swaps.insert(swap_id, pending);
        turn.to(path::<Library>(())).ask(&StageBytes { module: blob }, &HotSwapStaging { swap_id })?;
        Ok(())
    }

    /// Spawns and binds the locked candidate `AgentActor` after `Library::StageBytes` succeeds, keeping the previous
    /// live actor intact if staging or spawning fails or if the agent's desired target already moved on.
    pub(super) fn finish_reactive_swap_staged(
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
            self.failed_swaps.insert(pending.agent_id, fail_marker);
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
                            "staged build {} for agent {} does not export `{actor_kind}` (exported: {kinds:?}); keeping previous live actor",
                            pending.build.value(),
                            pending.agent_id,
                        ),
                    );
                    self.failed_swaps.insert(pending.agent_id, fail_marker);
                    return Ok(());
                }

                // Re-check that this agent still wants this exact `(branch, tree)` (for example, it did not switch
                // back to `Inherit` or move its branch while `StageBytes` was in flight).
                if !self.agent_still_wants_locked(pending.agent_id, &pending.branch, pending.tree) {
                    return self.reconcile_agent(pending.agent_id, turn);
                }

                let target = ActiveActorTarget::Locked {
                    branch: pending.branch.clone(),
                    tree: pending.tree,
                    wasm: pending.wasm,
                };
                let swapped = self.spawn_and_swap_actor(
                    pending.agent_id,
                    Origin::Locked(&module_blob),
                    &actor_kind,
                    target,
                    KnownGoodWasm::Verified(pending.wasm),
                    turn,
                )?;
                if swapped {
                    self.failed_swaps.remove(&pending.agent_id);
                } else {
                    self.failed_swaps.insert(pending.agent_id, fail_marker);
                }
                Ok(())
            }
            other => {
                turn.log(
                    Level::Warn,
                    format_args!(
                        "Library::StageBytes refused build {} for agent {} ({other:?}); keeping previous live actor",
                        pending.build.value(),
                        pending.agent_id,
                    ),
                );
                self.failed_swaps.insert(pending.agent_id, fail_marker);
                Ok(())
            }
        }
    }

    fn agent_still_wants_locked(&self, agent_id: AgentId, branch: &HeadRef, tree: Ref<Tree>) -> bool {
        let Some(record) = self.roster.get(agent_id) else {
            return false;
        };
        if record.is_archived() {
            return false;
        }
        let Ok(ResolvedCodeSource::Branch { branch: current_branch, .. }) =
            effective_code_source(&self.roster, agent_id)
        else {
            return false;
        };
        if current_branch != *branch {
            return false;
        }
        let current_tree = branch.to_symbol().ok().and_then(|sym| self.branch_trees.get(&sym).copied());
        current_tree == Some(tree)
    }

    /// Spawns a live `AgentActor` from `origin`, binds it in `AgentRoster` + `AgentBus`, delivers authoritative
    /// [`AgentIdentity`], retires the previous live actor cleanly, and publishes the updated colony snapshot.
    ///
    /// Returns `Ok(true)` if the new actor spawned and bound cleanly, or `Ok(false)` if spawning failed (leaving the
    /// previous live actor untouched).
    fn spawn_and_swap_actor(
        &mut self,
        agent_id: AgentId,
        origin: Origin<'_>,
        actor_kind: &KindName,
        target: ActiveActorTarget,
        good_wasm: KnownGoodWasm,
        turn: &mut Turn<'_, Self>,
    ) -> Result<bool, Fault> {
        let slot = self.alloc_spawn_slot();
        let (new_actor, segment) = match spawn_agent_actor(turn, origin, actor_kind, slot) {
            Ok(spawned) => spawned,
            Err(refused) => {
                turn.log(
                    Level::Warn,
                    format_args!(
                        "failed to spawn `{actor_kind}` for agent {agent_id} ({refused:?}); keeping previous live actor"
                    ),
                );
                return Ok(false);
            }
        };

        let bridge_path =
            turn.path_of(turn.me().into()).unwrap_or_else(|| ActorPath::from_root(&PathSegment::new(Self::NAME, &())));
        let Ok(new_path) = bridge_path.child(&segment) else {
            turn.to(new_actor).send(&AgentControl::Archive)?;
            return Ok(false);
        };

        if self.roster.bind_actor(agent_id, new_path.clone()).is_err() {
            turn.to(new_actor).send(&AgentControl::Archive)?;
            return Ok(false);
        }
        if let KnownGoodWasm::Verified(wasm) = good_wasm {
            let _ = record_good_wasm(&mut self.roster, agent_id, wasm);
        }

        turn.watch(new_actor);
        turn.to(path::<AgentBus>(())).send(&BindAgentActor { actor: new_path.clone(), agent_id })?;
        let identity = self.identity_for(agent_id);
        turn.to(new_actor).send(&identity)?;

        let previous = self.live_actors.insert(agent_id, LiveAgentActor { actor: new_actor, path: new_path, target });
        if let Some(old) = previous
            && old.actor.id() != new_actor.id()
        {
            turn.to(old.actor).send(&AgentControl::Archive)?;
        }

        self.publish_colony_snapshot(turn)?;
        Ok(true)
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
    fn find_completed_build(&self, tree: Ref<Tree>, crate_dir_or_name: &str) -> Option<CompletedBuildRecord> {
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

/// Spawns one `#[agent]` guest instance from `origin` (`Origin::Head` or `Origin::Locked`) with its typed startup
/// configuration.
fn spawn_agent_actor(
    turn: &mut Turn<'_, AgentBridge>,
    origin: Origin<'_>,
    actor_kind: &KindName,
    slot: u64,
) -> Result<(ProtocolRef<AgentActor>, PathSegment), Refused> {
    let segment = PathSegment::new(actor_kind.clone(), &slot);
    if *actor_kind == aethereal_bloomery_agents::DefaultAgent::NAME {
        let actor = turn.spawn_named_from::<AgentActor>(
            origin,
            actor_kind,
            &slot,
            &aethereal_bloomery_agents::DefaultAgentConfig::default(),
        )?;
        return Ok((actor, segment));
    }
    if *actor_kind == aethereal_bloomery_agents::BuildMedic::NAME {
        let actor = turn.spawn_named_from::<AgentActor>(
            origin,
            actor_kind,
            &slot,
            &aethereal_bloomery_agents::BuildMedicConfig::default(),
        )?;
        return Ok((actor, segment));
    }
    if *actor_kind == aethereal_bloomery_agents::HumanActor::NAME {
        let actor = turn.spawn_named_from::<AgentActor>(
            origin,
            actor_kind,
            &(),
            &aethereal_bloomery_agents::HumanActorConfig::default(),
        )?;
        return Ok((actor, PathSegment::new(actor_kind.clone(), &())));
    }
    if *actor_kind == aethereal_bloomery_agent::DefaultAgent::NAME {
        let actor = turn.spawn_named_from::<AgentActor>(
            origin,
            actor_kind,
            &slot,
            &aethereal_bloomery_agent::DefaultAgentConfig,
        )?;
        return Ok((actor, segment));
    }

    let key = KeyName::parse(text!("{slot}").as_str());
    let raw_segment = match key.as_ref() {
        Some(key_name) => PathSegment::instanced(actor_kind.clone(), key_name.clone()),
        None => PathSegment::new(actor_kind.clone(), &()),
    };
    let actor = turn.spawn_named_raw_from::<AgentActor>(origin, actor_kind, key.as_ref(), &[])?;
    Ok((actor, raw_segment))
}
