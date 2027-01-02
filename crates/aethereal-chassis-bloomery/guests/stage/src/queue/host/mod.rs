//! Host runtime implementation of [`ReviewQueue`]: stateless command executor over `ReviewView`, `AgentView`,
//! `BuildView`, `Journal`, and `Tools` with zero `Journal::Listen` shadow scanning.

mod actions;
mod agents;
mod append;
mod diff;
mod merges;
mod review;

pub use actions::{ActionStep, ListingTools};
pub use merges::{CheckMergesDone, CheckingMerges};

use super::{PatchMergeError, PreviewingPatch, ReviewAction, ReviewActivitySnapshot, ReviewQueue, ReviewQueueConfig};
use crate::{
    AttachReviewCard, LoadPatchFileDiff, PatchFileDiffLoaded, PatchPinKind, PatchPinLayer, ProjectRosterChanged,
    ReviewCardAttached, StageAgentAction, StageAgentRuntimeSettings, VerifiedPatchPin, VerifiedPatchRegistration,
};
use actions::{ActionState, PreviewState};
use aethereal_actor::{Answered, Beginning, Ended, Ending, Fault, Held, Level, Reply, Speaks, Subscribers, Turn, path};
use aethereal_bloomery_build::{
    PatchCommitRef, PatchDeployLayer, PatchDeployPin, PatchDiffStats, SabiEvaluation, SabiEvaluator, SabiPatchInput,
    SteeringCadenceChanged,
};
use aethereal_bloomery_journal::{Appended, ArtifactRead, Batch, Blob, HeadRef, Lane, ProjectId, Ref};
use aethereal_bloomery_llm::SessionCancelled;
use aethereal_bloomery_program::unpack;
use aethereal_bloomery_reactor::{
    AwaitView, QueryView, Reactors, View, ViewAvailable, ViewQueried, ViewUpdated, ViewWatched, WatchState,
    WatchTicket, Watched, from_bare, to_bare,
};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{
    AgentConfigChanged, AgentCreated, AgentGenerationOpened, AgentPatchClosed, AgentPatchLinked, AgentPinned,
    AgentPrompted, AgentRenamed, AgentRescoped, AgentRosterChanged, PatchClosed, PatchMergeChecked, PatchQueued,
    ReviewAnswer, ReviewMainHead, ReviewQuery, ReviewStagePin, ReviewSummary, ReviewView, StagePinned,
};
use aethereal_data::{Bound, Digest, Ephemeral, Kind, KindId, KindName, Plain, Str, text};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_tools::{Call, Called, Offer, Offered, Sheets, Tooling, Tools, Withdraw, tools};
use aethereal_ui::PinLayer;
use diff::{FileDiffLoader, PendingDiffRequest};
use merges::MergeChecks;
use review::PendingReviewAttach;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Ask context for offering `attach_review_card` to `Tools` on startup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue.offering_tools")]
pub struct OfferingTools;

/// Ask context for `Watched<ReviewView>` subscriptions owned by [`ReviewQueue`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue.watch")]
pub enum ReviewQueueWatch {
    Review(WatchTicket),
}

/// Ask context for waiting until `ReviewView` is deployed in `Reactors`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue.awaiting_review_view")]
pub struct AwaitingReviewView;

/// Ask context for on-demand `Reactors::QueryView` calls made by [`ReviewQueue`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue.view_check")]
pub enum ViewCheck {
    /// Reading `ReviewView::Patch(patch_id)` to start a Review action (preview / discard / merge).
    ActionPatch(PendingReviewAction),
    /// Reading `ReviewView::Summary` to resolve `stage_pins` and `next_unused_project_id` during merge pinning.
    MergeStagePins,
    /// Reading `BuildView` deployment baseline before entering Live Preview.
    Baseline,
    /// Reading `ReviewView::Patch(patch_id)` to start an on-demand single-file diff load.
    FileDiffPatch { request_id: u64 },
    /// Reading `ReviewView::Patch(patch_id)` to resolve `branch`/`commit` for `attach_review_card`.
    AttachReviewCard { request_id: u64 },
    /// Reading `AgentView::Roster` to link a newly queued patch to its authoring agent.
    LinkAgentPatch { patch_id: u64, title: Str, branch: HeadRef },
    /// Reading `AgentView::Roster` to close a merged or discarded patch on its authoring agent.
    CloseAgentPatch { patch_id: u64, branch: HeadRef },
    /// Reading `AgentView` for a queued UI-initiated [`StageAgentAction`].
    AgentAction,
}

