//! Durable multi-agent vocabulary and [`AgentView`] projection for Bloomery.
//!
//! Every agent (Main and background agents alike) runs on its own zero-copy Merkle branch and shares one unified
//! durable model:
//! - Mutable properties ([`AgentRenamed`], [`AgentRescoped`], [`AgentPinned`], [`AgentConfigChanged`])
//! - Orthogonal roster visibility ([`AgentRosterState`]: Sticky + LRU `Active`, `Recent` overflow, explicit `Archived`,
//!   and soft-hidden `Deleted`)
//! - Append-only display timeline ([`AgentTimelineItem`]) that survives `/compact` (`SessionCompacted`) and `gen + 1`
//!   handoffs ([`AgentGenerationOpened`]) without erasing visible history.

mod events;
mod fold;
mod snapshot;
#[cfg(test)]
mod tests;
mod types;

pub use events::{
    AgentConfigChanged, AgentCreated, AgentGenerationOpened, AgentPatchClosed, AgentPatchLinked, AgentPinned,
    AgentPrompted, AgentRenamed, AgentRescoped, AgentRosterChanged,
};
pub use snapshot::{
    AgentAnswer, AgentColonyEntry, AgentColonySnapshot, AgentDetail, AgentGeneration, AgentLastTurn, AgentQuery,
    AgentRosterSnapshot, AgentSavedState, AgentSummary, AgentTimelineItem, LinkedPatch,
};
pub use types::{
    AgentConfig, AgentId, AgentModelChoice, AgentPhase, AgentRole, AgentRosterState, AgentScope, AgentSessionId,
    AgentThoughtLevel, DEFAULT_ACTIVE_LRU_CAP, HeadRef, ProjectId, StageId, SwarmRunId, agent_wire_session_id,
};

use aethereal_bloomery_agent::{AgentPauseChanged, AgentStateSaved};
use aethereal_bloomery_journal::{DispatchOutcome, Entry, HeadMoved, Ref, Seq, Symbol};
use aethereal_bloomery_llm::{
    SessionCancelled, SessionCompacted, SessionFaulted, SessionId, ToolCallSettled, TurnCompleted, UserPrompted,
};
use aethereal_bloomery_reactor::view;
use aethereal_bloomery_tree::Commit;
use aethereal_data::{ActorPath, KindId, SchemaNodes, Str, text};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

/// Internal per-agent state folded by [`AgentView`].
#[derive(Debug, Clone, PartialEq, Eq)]
struct AgentRecord {
    agent_id: AgentId,
    role: AgentRole,
    scope: AgentScope,
    title: Str,
    session: SessionId,
    generation: u32,
    branch: HeadRef,
    base_commit: Option<Ref<Commit>>,
    phase: AgentPhase,
    pinned: bool,
    roster_state: AgentRosterState,
    config: AgentConfig,
    last_activity_seq: Seq,
    created_at_seq: Seq,
    updated_at_seq: Seq,
    detail: Str,
    system_prompt: Str,
    generations: Vec<AgentGeneration>,
    patches: Vec<LinkedPatch>,
    timeline: Vec<AgentTimelineItem>,
    last_turn: AgentLastTurn,
    last_prompt_seq: Seq,
    last_settle_seq: Seq,
    archive_count: u32,
}

impl AgentRecord {
    fn open_patch_count(&self) -> u32 {
        u32::try_from(self.patches.iter().filter(|patch| patch.open).count()).unwrap_or(u32::MAX)
    }

    fn is_sticky(&self) -> bool {
        self.role == AgentRole::Main || self.pinned || self.phase == AgentPhase::Running || self.open_patch_count() > 0
    }

    fn behind_main(&self, main_commit: Option<Ref<Commit>>, branch_commits: &BTreeMap<Symbol, Ref<Commit>>) -> bool {
        let Some(main) = main_commit else {
            return false;
        };
        let tip = self.branch.to_symbol().ok().and_then(|sym| branch_commits.get(&sym).copied()).or(self.base_commit);
        tip.is_some_and(|commit| commit != main)
    }

