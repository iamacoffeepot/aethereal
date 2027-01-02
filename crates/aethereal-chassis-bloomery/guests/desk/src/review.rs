//! Reactive `Watched<ReviewView>`, `Watched<AgentView>`, `Watched<BuildView>`, direct `ReviewQueue`
//! activity/actions, and direct `Acp as AcpProfiles` profile discovery for [`Desk`].

use crate::Desk;
use crate::desk_state::AgentConnectionNotice;
use crate::live::DeskWatch;
use aethereal_acp::{Acp, AcpProfiles, ListProfiles, ProfileList};
use aethereal_actor::{Answered, Beginning, Fault, Turn, path, path_as};
use aethereal_bloomery_reactor::{
    AwaitView, Reactors, View, ViewAvailable, ViewUpdated, ViewWatched, WatchState, WatchTicket, Watched,
};
use aethereal_bloomery_stage::{
    PreviewingPatch, ProjectRosterChanged, QueuedPatch, ReviewAction, ReviewActivitySnapshot, ReviewQueue,
    StageAgentPhase, StageAgentRole, StageAgentRoster, StageAgentRuntimeSettings, StageAgentScope, StageAgentSummary,
    StageThoughtLevel, SteeringCadence, SubscribeReviewActivity,
};
use aethereal_bloomery_views::{
    AgentAnswer, AgentPhase, AgentQuery, AgentRole, AgentRosterSnapshot, AgentRosterState, AgentScope, AgentSummary,
    AgentThoughtLevel, AgentView, BuildQuery, BuildView, ReviewAnswer, ReviewPatchSummary, ReviewQuery, ReviewSummary,
    ReviewView,
};
use aethereal_data::{Plain, Str, text};

/// Ask context for waiting until a genesis view deploys before retrying its `Watched<V>` binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.await_view")]
pub enum DeskAwaitView {
    /// Waiting for [`GenesisView`] (`bloomery.genesis`) to deploy.
    Genesis,
    /// Waiting for [`SessionView`] (`bloomery.session`) to deploy.
    Session,
    /// Waiting for [`GitView`] (`bloomery.git`) to deploy.
    Git,
    /// Waiting for [`ReviewView`] (`bloomery.review`) to deploy.
    Review,
    /// Waiting for [`AgentView`] (`bloomery.agent`) to deploy.
    Agents,
    /// Waiting for [`BuildView`] (`bloomery.build`) to deploy.
    Build,
}

/// Ask context for querying available ACP provider profiles directly from `Acp as AcpProfiles`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.acp_profiles")]
pub struct DeskAcpProfiles;

/// Ephemeral reactive review, agent roster, build activity, and ACP profile state owned by [`Desk`].
#[derive(Debug, Default)]
pub struct ReviewWorkbenchState {
    pub review_watch: Watched<ReviewView>,
    pub agent_watch: Watched<AgentView>,
    pub build_watch: Watched<BuildView>,
    pub activity: ReviewActivitySnapshot,
    pub activity_subscribed: bool,
    pub profiles_requested: bool,
    pub last_fault_seq: u64,
    pub patches: Vec<QueuedPatch>,
    pub agents: Vec<StageAgentSummary>,
    pub steering_cadence: SteeringCadence,
    pub project_roster: Vec<ProjectRosterChanged>,
    pub available_profiles: Vec<Str>,
    pub runtime_settings: StageAgentRuntimeSettings,
    pub active_build_count: usize,
}

impl Desk {
    /// Starts reactive `ReviewView`, `AgentView`, and `BuildView` watches, subscribes to live `ReviewQueue`
    /// activity, and queries `Acp as AcpProfiles` directly on live startup.
    pub fn connect_review_runtime(&mut self, turn: &mut Beginning<'_, Self>) -> Result<(), Fault> {
        let cap = self.drawer_cache.review.runtime_settings.active_lru_cap;
        let _ = self.drawer_cache.review.review_watch.watch(ReviewQuery::Summary, turn, DeskWatch::Review)?;
        let _ = self.drawer_cache.review.agent_watch.watch(
            AgentQuery::Roster { active_lru_cap: cap, include_deleted: false },
            turn,
            DeskWatch::Agents,
        )?;
        let _ =
            self.drawer_cache.review.build_watch.watch(BuildQuery::Overview { recent: 0 }, turn, DeskWatch::Build)?;
        turn.to(path::<ReviewQueue>(())).send(&SubscribeReviewActivity)?;
        self.drawer_cache.review.activity_subscribed = true;
        turn.to(path_as::<Acp, AcpProfiles>(())).ask(&ListProfiles, &DeskAcpProfiles)?;
        self.drawer_cache.review.profiles_requested = true;
        Ok(())
    }