/// Queued serialized Review action waiting for `Lane` + `ActionState::Idle`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue.pending_review_action")]
pub enum PendingReviewAction {
    TogglePreview(u64),
    Discard(u64),
    Complete(u64),
}

impl PendingReviewAction {
    pub const fn patch_id(self) -> u64 {
        match self {
            Self::TogglePreview(id) | Self::Discard(id) | Self::Complete(id) => id,
        }
    }
}

/// Ask context for `Journal::ReadArtifact` calls made during on-demand single-file diffs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue.artifact_context")]
pub enum ArtifactContext {
    BaseCommit { request_id: u64, commit: Ref<Commit> },
    Tree { request_id: u64, is_target: bool, tree: Ref<Tree> },
    Blob { request_id: u64, is_target: bool, blob: Ref<Blob> },
}

/// Ask context for appending a queued journal batch to `Journal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue.journal_append")]
pub struct JournalAppend;

/// One append on its way into the journal: its kind and what to do once it lands.
#[derive(Bound)]
#[kind(name = "bloomery.queue.recording")]
pub struct Recording {
    pub kind: KindName,
    pub event: PendingJournalEvent,
}

/// One durable journal event queued on [`ReviewQueue`]'s [`Lane`].
#[derive(Bound)]
#[kind(name = "bloomery.queue.pending_journal_event")]
pub enum PendingJournalEvent {
    PatchQueued(Box<PatchQueued>),
    PatchClosed(PatchClosed),
    PatchMergeChecked(PatchMergeChecked),
    SteeringCadence(SteeringCadenceChanged),
    AttentionVerdict(aethereal_bloomery_build::AttentionVerdictRecorded),
    AgentCreated {
        event: Box<AgentCreated>,
    },
    AgentRenamed(AgentRenamed),
    AgentRescoped(AgentRescoped),
    AgentPinned(AgentPinned),
    AgentConfigChanged(Box<AgentConfigChanged>),
    AgentRosterChanged(AgentRosterChanged),
    AgentGenerationOpened(Box<AgentGenerationOpened>),
    AgentPrompted(Box<AgentPrompted>),
    AgentPatchLinked(AgentPatchLinked),
    AgentPatchClosed(AgentPatchClosed),
    SessionCancelled(SessionCancelled),
    StagePinned(StagePinned),
    ProjectRosterChanged(ProjectRosterChanged),
    DomainReviewAttached {
        attached: Box<aethereal_bloomery_build::DomainReviewAttached>,
        held: Option<Held<Called>>,
        output: Box<ReviewCardAttached>,
    },
}

/// Pending deferred patch-link or patch-close query waiting for `AgentView`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingAgentLinkOp {
    Link { patch_id: u64, title: Str, branch: HeadRef },
    Close { patch_id: u64, branch: HeadRef },
}

/// Host runtime state owned inside [`ReviewQueue`].
#[derive(Default)]
pub struct ReviewQueueHost {
    pub review_watch: Watched<ReviewView>,
    pub awaiting_review_view: bool,
    pub next_patch_id: u64,
    pub next_agent_id: u32,
    pub main_commit: ReviewMainHead,
    pub merge_checks: MergeChecks,
    pub preview_state: PreviewState,
    pub merge_errors: BTreeMap<u64, Str>,
    pub action_state: ActionState,
    pub pending_actions: VecDeque<PendingReviewAction>,
    pub pending_agent_actions: VecDeque<StageAgentAction>,
    pub active_agent_action: Option<StageAgentAction>,
    pub stopping_generations: BTreeSet<(aethereal_bloomery_journal::AgentId, u32)>,
    pub pending_agent_links: VecDeque<PendingAgentLinkOp>,
    pub pending_diff_requests: VecDeque<PendingDiffRequest>,
    pub pending_review_attaches: BTreeMap<u64, PendingReviewAttach>,
    pub next_review_attach_id: u64,
    pub sabi: SabiEvaluator,
    pub file_diffs: FileDiffLoader,
    pub lane: Lane<Recording>,
    pub runtime_settings: StageAgentRuntimeSettings,
    pub activity_subscribers: Subscribers<(ReviewActivitySnapshot,)>,
    pub roster_subscribers: Subscribers<(ProjectRosterChanged,)>,
    pub offered: Vec<Withdraw>,
}