    fn summary(
        &self,
        effective_bucket: AgentRosterState,
        main_commit: Option<Ref<Commit>>,
        branch_commits: &BTreeMap<Symbol, Ref<Commit>>,
    ) -> AgentSummary {
        AgentSummary {
            agent_id: self.agent_id,
            role: self.role,
            scope: self.scope,
            title: self.title.clone(),
            session: self.session.clone(),
            generation: self.generation,
            branch: self.branch.clone(),
            base_commit: self.base_commit,
            phase: self.phase,
            pinned: self.pinned,
            sticky: self.is_sticky(),
            roster_state: self.roster_state,
            effective_bucket,
            config: self.config.clone(),
            behind_main: self.behind_main(main_commit, branch_commits),
            open_patch_count: self.open_patch_count(),
            last_activity_seq: self.last_activity_seq,
            created_at_seq: self.created_at_seq,
            updated_at_seq: self.updated_at_seq,
            detail: self.detail.clone(),
            system_prompt: self.system_prompt.clone(),
        }
    }
}

/// Pure durable view folding Bloomery's unified multi-agent lifecycle, roster buckets, and append-only transcripts.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AgentView {
    agents: BTreeMap<AgentId, AgentRecord>,
    by_session: BTreeMap<SessionId, (AgentId, u32)>,
    main_commit: Option<Ref<Commit>>,
    branch_commits: BTreeMap<Symbol, Ref<Commit>>,
    paused: BTreeSet<AgentId>,
    saved_states: BTreeMap<ActorPath, Vec<u8>>,
}

impl AgentView {
    /// Returns the next unused non-Main numeric agent identifier (`>= 1`).
    #[must_use]
    pub fn next_agent_id(&self) -> AgentId {
        self.agents.keys().copied().max().map_or(AgentId::new(1), |max_id| max_id.next().max(AgentId::new(1)))
    }

    /// Looks up an agent owning feature branch `branch` (matching canonical Merkle head ref).
    #[must_use]
    pub fn agent_by_branch(&self, branch: &HeadRef) -> Option<AgentId> {
        let target = branch.to_ref_name();
        self.agents
            .values()
            .find(|record| &record.branch == branch || record.branch.to_ref_name() == target)
            .map(|record| record.agent_id)
    }

    /// Whether `session` belongs to any durable tracked agent generation.
    #[must_use]
    pub fn has_session(&self, session: &SessionId) -> bool {
        self.by_session.contains_key(session)
    }

    /// Computes the roster snapshot with Sticky + LRU(`active_lru_cap`) buckets.
    #[must_use]
    pub fn roster(&self, active_lru_cap: u32, include_deleted: bool) -> AgentRosterSnapshot {
        let buckets = self.effective_buckets(active_lru_cap);
        let mut agents = Vec::new();
        for (id, record) in &self.agents {
            let bucket = buckets.get(id).copied().unwrap_or(record.roster_state);
            if bucket == AgentRosterState::Deleted && !include_deleted {
                continue;
            }
            agents.push(record.summary(bucket, self.main_commit, &self.branch_commits));
        }
        AgentRosterSnapshot { agents }
    }

    /// Returns full detail and the last `max_timeline` append-only timeline items for `agent_id` (`0` = all).
    #[must_use]
    pub fn detail(&self, agent_id: AgentId, max_timeline: u32) -> Option<AgentDetail> {
        let buckets = self.effective_buckets(DEFAULT_ACTIVE_LRU_CAP);
        let record = self.agents.get(&agent_id)?;
        let bucket = buckets.get(&agent_id).copied().unwrap_or(record.roster_state);
        let timeline = if max_timeline == 0 {
            record.timeline.clone()
        } else {
            let limit = usize::try_from(max_timeline).unwrap_or(usize::MAX);
            let start = record.timeline.len().saturating_sub(limit);
            record.timeline[start..].to_vec()
        };
        Some(AgentDetail {
            summary: record.summary(bucket, self.main_commit, &self.branch_commits),
            generations: record.generations.clone(),
            patches: record.patches.clone(),
            timeline,
        })
    }

    /// Looks up the owning agent summary for one session generation.
    #[must_use]
    pub fn summary_by_session(&self, session: &SessionId) -> Option<AgentSummary> {
        let (agent_id, _) = self.by_session.get(session)?;
        let record = self.agents.get(agent_id)?;
        let buckets = self.effective_buckets(DEFAULT_ACTIVE_LRU_CAP);
        let bucket = buckets.get(agent_id).copied().unwrap_or(record.roster_state);
        Some(record.summary(bucket, self.main_commit, &self.branch_commits))
    }