    /// Ensures live `ReviewView`, `AgentView`, `BuildView`, `ReviewQueue`, and `AcpProfiles` bindings are active
    /// after hot-reload or when genesis views deploy after `Desk::begin`.
    pub fn ensure_review_subscriptions(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            return Ok(());
        }
        if !self.drawer_cache.review.activity_subscribed {
            turn.to(path::<ReviewQueue>(())).send(&SubscribeReviewActivity)?;
            self.drawer_cache.review.activity_subscribed = true;
        }
        if !self.drawer_cache.review.profiles_requested {
            turn.to(path_as::<Acp, AcpProfiles>(())).ask(&ListProfiles, &DeskAcpProfiles)?;
            self.drawer_cache.review.profiles_requested = true;
        }
        if matches!(self.drawer_cache.review.review_watch.state(), WatchState::Idle | WatchState::NotDeployed) {
            let _ = self.drawer_cache.review.review_watch.watch(ReviewQuery::Summary, turn, DeskWatch::Review)?;
        }
        if matches!(self.drawer_cache.review.agent_watch.state(), WatchState::Idle | WatchState::NotDeployed) {
            let cap = self.drawer_cache.review.runtime_settings.active_lru_cap;
            let _ = self.drawer_cache.review.agent_watch.watch(
                AgentQuery::Roster { active_lru_cap: cap, include_deleted: false },
                turn,
                DeskWatch::Agents,
            )?;
        }
        if matches!(self.drawer_cache.review.build_watch.state(), WatchState::Idle | WatchState::NotDeployed) {
            let _ = self.drawer_cache.review.build_watch.watch(
                BuildQuery::Overview { recent: 0 },
                turn,
                DeskWatch::Build,
            )?;
        }
        Ok(())
    }

    /// Re-binds `Watched<AgentView>` whenever `runtime_settings.active_lru_cap` changes.
    pub fn rewatch_agent_roster(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let cap = self.drawer_cache.review.runtime_settings.active_lru_cap;
        let _ = self.drawer_cache.review.agent_watch.watch(
            AgentQuery::Roster { active_lru_cap: cap, include_deleted: false },
            turn,
            DeskWatch::Agents,
        )?;
        Ok(())
    }

    /// Sends one [`ReviewAction`] directly to live [`ReviewQueue`], or applies it locally in sandbox mode.
    pub fn send_review_action(&mut self, action: &ReviewAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            self.apply_sandbox_review_action(action);
            return Ok(());
        }
        turn.to(path::<ReviewQueue>(())).send(action)?;
        Ok(())
    }

    /// Handles the initial `WatchView` answer for `Watched<ReviewView>`.
    pub fn on_review_view_watched(
        &mut self,
        ticket: WatchTicket,
        answered: Answered<ViewWatched>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.drawer_cache.review.review_watch.on_watched(ticket, answered, turn)? {
            if matches!(self.drawer_cache.review.review_watch.state(), WatchState::NotDeployed | WatchState::Faulted) {
                let _ =
                    turn.to(path::<Reactors>(())).ask(&AwaitView { view: ReviewView::NAME }, &DeskAwaitView::Review);
                return Ok(());
            }
            self.apply_review_watch(turn)?;
        }
        Ok(())
    }

    /// Handles the initial `WatchView` answer for `Watched<AgentView>`.
    pub fn on_agent_view_watched(
        &mut self,
        ticket: WatchTicket,
        answered: Answered<ViewWatched>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.drawer_cache.review.agent_watch.on_watched(ticket, answered, turn)? {
            if matches!(self.drawer_cache.review.agent_watch.state(), WatchState::NotDeployed | WatchState::Faulted) {
                let _ = turn.to(path::<Reactors>(())).ask(&AwaitView { view: AgentView::NAME }, &DeskAwaitView::Agents);
                return Ok(());
            }
            self.apply_agent_watch(turn)?;
        }
        Ok(())
    }

    /// Handles the initial `WatchView` answer for `Watched<BuildView>`.
    pub fn on_build_view_watched(
        &mut self,
        ticket: WatchTicket,
        answered: Answered<ViewWatched>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.drawer_cache.review.build_watch.on_watched(ticket, answered, turn)? {
            if matches!(self.drawer_cache.review.build_watch.state(), WatchState::NotDeployed | WatchState::Faulted) {
                let _ = turn.to(path::<Reactors>(())).ask(&AwaitView { view: BuildView::NAME }, &DeskAwaitView::Build);
                return Ok(());
            }
            self.apply_build_watch();
        }
        Ok(())
    }

    /// Re-watches a view once `Reactors` confirms it has deployed.
    pub fn on_view_available(
        &mut self,
        which: DeskAwaitView,
        answered: Answered<ViewAvailable>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if !matches!(answered, Answered::Yes(ViewAvailable::Ready)) {
            return Ok(());
        }
        match which {
            DeskAwaitView::Genesis => {
                self.rewatch_genesis_view(turn)?;
            }
            DeskAwaitView::Session => {
                self.rewatch_main_session_view(turn)?;
            }
            DeskAwaitView::Git => {
                self.ensure_git_subscriptions(turn)?;
            }
            DeskAwaitView::Review => {
                let _ = self.drawer_cache.review.review_watch.watch(ReviewQuery::Summary, turn, DeskWatch::Review)?;
            }
            DeskAwaitView::Agents => {
                self.rewatch_agent_roster(turn)?;
            }
            DeskAwaitView::Build => {
                let _ = self.drawer_cache.review.build_watch.watch(
                    BuildQuery::Overview { recent: 0 },
                    turn,
                    DeskWatch::Build,
                )?;
            }
        }
        Ok(())
    }

    /// Routes reactive `ViewUpdated` pushes to `ReviewView`, `AgentView`, and `BuildView`.
    pub fn on_review_views_updated(&mut self, updated: &ViewUpdated, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.drawer_cache.review.review_watch.on_updated(updated, turn) {
            self.apply_review_watch(turn)?;
        }
        if self.drawer_cache.review.agent_watch.on_updated(updated, turn) {
            self.apply_agent_watch(turn)?;
        }
        if self.drawer_cache.review.build_watch.on_updated(updated, turn) {
            self.apply_build_watch();
        }
        Ok(())
    }

    /// Applies ephemeral live preview and merge error status pushed directly from [`ReviewQueue`].
    pub fn on_review_activity(&mut self, snapshot: ReviewActivitySnapshot) {
        self.drawer_cache.review.activity = snapshot;
        let previewing_id = match self.drawer_cache.review.activity.previewing {
            PreviewingPatch::Active(id) => Some(id),
            PreviewingPatch::None => None,
        };
        let review = &mut self.drawer_cache.review;
        for patch in &mut review.patches {
            patch.previewing = previewing_id == Some(patch.id);
            patch.merge_error = review
                .activity
                .merge_errors
                .iter()
                .find(|entry| entry.patch_id == patch.id)
                .map_or_else(Str::empty, |entry| entry.reason.clone());
        }
    }

    /// Applies the direct [`ProfileList`] answer from `Acp as AcpProfiles`.
    pub fn on_acp_profiles(&mut self, answered: Answered<ProfileList>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Answered::Yes(list) = answered else {
            return Ok(());
        };
        self.drawer_cache.review.available_profiles =
            list.profiles.into_iter().map(|profile| Str::copy_str(profile.as_str())).collect();
        if !self.is_sandbox() && !self.drawer_cache.review.available_profiles.is_empty() {
            let active_profile = self.effective_profile_name();
            self.ensure_profile_models_queried(active_profile.as_str(), turn)?;
            let live_boot_sync = !self.drawer_cache.boot_stage_synced
                && self.active_agent.is_main()
                && self.thread.is_empty()
                && !self.state.waits();
            if live_boot_sync {
                let stage = self.active_stage_id();
                self.drawer_cache.boot_stage_synced = true;
                self.sync_active_agent_for_stage(stage, stage, turn)?;
            }
        }
        Ok(())
    }

    fn apply_review_watch(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(ReviewAnswer::Summary(summary)) = self.drawer_cache.review.review_watch.value().cloned() else {
            return Ok(());
        };
        self.apply_review_summary(&summary, turn)
    }

    fn apply_review_summary(&mut self, summary: &ReviewSummary, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let previewing_id = match self.drawer_cache.review.activity.previewing {
            PreviewingPatch::Active(id) => Some(id),
            PreviewingPatch::None => None,
        };
        let merge_errors = &self.drawer_cache.review.activity.merge_errors;
        self.drawer_cache.review.patches = summary
            .patches
            .iter()
            .map(|patch| {
                let merge_error = merge_errors
                    .iter()
                    .find(|entry| entry.patch_id == patch.id)
                    .map_or_else(Str::empty, |entry| entry.reason.clone());
                queued_patch_from_review_summary(patch, previewing_id == Some(patch.id), merge_error)
            })
            .collect();
        self.drawer_cache.review.steering_cadence = summary.steering_cadence;
        self.apply_project_roster(&summary.project_roster);
        self.drawer_cache.review.project_roster = summary.project_roster.clone();

        let mut new_faults = Vec::new();
        for fault in &summary.faults {
            if fault.seq > self.drawer_cache.review.last_fault_seq {
                new_faults.push(fault.clone());
            }
        }
        if let Some(last) = new_faults.last() {
            self.drawer_cache.review.last_fault_seq = last.seq;
            let now_seconds = turn.wall_time().secs();
            self.refresh_wall_clock(turn);
            let reason = text!("{}: {}", last.source, last.detail);
            self.agent_notice = AgentConnectionNotice::Detached { reason };
            self.thread.notice(text!("**Runtime fault (`{}`):** {}", last.source, last.detail), now_seconds);
            if self.is_waiting() {
                self.end_turn(Str::empty(), now_seconds);
            }
            self.sync_chat_clock_timer(turn)?;
        }

        Ok(())
    }

    fn apply_agent_watch(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(AgentAnswer::Roster(roster)) = self.drawer_cache.review.agent_watch.value().cloned() else {
            return Ok(());
        };
        self.apply_agent_roster(&roster, turn)
    }

    fn apply_agent_roster(&mut self, roster: &AgentRosterSnapshot, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let prev_active_phase = self.active_agent_summary().map(|agent| agent.phase);
        self.drawer_cache.review.agents = roster.agents.iter().map(stage_agent_from_view).collect();
        self.reconcile_pending_draft_bind(turn)?;
        self.reconcile_pending_created_agent(turn)?;
        self.sync_active_agent_running_state(prev_active_phase, turn)?;
        Ok(())
    }

    fn apply_build_watch(&mut self) {
        let count = self
            .drawer_cache
            .review
            .build_watch
            .value()
            .map_or(0, |snapshot| usize::from(snapshot.active.is_some()).saturating_add(snapshot.queued.len()));
        self.drawer_cache.review.active_build_count = count;
    }
}