impl ReviewQueueHost {
    pub fn activity_snapshot(&self) -> ReviewActivitySnapshot {
        let previewing = match &self.preview_state {
            PreviewState::Inactive => PreviewingPatch::None,
            PreviewState::Active { patch_id, .. } => PreviewingPatch::Active(*patch_id),
        };
        let merge_errors = self
            .merge_errors
            .iter()
            .map(|(&patch_id, reason)| PatchMergeError { patch_id, reason: reason.clone() })
            .collect();
        ReviewActivitySnapshot { previewing, merge_errors }
    }

    pub fn next_unused_project_id(stage_pins: &[ReviewStagePin], roster: &[ProjectRosterChanged]) -> ProjectId {
        let mut next = ProjectId::new(1);
        for pin in stage_pins {
            next = next.max(pin.stage.next());
        }
        for entry in roster {
            next = next.max(entry.project.next());
        }
        next
    }
}

#[tools(async)]
impl ReviewQueue {
    #[tool(spec, input_bytes = review::REVIEW_CARD_INPUT_BYTES)]
    fn attach_review_card(
        &mut self,
        request: AttachReviewCard,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        review::handle_attach_review_card(self, request, turn)
    }
}

impl<H: Host> Bootstrap<H> for ReviewQueue {
    const SECTION: &'static str = "review_queue";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), ReviewQueueConfig)?;
        Ok(())
    }
}

pub fn handle_begin(_: ReviewQueueConfig, turn: &mut Beginning<'_, ReviewQueue>) -> Result<ReviewQueue, Fault> {
    let worker = turn.me().protocol::<Tooling>();
    let tools = ReviewQueue::tool_sheets();
    let offered = tools.iter().map(|sheet| Withdraw { tool: sheet.name.clone(), worker }).collect();
    turn.to(path::<Tools>(())).ask(&Offer { tools, worker }, &OfferingTools)?;

    let mut host = ReviewQueueHost { next_patch_id: 1, next_agent_id: 1, offered, ..ReviewQueueHost::default() };
    let _ = host.review_watch.watch(ReviewQuery::Summary, turn, ReviewQueueWatch::Review)?;

    Ok(ReviewQueue { host: Ephemeral::new(host) })
}

pub fn handle_end(queue: ReviewQueue, turn: &mut Ending<'_, ReviewQueue>) -> Result<(), Fault> {
    for withdraw in &queue.host.offered {
        turn.to(path::<Tools>(())).send(withdraw)?;
    }
    Ok(())
}

pub fn handle_tools_offered(
    _queue: &mut ReviewQueue,
    (answered, OfferingTools): (Answered<Offered>, OfferingTools),
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    if answered != Answered::Yes(Offered::Yes) {
        turn.log(Level::Warn, format_args!("attach_review_card offer refused: {answered:?}"));
    }
    Ok(())
}