    /// Synchronously folds one journal `entry` into this view, returning `true` when state changed.
    /// Folds one journal entry using typed evolution-aware dispatch backed by `schemas`.
    pub fn fold_entry_with_schemas(
        &mut self,
        entry: &Entry,
        schemas: &BTreeMap<KindId, SchemaNodes>,
    ) -> DispatchOutcome<bool> {
        fold::fold_entry_with_schemas(self, entry, schemas)
    }

    /// Folds one current-layout journal entry directly without a schema cache.
    pub fn fold_entry(&mut self, entry: &Entry) -> bool {
        let empty = BTreeMap::new();
        self.fold_entry_with_schemas(entry, &empty).into_handled().unwrap_or(false)
    }

    fn effective_buckets(&self, active_lru_cap: u32) -> BTreeMap<AgentId, AgentRosterState> {
        let mut buckets = BTreeMap::new();
        let mut lru_candidates: Vec<(Seq, AgentId)> = Vec::new();
        for (id, record) in &self.agents {
            match record.roster_state {
                AgentRosterState::Deleted => {
                    buckets.insert(*id, AgentRosterState::Deleted);
                }
                AgentRosterState::Archived => {
                    buckets.insert(*id, AgentRosterState::Archived);
                }
                AgentRosterState::Recent => {
                    let bucket = if record.is_sticky() {
                        AgentRosterState::Active
                    } else {
                        AgentRosterState::Recent
                    };
                    buckets.insert(*id, bucket);
                }
                AgentRosterState::Active => {
                    if record.is_sticky() {
                        buckets.insert(*id, AgentRosterState::Active);
                    } else {
                        lru_candidates.push((record.last_activity_seq, *id));
                    }
                }
            }
        }
        lru_candidates.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| right.1.cmp(&left.1)));
        let cap = usize::try_from(active_lru_cap).unwrap_or(usize::MAX);
        for (index, (_, id)) in lru_candidates.into_iter().enumerate() {
            let bucket = if index < cap {
                AgentRosterState::Active
            } else {
                AgentRosterState::Recent
            };
            buckets.insert(id, bucket);
        }
        buckets
    }

    /// Computes the durable colony snapshot for [`AgentQuery::Colony`].
    #[must_use]
    pub fn colony_snapshot(&self) -> AgentColonySnapshot {
        let buckets = self.effective_buckets(u32::MAX);
        let agents = self
            .agents
            .values()
            .map(|record| {
                let effective = buckets.get(&record.agent_id).copied().unwrap_or(record.roster_state);
                let mut recent_steps: Vec<Str> = record
                    .timeline
                    .iter()
                    .rev()
                    .filter_map(|item| match item {
                        AgentTimelineItem::ToolStep { tool_name, is_error, .. } => Some(text!(
                            "{} {}",
                            if *is_error {
                                "Failed"
                            } else {
                                "Ran"
                            },
                            tool_name.as_str()
                        )),
                        _ => None,
                    })
                    .take(12)
                    .collect();
                recent_steps.reverse();
                AgentColonyEntry {
                    summary: record.summary(effective, self.main_commit, &self.branch_commits),
                    paused: self.paused.contains(&record.agent_id),
                    last_turn: record.last_turn.clone(),
                    last_prompt_seq: record.last_prompt_seq,
                    last_settle_seq: record.last_settle_seq,
                    archive_count: record.archive_count,
                    recent_steps,
                }
            })
            .collect();
        let paused = self.paused.iter().copied().collect();
        let saved_states = self
            .saved_states
            .iter()
            .map(|(actor, state_envelope)| AgentSavedState {
                actor: actor.clone(),
                state_envelope: state_envelope.clone(),
            })
            .collect();
        AgentColonySnapshot { agents, paused, saved_states }
    }
}

#[view(
    name = "bloomery.agents",
    doc = "Tracks Bloomery agents, Sticky+LRU roster buckets, linked patches, and append-only display transcripts.",
    query = AgentQuery,
    answer = AgentAnswer,
)]
impl AgentView {
    #[query]
    fn query(&self, query: &AgentQuery) -> Result<AgentAnswer> {
        match query {
            AgentQuery::Roster { active_lru_cap, include_deleted } => {
                Ok(AgentAnswer::Roster(self.roster(*active_lru_cap, *include_deleted)))
            }
            AgentQuery::ById { agent_id, max_timeline } => {
                Ok(AgentAnswer::Detail(self.detail(*agent_id, *max_timeline)))
            }
            AgentQuery::BySession(session) => Ok(AgentAnswer::Summary(self.summary_by_session(session))),
            AgentQuery::Colony => Ok(AgentAnswer::Colony(self.colony_snapshot())),
        }
    }