fn queued_patch_from_review_summary(patch: &ReviewPatchSummary, previewing: bool, merge_error: Str) -> QueuedPatch {
    QueuedPatch {
        id: patch.id,
        stage: patch.stage,
        title: patch.title.clone(),
        summary: patch.summary.clone(),
        branch: patch.branch.clone(),
        files_touched: patch.files_touched.clone(),
        merge_status: patch.merge_status,
        merge_error,
        previewing,
        diff_stats: patch.diff_stats,
        diff_lines: Vec::new(),
        cost: patch.cost.clone(),
        attention: patch.attention.clone(),
        review_cards: patch.review_cards.clone(),
    }
}

fn stage_agent_from_view(summary: &AgentSummary) -> StageAgentSummary {
    StageAgentSummary {
        id: summary.agent_id,
        role: match summary.role {
            AgentRole::Main => StageAgentRole::Main,
            AgentRole::Agent => StageAgentRole::Agent,
        },
        scope: match summary.scope {
            AgentScope::General => StageAgentScope::General,
            AgentScope::Project(project) => StageAgentScope::Project(project),
        },
        title: summary.title.clone(),
        session: summary.agent_id.session(summary.generation),
        branch: summary.branch.clone(),
        phase: match summary.phase {
            AgentPhase::Idle => StageAgentPhase::Idle,
            AgentPhase::Running => StageAgentPhase::Running,
            AgentPhase::Stopped => StageAgentPhase::Stopped,
            AgentPhase::Faulted => StageAgentPhase::Faulted,
        },
        roster: match summary.effective_bucket {
            AgentRosterState::Active => StageAgentRoster::Active,
            AgentRosterState::Recent => StageAgentRoster::Recent,
            AgentRosterState::Archived => StageAgentRoster::Archived,
            AgentRosterState::Deleted => StageAgentRoster::Deleted,
        },
        pinned: summary.pinned,
        sticky: summary.sticky,
        behind_main: summary.behind_main,
        open_patch_count: summary.open_patch_count,
        profile: Str::copy_str(summary.config.profile.as_str()),
        model: summary.config.model.as_str().map_or_else(Str::empty, Str::copy_str),
        thought_level: match summary.config.thought_level {
            AgentThoughtLevel::ProviderDefault => StageThoughtLevel::ProviderDefault,
            AgentThoughtLevel::Low => StageThoughtLevel::Low,
            AgentThoughtLevel::Medium => StageThoughtLevel::Medium,
            AgentThoughtLevel::High => StageThoughtLevel::High,
        },
        detail: summary.detail.clone(),
        recent_steps: Vec::new(),
        stream_preview: Str::empty(),
        elapsed_seconds: 0,
    }
}