pub fn handle_tool_call(
    queue: &mut ReviewQueue,
    call: &Call,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<Reply<Called>, Fault> {
    queue.dispatch_tool_reply(call, turn)
}

pub fn handle_review_action(
    queue: &mut ReviewQueue,
    action: ReviewAction,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    match action {
        ReviewAction::SetSteeringCadence(cadence) => append::set_steering_cadence(queue, cadence, turn),
        ReviewAction::RecordAttentionVerdict { patch_id, frame_id, fingerprint, verdict } => {
            append::record_attention_verdict(queue, patch_id, &frame_id, &fingerprint, verdict, turn)
        }
        ReviewAction::SetProjectRoster(changed) => append::record_project_roster(queue, changed, turn),
        ReviewAction::RegisterVerifiedPatch(registration) => handle_register_verified_patch(queue, *registration, turn),
        ReviewAction::Agent(agent_action) => agents::handle_stage_agent_action(queue, agent_action, turn),
        ReviewAction::TogglePreviewPatch(id) => {
            queue.host.pending_actions.push_back(PendingReviewAction::TogglePreview(id));
            pump_work(queue, turn)
        }
        ReviewAction::DiscardPatch(id) => {
            queue.host.pending_actions.push_back(PendingReviewAction::Discard(id));
            pump_work(queue, turn)
        }
        ReviewAction::CompletePatch(id) => {
            queue.host.pending_actions.push_back(PendingReviewAction::Complete(id));
            pump_work(queue, turn)
        }
    }
}

pub fn handle_load_patch_file_diff(
    queue: &mut ReviewQueue,
    request: LoadPatchFileDiff,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<Reply<PatchFileDiffLoaded>, Fault> {
    diff::handle_request(queue, request, turn)
}

pub fn handle_subscribe_activity(
    queue: &mut ReviewQueue,
    turn: &mut Turn<'_, ReviewQueue, Speaks<(ReviewActivitySnapshot,)>>,
) -> Result<(), Fault> {
    let who = *turn.from();
    queue.host.activity_subscribers.subscribe(turn, who);
    let snapshot = queue.host.activity_snapshot();
    turn.to(who).send(&snapshot)?;
    Ok(())
}

pub fn handle_unsubscribe_activity(queue: &mut ReviewQueue, turn: &mut Turn<'_, ReviewQueue>) {
    queue.host.activity_subscribers.unsubscribe(turn.sender());
}

pub fn handle_subscribe_project_roster(
    queue: &mut ReviewQueue,
    turn: &mut Turn<'_, ReviewQueue, Speaks<(ProjectRosterChanged,)>>,
) -> Result<(), Fault> {
    let who = *turn.from();
    queue.host.roster_subscribers.subscribe(turn, who);
    Ok(())
}

pub fn handle_subscriber_ended(queue: &mut ReviewQueue, ended: &Ended) {
    let _ = queue.host.activity_subscribers.ended(ended);
    let _ = queue.host.roster_subscribers.ended(ended);
}

pub fn broadcast_activity(queue: &ReviewQueue, turn: &mut Turn<'_, ReviewQueue>) -> Result<(), Fault> {
    if queue.host.activity_subscribers.references().is_empty() {
        return Ok(());
    }
    let snapshot = queue.host.activity_snapshot();
    turn.to(&queue.host.activity_subscribers).send(&snapshot)?;
    Ok(())
}

pub fn handle_view_available(
    queue: &mut ReviewQueue,
    (answered, AwaitingReviewView): (Answered<ViewAvailable>, AwaitingReviewView),
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    queue.host.awaiting_review_view = false;
    if matches!(answered, Answered::Yes(ViewAvailable::Ready)) {
        let _ = queue.host.review_watch.watch(ReviewQuery::Summary, turn, ReviewQueueWatch::Review)?;
    }
    Ok(())
}

pub fn handle_view_watched(
    queue: &mut ReviewQueue,
    (answered, ReviewQueueWatch::Review(ticket)): (Answered<ViewWatched>, ReviewQueueWatch),
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    if queue.host.review_watch.on_watched(ticket, answered, turn)? {
        on_review_watch_changed(queue, turn)?;
    }
    if matches!(queue.host.review_watch.state(), WatchState::NotDeployed | WatchState::Faulted)
        && !queue.host.awaiting_review_view
    {
        queue.host.awaiting_review_view = true;
        turn.to(path::<Reactors>(())).ask(&AwaitView { view: ReviewView::NAME }, &AwaitingReviewView)?;
    }
    Ok(())
}

pub fn handle_view_updated(
    queue: &mut ReviewQueue,
    updated: ViewUpdated,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    if queue.host.review_watch.on_updated(&updated, turn) {
        on_review_watch_changed(queue, turn)?;
    }
    Ok(())
}

fn on_review_watch_changed(queue: &mut ReviewQueue, turn: &mut Turn<'_, ReviewQueue>) -> Result<(), Fault> {
    let WatchState::Ready { value: ReviewAnswer::Summary(summary), .. } = queue.host.review_watch.state() else {
        return Ok(());
    };
    let summary = (**summary).clone();
    apply_watched_review_summary(queue, &summary, turn)
}

fn apply_watched_review_summary(
    queue: &mut ReviewQueue,
    summary: &ReviewSummary,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    queue.host.next_patch_id = queue.host.next_patch_id.max(summary.counts.next_patch_id);
    queue.host.main_commit = summary.main_commit;

    let open_ids: Vec<u64> = summary.patches.iter().map(|patch| patch.id).collect();
    let errors_before = queue.host.merge_errors.len();
    queue.host.merge_errors.retain(|id, _| open_ids.contains(id));
    let mut activity_dirty = queue.host.merge_errors.len() != errors_before;

    if let PreviewState::Active { patch_id, .. } = queue.host.preview_state {
        if !open_ids.contains(&patch_id) && matches!(queue.host.action_state, ActionState::Idle) {
            queue.host.preview_state = PreviewState::Inactive;
            activity_dirty = true;
        }
    }
    if activity_dirty {
        broadcast_activity(queue, turn)?;
    }

    merges::check_merges_from_summary(queue, summary, turn)
}

pub fn handle_view_queried(
    queue: &mut ReviewQueue,
    (answered, context): (Answered<ViewQueried>, ViewCheck),
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    match context {
        ViewCheck::ActionPatch(action) => actions::on_action_patch_read(queue, action, answered, turn),
        ViewCheck::MergeStagePins => actions::on_merge_stage_pins_read(queue, answered, turn),
        ViewCheck::Baseline => actions::on_baseline_read(queue, answered, turn),
        ViewCheck::FileDiffPatch { request_id } => diff::on_patch_read(queue, request_id, answered, turn),
        ViewCheck::AttachReviewCard { request_id } => review::on_patch_read(queue, request_id, answered, turn),
        ViewCheck::LinkAgentPatch { patch_id, title, branch } => {
            agents::on_link_agent_patch_read(queue, patch_id, title, branch, answered, turn)
        }
        ViewCheck::CloseAgentPatch { patch_id, branch } => {
            agents::on_close_agent_patch_read(queue, patch_id, branch, answered, turn)
        }
        ViewCheck::AgentAction => agents::on_agent_action_view_read(queue, answered, turn),
    }
}

pub fn handle_tools_listed(
    queue: &mut ReviewQueue,
    answered: &Answered<Sheets>,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    actions::on_tools_listed(queue, answered, turn)
}

pub fn handle_action_tool_answered(
    queue: &mut ReviewQueue,
    answered: Answered<Called>,
    step: ActionStep,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    actions::on_action_tool_answered(queue, answered, step, turn)
}

pub fn handle_merges_checked(
    queue: &mut ReviewQueue,
    answered: (Answered<CheckMergesDone>, CheckingMerges),
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    merges::handle_merges_checked(queue, answered, turn)
}

pub fn handle_artifact_read(
    queue: &mut ReviewQueue,
    (answered, context): (Answered<ArtifactRead>, ArtifactContext),
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    match context {
        ArtifactContext::BaseCommit { request_id, commit } => {
            diff::on_base_commit_read(queue, decode_artifact(turn, commit.digest(), answered), request_id, turn)
        }
        ArtifactContext::Tree { request_id, is_target, tree } => {
            diff::on_tree_read(queue, decode_artifact(turn, tree.digest(), answered), request_id, is_target, turn)
        }
        ArtifactContext::Blob { request_id, is_target, blob } => {
            diff::on_blob_read(queue, decode_artifact(turn, blob.digest(), answered), request_id, is_target, turn)
        }
    }
}

pub fn handle_journal_appended(
    queue: &mut ReviewQueue,
    answered: Answered<Appended>,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    append::handle_journal_appended(queue, answered, turn)?;
    pump_work(queue, turn)
}

/// Pumps any view-reading queues (Review actions, UI agent actions, pending diff loads, agent patch links) once
/// `Lane` has drained so `Reactors::QueryView` observes every preceding append linearly.
pub fn pump_work(queue: &mut ReviewQueue, turn: &mut Turn<'_, ReviewQueue>) -> Result<(), Fault> {
    if !queue.host.lane.is_idle() {
        return Ok(());
    }
    actions::pump_next_action(queue, turn)?;
    agents::pump_next_agent_action(queue, turn)?;
    agents::pump_next_agent_link(queue, turn)?;
    diff::pump_pending_diffs(queue, turn)?;
    Ok(())
}

/// Journals one receiver-verified [`PatchQueued`] event from `ColonyRuntime` (or tests) and links the authoring agent.
pub fn handle_register_verified_patch(
    queue: &mut ReviewQueue,
    registration: VerifiedPatchRegistration,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    let patch_id = if registration.patch_id > 0 {
        queue.host.next_patch_id = queue.host.next_patch_id.max(registration.patch_id.saturating_add(1));
        registration.patch_id
    } else {
        let id = queue.host.next_patch_id.max(1);
        queue.host.next_patch_id = id.saturating_add(1);
        id
    };

    queue.host.sabi.forget_patch(patch_id);
    queue.host.merge_errors.remove(&patch_id);

    let attention_report_json_opt = if registration.attention_report_json.is_empty() {
        None
    } else {
        Some(registration.attention_report_json.clone())
    };
    if let Some(report_json) = attention_report_json_opt.as_ref() {
        let input = SabiPatchInput { attention_report_json: Some(report_json), ..SabiPatchInput::default() };
        if let SabiEvaluation::Ready { tracked_frames, .. } =
            queue.host.sabi.evaluate_patch(&input, registration.stage, "")
        {
            queue.host.sabi.register_patch_frames(patch_id, tracked_frames);
        }
    }
    queue.host.sabi.register_patch_attention_report(patch_id, registration.stage, attention_report_json_opt);

    let mut batch = Batch::new();
    let commit = match registration.commit.commit() {
        Some(commit) => commit,
        None => {
            let commit_val = Commit {
                tree: registration.tree,
                parents: Vec::new(),
                message: registration.title.clone(),
                author: None,
            };
            match batch.stage(&commit_val) {
                Ok(staged) => staged,
                Err(_) => return Ok(()),
            }
        }
    };
    let base_commit = match registration.base_commit.commit().or_else(|| queue.host.main_commit.commit()) {
        Some(base) => PatchCommitRef::At(base),
        None => PatchCommitRef::Absent,
    };
    let branch = registration.branch;
    let title = registration.title;
    let queued = PatchQueued {
        patch_id,
        stage: registration.stage,
        title: title.clone(),
        summary: registration.summary,
        branch: branch.clone(),
        crate_dir: registration.crate_dir,
        commit,
        base_commit,
        base_tree: registration.base_tree,
        tree: registration.tree,
        build: registration.build,
        pin: verified_pin_to_deploy_pin(registration.pin),
        files_touched: registration.files_touched,
        diff_stats: PatchDiffStats {
            files: registration.files_changed,
            added: registration.added_lines,
            removed: registration.removed_lines,
        },
        diff_lines: registration.diff_lines,
        merge_status: registration.merge_status,
        cost: registration.cost,
        attention: registration.attention,
        attention_report_json: registration.attention_report_json,
    };

    append::record_with(queue, batch, PendingJournalEvent::PatchQueued(Box::new(queued)), turn)?;
    queue.host.pending_agent_links.push_back(PendingAgentLinkOp::Link { patch_id, title, branch });
    Ok(())
}

pub fn verified_pin_to_deploy_pin(pin: VerifiedPatchPin) -> PatchDeployPin {
    match pin {
        VerifiedPatchPin::Absent => PatchDeployPin::Absent,
        VerifiedPatchPin::Pin { name, kind, layer } => PatchDeployPin::Pin {
            name: name.key().clone(),
            kind,
            layer: match layer {
                PatchPinLayer::Auto => PatchDeployLayer::Auto,
                PatchPinLayer::Layer(PinLayer::Back) => PatchDeployLayer::Back,
                PatchPinLayer::Layer(PinLayer::Board) => PatchDeployLayer::Board,
                PatchPinLayer::Layer(PinLayer::Top) => PatchDeployLayer::Top,
            },
        },
    }
}

pub fn deploy_pin_to_programs_pin(pin: &PatchDeployPin) -> Option<aethereal_bloomery_programs::DeployPin> {
    match pin {
        PatchDeployPin::Absent => None,
        PatchDeployPin::Pin { name, kind, layer } => Some(aethereal_bloomery_programs::DeployPin {
            name: aethereal_ui::PinName::of(name.clone()),
            kind: match kind {
                PatchPinKind::Auto => None,
                PatchPinKind::Kind(k) => Some(k.clone()),
            },
            layer: match layer {
                PatchDeployLayer::Auto => None,
                PatchDeployLayer::Back => Some(PinLayer::Back),
                PatchDeployLayer::Board => Some(PinLayer::Board),
                PatchDeployLayer::Top => Some(PinLayer::Top),
            },
            at: None,
        }),
    }
}

/// Decodes a `Reactors::QueryView` answer for view `V`.
pub fn decode_view_answer<V: View>(
    turn: &Turn<'_, ReviewQueue>,
    answered: Answered<ViewQueried>,
) -> Result<V::Answer, Str> {
    let view = V::NAME;
    match answered {
        Answered::Yes(ViewQueried::Answer { kind_id, payload, .. }) if kind_id == KindId::of::<V::Answer>() => {
            from_bare::<V::Answer>(turn.read(&payload)).map_err(|error| text!("{view}'s answer: {error}"))
        }
        Answered::Yes(ViewQueried::Answer { .. }) => Err(text!("{view} answered in another layout")),
        Answered::Yes(ViewQueried::Fault { detail }) => Err(text!("{view} refused: {}", turn.read_utf8(&detail))),
        Answered::Yes(ViewQueried::NotDeployed) => Err(text!("{view} is not deployed in the active reactor set")),
        Answered::Yes(ViewQueried::Faulted) => Err(text!("{view} faulted")),
        Answered::No(why) => Err(text!("{view} did not answer: {why:?}")),
    }
}

/// Decodes a `Journal::ReadArtifact` answer for kind `K`.
pub fn decode_artifact<K: Kind + Plain>(
    turn: &Turn<'_, ReviewQueue>,
    digest: Digest,
    answered: Answered<ArtifactRead>,
) -> Result<K, Str> {
    let (kind_key, kind_id, payload) = match answered {
        Answered::Yes(ArtifactRead::Found { kind_key, kind_id, payload }) => (kind_key, kind_id, payload),
        Answered::Yes(ArtifactRead::Missing) => return Err(text!("the journal keeps no artifact {digest}")),
        Answered::Yes(ArtifactRead::Corrupt) => return Err(text!("the journal's artifact {digest} is corrupt")),
        Answered::Yes(ArtifactRead::Failed) => {
            return Err(text!("the journal could not read the artifact {digest}"));
        }
        Answered::No(why) => return Err(text!("the journal did not answer a read of {digest}: {why:?}")),
    };
    if kind_key != K::KEY || kind_id != KindId::of::<K>() {
        return Err(text!("the journal's artifact {digest} is no {}", K::NAME));
    }
    unpack::<K>(turn.read(&payload)).map_err(|error| text!("the journal's artifact {digest} does not read: {error}"))
}

/// Sends one `Reactors::QueryView` ask for view `V`.
pub fn ask_view<V: View>(
    query: &V::Query,
    context: &ViewCheck,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<bool, Fault> {
    let Ok(bytes) = turn.put(to_bare(query)?) else {
        return Ok(false);
    };
    turn.to(path::<Reactors>(())).ask(&QueryView { view: V::NAME, query: bytes }, context)?;
    Ok(true)
}