    #[on]
    fn handle_created(&mut self, ev: AgentCreated, entry: &Entry) -> Result<()> {
        let _ = fold::on_created(self, entry, ev);
        Ok(())
    }

    #[on]
    fn handle_renamed(&mut self, ev: AgentRenamed, entry: &Entry) -> Result<()> {
        let _ = fold::on_renamed(self, entry, ev);
        Ok(())
    }

    #[on]
    fn handle_rescoped(&mut self, ev: AgentRescoped, entry: &Entry) -> Result<()> {
        let _ = fold::on_rescoped(self, entry, ev);
        Ok(())
    }

    #[on]
    fn handle_pinned(&mut self, ev: AgentPinned, entry: &Entry) -> Result<()> {
        let _ = fold::on_pinned(self, entry, ev);
        Ok(())
    }

    #[on]
    fn handle_config_changed(&mut self, ev: AgentConfigChanged, entry: &Entry) -> Result<()> {
        let _ = fold::on_config_changed(self, entry, ev);
        Ok(())
    }

    #[on]
    fn handle_roster_changed(&mut self, ev: AgentRosterChanged, entry: &Entry) -> Result<()> {
        let _ = fold::on_roster_changed(self, entry, ev);
        Ok(())
    }

    #[on]
    fn handle_generation_opened(&mut self, ev: AgentGenerationOpened, entry: &Entry) -> Result<()> {
        let _ = fold::on_generation_opened(self, entry, ev);
        Ok(())
    }

    #[on]
    fn handle_agent_prompted(&mut self, ev: AgentPrompted, entry: &Entry) -> Result<()> {
        let _ = fold::on_agent_prompted(self, entry, ev);
        Ok(())
    }

    #[on]
    fn handle_patch_linked(&mut self, ev: AgentPatchLinked, entry: &Entry) -> Result<()> {
        let _ = fold::on_patch_linked(self, entry, ev);
        Ok(())
    }

    #[on]
    fn handle_patch_closed(&mut self, ev: AgentPatchClosed, entry: &Entry) -> Result<()> {
        let _ = fold::on_patch_closed(self, entry, ev);
        Ok(())
    }

    #[on]
    fn handle_user_prompted(&mut self, ev: UserPrompted, entry: &Entry) -> Result<()> {
        let _ = fold::on_user_prompted(self, entry, ev);
        Ok(())
    }

    #[on]
    fn handle_tool_settled(&mut self, ev: ToolCallSettled, entry: &Entry) -> Result<()> {
        let _ = fold::on_tool_settled(self, entry, ev);
        Ok(())
    }

    #[on]
    fn handle_turn_completed(&mut self, ev: TurnCompleted, entry: &Entry) -> Result<()> {
        let _ = fold::on_turn_completed(self, entry, ev);
        Ok(())
    }

    #[on]
    fn handle_compacted(&mut self, ev: SessionCompacted, entry: &Entry) -> Result<()> {
        let _ = fold::on_compacted(self, entry, ev);
        Ok(())
    }

    #[on]
    fn handle_cancelled(&mut self, ev: SessionCancelled, entry: &Entry) -> Result<()> {
        let _ = fold::on_cancelled(self, entry, ev);
        Ok(())
    }

    #[on]
    fn handle_faulted(&mut self, ev: SessionFaulted, entry: &Entry) -> Result<()> {
        let _ = fold::on_faulted(self, entry, ev);
        Ok(())
    }

    #[on]
    fn handle_head_moved(&mut self, ev: HeadMoved) -> Result<()> {
        let _ = fold::on_head_moved(self, ev);
        Ok(())
    }

    #[on]
    fn handle_pause_changed(&mut self, ev: AgentPauseChanged) -> Result<()> {
        let _ = fold::on_pause_changed(self, ev);
        Ok(())
    }

    #[on]
    fn handle_state_saved(&mut self, ev: AgentStateSaved) -> Result<()> {
        let _ = fold::on_state_saved(self, ev);
        Ok(())
    }
}
