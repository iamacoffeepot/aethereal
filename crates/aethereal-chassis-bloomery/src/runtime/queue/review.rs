//! Domain Review Card storage, `attach_review_card` tool handling, Swarm critique auto-attachment, and audio A/B
//! preview loading for [`QueueBridge`].

use super::{ArtifactContext, PendingJournalEvent, QueueBridge};
use aethereal_actor::{Answered, Fault, Reply, Turn, path};
use aethereal_bloomery_journal::{
    ArtifactRead, Batch, Blob, Cause, HeadRef, Journal, ReadArtifact, Ref, SwarmRunId, Symbol,
};
use aethereal_bloomery_stage::{
    AttachReviewCard, AudioComparison, AudioComparisonInput, DomainReviewAttached, DomainReviewCard,
    ReviewAudioCommand, ReviewCardAttached, ReviewCritique, ReviewDomain, VisualComparison, VisualComparisonInput,
    build_swarm_visual_review_card,
};
use aethereal_bloomery_swarm::{
    CritiqueCard, NodeId, NodeKind, StageId as SwarmStageId, SwarmEvent, SwarmGraph, SwarmGraphMutated, SwarmGraphOp,
    SwarmNodeTransitioned, SwarmRunStarted, SwarmState, SwarmTasteForkAnswered, SwarmTasteForkRaised,
    SwarmVerdictRecorded, advance,
};
use aethereal_data::{Budget, Str, from_bytes, text};
use aethereal_tools::{Call, Called};
use std::collections::BTreeMap;

/// Maximum input payload bytes accepted for `attach_review_card` (allows multi-view PNG sheets and audio clips).
const REVIEW_CARD_INPUT_BYTES: usize = 16 << 20;

/// Maximum single image or audio blob size accepted for staging into `Journal` (8 MiB).
const MAX_MEDIA_BLOB_BYTES: usize = 8 << 20;

const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";
const JPEG_MAGIC: &[u8] = &[0xff, 0xd8, 0xff];

/// Ephemeral in-memory index of attached [`DomainReviewCard`]s and Swarm gate metadata rebuilt from `Journal`.
#[derive(Debug, Default)]
pub struct ReviewCardStore {
    branch_cards: BTreeMap<Symbol, Vec<DomainReviewCard>>,
    patch_cards: BTreeMap<u64, Vec<DomainReviewCard>>,
    swarm_states: BTreeMap<SwarmRunId, SwarmState>,
    swarm_gates: BTreeMap<(SwarmRunId, NodeId), (SwarmStageId, CritiqueCard)>,
    swarm_stage_branches: BTreeMap<(SwarmRunId, SwarmStageId), HeadRef>,
    swarm_run_branches: BTreeMap<SwarmRunId, HeadRef>,
    active_audio_preview: Option<(u64, Ref<Blob>)>,
    loaded_audio_preview: Option<(Ref<Blob>, usize)>,
}

impl ReviewCardStore {
    /// Records one durable [`DomainReviewAttached`] event in the store.
    pub fn record_attached(&mut self, attached: &DomainReviewAttached) {
        if let Ok(symbol) = Symbol::parse(attached.branch.as_str().trim()) {
            let list = self.branch_cards.entry(symbol).or_default();
            upsert_domain_card(list, attached.card.clone());
        }
        if let Some(patch_id) = attached.patch_id {
            let list = self.patch_cards.entry(patch_id).or_default();
            upsert_domain_card(list, attached.card.clone());
        }
    }

    /// Returns all known [`DomainReviewCard`]s matching `branch` (and optional `patch_id`).
    #[must_use]
    pub fn cards_for(&self, branch: &HeadRef, patch_id: Option<u64>) -> Vec<DomainReviewCard> {
        let mut combined =
            branch.to_symbol().ok().and_then(|symbol| self.branch_cards.get(&symbol).cloned()).unwrap_or_default();
        if let Some(id) = patch_id {
            if let Some(by_patch) = self.patch_cards.get(&id) {
                for card in by_patch {
                    upsert_domain_card(&mut combined, card.clone());
                }
            }
        }
        combined
    }

    /// Indexes every `ExpertGate` [`CritiqueCard`] and initializes folded [`SwarmState`] for visual review assembly.
    pub fn record_swarm_run(&mut self, started: &SwarmRunStarted) {
        self.index_graph_gates(started.run_id, &started.graph);
        let mut state = SwarmState::new(started.graph.clone());
        let _ = advance(&mut state, &SwarmEvent::RunStarted(started.clone()));
        self.swarm_states.insert(started.run_id, state);
    }

    /// Applies live graph mutations so newly added or updated `ExpertGate` critique cards stay indexed.
    pub fn record_swarm_mutation(&mut self, mutated: &SwarmGraphMutated) {
        if let Some(state) = self.swarm_states.get_mut(&mutated.run_id) {
            let _ = advance(state, &SwarmEvent::GraphMutated(mutated.clone()));
        }
        for op in &mutated.ops {
            match op {
                SwarmGraphOp::AddNode(node) | SwarmGraphOp::InsertGateOnEdge { gate: node, .. } => {
                    if let NodeKind::ExpertGate { card, .. } = &node.kind {
                        self.swarm_gates
                            .insert((mutated.run_id, node.id.clone()), (node.stage_id.clone(), card.clone()));
                    }
                }
                SwarmGraphOp::RemoveNode(node_id) => {
                    self.swarm_gates.remove(&(mutated.run_id, node_id.clone()));
                }
                SwarmGraphOp::AddStage(_)
                | SwarmGraphOp::ConnectEdge(_)
                | SwarmGraphOp::DisconnectEdge(_)
                | SwarmGraphOp::AttachOracle { .. }
                | SwarmGraphOp::UpdateNodeConfig { .. } => {}
            }
        }
    }

    /// Records the latest worker branch, visual artifacts, and metrics emitted by a swarm node transition.
    pub fn record_swarm_transition(&mut self, transitioned: &SwarmNodeTransitioned) {
        if let Some(state) = self.swarm_states.get_mut(&transitioned.run_id) {
            let _ = advance(state, &SwarmEvent::NodeTransitioned(transitioned.clone()));
        }
        let Some(branch) = &transitioned.branch else {
            return;
        };
        self.swarm_run_branches.insert(transitioned.run_id, branch.clone());
        let node_key = (transitioned.run_id, transitioned.node_id.clone());
        if let Some((stage_id, _)) = self.swarm_gates.get(&node_key).cloned() {
            self.swarm_stage_branches.insert((transitioned.run_id, stage_id), branch.clone());
        }
        if let Some(state) = self.swarm_states.get(&transitioned.run_id) {
            if !state.visual_rounds.is_empty() {
                let title = Str::from_static("Swarm Critique");
                if let Some(assembled) = build_swarm_visual_review_card(state, Some(&title), None, None) {
                    if let Ok(symbol) = branch.to_symbol() {
                        let list = self.branch_cards.entry(symbol).or_default();
                        upsert_swarm_review_card(list, assembled);
                    }
                }
            }
        }
    }

    /// Folds a `SwarmTasteForkRaised` event and updates the branch's visual [`DomainReviewCard`].
    pub fn record_swarm_taste_fork_raised(
        &mut self,
        raised: &SwarmTasteForkRaised,
    ) -> Option<(HeadRef, DomainReviewCard)> {
        let state = self.swarm_states.get_mut(&raised.run_id)?;
        let _ = advance(state, &SwarmEvent::TasteForkRaised(raised.clone()));
        let branch = self.swarm_run_branches.get(&raised.run_id)?.clone();
        let title = Str::from_static("Swarm Critique");
        let assembled = build_swarm_visual_review_card(state, Some(&title), None, Some(raised))?;
        if let Ok(symbol) = branch.to_symbol() {
            let list = self.branch_cards.entry(symbol).or_default();
            upsert_swarm_review_card(list, assembled.clone());
        }
        Some((branch, assembled))
    }

    /// Folds a `SwarmTasteForkAnswered` event into the run's tracked [`SwarmState`].
    pub fn record_swarm_taste_fork_answered(&mut self, answered: &SwarmTasteForkAnswered) {
        if let Some(state) = self.swarm_states.get_mut(&answered.run_id) {
            let _ = advance(state, &SwarmEvent::TasteForkAnswered(answered.clone()));
        }
    }

    /// Converts a `SwarmVerdictRecorded` into a [`DomainReviewCard`] on the branch carrying visual comparisons,
    /// Oracle metric deltas, and blind panel [`ReviewCritique`] verdicts.
    ///
    /// Returns `(branch, card)` when a branch was resolved for this swarm run.
    pub fn record_swarm_verdict(&mut self, recorded: &SwarmVerdictRecorded) -> Option<(HeadRef, DomainReviewCard)> {
        if let Some(state) = self.swarm_states.get_mut(&recorded.run_id) {
            let _ = advance(state, &SwarmEvent::VerdictRecorded(recorded.clone()));
        }
        let gate_key = (recorded.run_id, recorded.gate_id.clone());
        let (stage_id, card) = self.swarm_gates.get(&gate_key).cloned()?;
        let branch = self
            .swarm_stage_branches
            .get(&(recorded.run_id, stage_id))
            .or_else(|| self.swarm_run_branches.get(&recorded.run_id))
            .cloned()?;
        let symbol = branch.to_symbol().ok()?;
        if let Some(state) = self.swarm_states.get(&recorded.run_id) {
            let title = Str::from_static("Swarm Critique");
            if let Some(assembled) = build_swarm_visual_review_card(state, Some(&title), None, None) {
                let list = self.branch_cards.entry(symbol).or_default();
                upsert_swarm_review_card(list, assembled.clone());
                return Some((branch, assembled));
            }
        }
        let domain = ReviewDomain::infer_from_critique_card(&card);
        let critique = ReviewCritique::from_panel_verdict(&card, &recorded.verdict);
        let list = self.branch_cards.entry(symbol).or_default();
        let updated = upsert_swarm_critique(list, domain, critique);
        Some((branch, updated))
    }

    /// Currently active audio preview request, if any.
    #[must_use]
    pub const fn active_audio_preview(&self) -> Option<(u64, Ref<Blob>)> {
        self.active_audio_preview
    }

    /// Last loaded audio preview blob and decoded payload byte length, if any.
    #[must_use]
    pub const fn loaded_audio_preview(&self) -> Option<(Ref<Blob>, usize)> {
        self.loaded_audio_preview
    }

    fn index_graph_gates(&mut self, run_id: SwarmRunId, graph: &SwarmGraph) {
        for node in &graph.nodes {
            if let NodeKind::ExpertGate { card, .. } = &node.kind {
                self.swarm_gates.insert((run_id, node.id.clone()), (node.stage_id.clone(), card.clone()));
            }
        }
    }
}

/// Handles `attach_review_card`: validates input, stages PNG/audio payloads as content-addressed `Journal` blobs,
/// and appends a durable [`DomainReviewAttached`] journal event.
pub fn handle_attach_review_card(
    bridge: &mut QueueBridge,
    call: &Call,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<Reply<Called>, Fault> {
    let input = turn.read(&call.input);
    let request = match from_bytes::<AttachReviewCard>(input, &mut Budget::new(REVIEW_CARD_INPUT_BYTES)) {
        Ok(request) => request,
        Err(fault) => {
            return Ok(Reply::Now(Called::Refused(text!("the input of `attach_review_card`: {fault}"))));
        }
    };

    if request.title.as_str().trim().is_empty() {
        return Ok(Reply::Now(Called::Refused(Str::from_static("attach_review_card requires a non-empty title"))));
    }

    let mut branch = Str::copy_str(request.branch.as_str().trim());
    let mut commit = request.commit;
    if let Some(patch_id) = request.patch_id {
        if let Some(record) = bridge.patches.iter().find(|record| record.patch.id == patch_id) {
            if branch.is_empty() {
                branch = record.patch.branch.to_ref_name();
            }
            if commit.is_none() {
                commit = Some(record.commit.digest());
            }
        }
    }

    if request.patch_id.is_none() && branch.is_empty() {
        return Ok(Reply::Now(Called::Refused(Str::from_static(
            "attach_review_card requires either patch_id or a non-empty branch",
        ))));
    }

    let mut batch = Batch::new();
    let mut staged_blobs: u32 = 0;

    let mut comparisons = Vec::with_capacity(request.comparisons.len());
    for comparison in request.comparisons {
        match stage_visual_comparison(&mut batch, comparison, &mut staged_blobs) {
            Ok(resolved) => comparisons.push(resolved),
            Err(reason) => return Ok(Reply::Now(Called::Refused(reason))),
        }
    }

    let audio_ab = match request.audio_ab {
        Some(audio) => match stage_audio_comparison(&mut batch, audio, &mut staged_blobs) {
            Ok(resolved) => Some(resolved),
            Err(reason) => return Ok(Reply::Now(Called::Refused(reason))),
        },
        None => None,
    };

    let card = DomainReviewCard {
        title: request.title,
        domain: request.domain,
        summary: request.summary,
        comparisons,
        metrics: request.metrics,
        critiques: request.critiques,
        audio_ab,
    };

    let attached =
        DomainReviewAttached { patch_id: request.patch_id, branch: branch.clone(), commit, card: card.clone() };

    if let Err(why) = batch.event(&attached, Cause::Seed) {
        return Ok(Reply::Now(Called::Refused(text!("failed to stage DomainReviewAttached event: {why}"))));
    }

    let output = ReviewCardAttached {
        patch_id: request.patch_id,
        branch,
        card_title: card.title.clone(),
        staged_blobs,
        applied_to_queued_patch: false,
        card,
    };

    let (held, later) = turn.hold();
    bridge.pending_events.push_back(PendingJournalEvent::DomainReviewAttached {
        batch: Box::new(batch),
        attached: Box::new(attached),
        held: Some(held),
        output: Box::new(output),
    });
    bridge.pump_journal_append(turn)?;
    Ok(Reply::Later(later))
}

/// Applies one [`DomainReviewAttached`] event to [`QueueBridge`]'s review store and any matching queued patch.
///
/// Returns `true` when at least one currently queued patch was updated.
pub fn apply_domain_review_attached(bridge: &mut QueueBridge, attached: &DomainReviewAttached) -> bool {
    bridge.review_store.record_attached(attached);
    let mut applied_to_patch = false;
    for record in &mut bridge.patches {
        let matches_id = attached.patch_id.is_some_and(|id| record.patch.id == id);
        let matches_branch = !attached.branch.is_empty()
            && record.patch.branch.to_ref_name().as_str() == attached.branch.as_str().trim();
        let matches_commit = attached.commit.is_none_or(|digest| record.commit.digest() == digest);
        if matches_id || (matches_branch && matches_commit) {
            upsert_domain_card(&mut record.patch.review_cards, attached.card.clone());
            applied_to_patch = true;
        }
    }
    applied_to_patch
}

/// Applies one `SwarmTasteForkRaised` into [`QueueBridge`]'s review store and any matching queued patch.
pub fn apply_swarm_taste_fork_raised(bridge: &mut QueueBridge, raised: &SwarmTasteForkRaised) -> bool {
    let Some((branch, card)) = bridge.review_store.record_swarm_taste_fork_raised(raised) else {
        return false;
    };
    let mut changed = false;
    let target_name = branch.to_ref_name();
    for record in &mut bridge.patches {
        if record.patch.branch == branch || record.patch.branch.to_ref_name() == target_name {
            upsert_swarm_review_card(&mut record.patch.review_cards, card.clone());
            changed = true;
        }
    }
    changed
}

/// Applies one `SwarmVerdictRecorded` into [`QueueBridge`]'s review store and any matching queued patch.
pub fn apply_swarm_verdict_recorded(bridge: &mut QueueBridge, recorded: &SwarmVerdictRecorded) -> bool {
    let Some((branch, card)) = bridge.review_store.record_swarm_verdict(recorded) else {
        return false;
    };
    let mut changed = false;
    let target_name = branch.to_ref_name();
    for record in &mut bridge.patches {
        if record.patch.branch == branch || record.patch.branch.to_ref_name() == target_name {
            upsert_domain_card(&mut record.patch.review_cards, card.clone());
            changed = true;
        }
    }
    changed
}

/// Handles Desk's Audio A/B preview command without requiring audio hardware in headless environments.
pub fn handle_audio_preview_command(
    bridge: &mut QueueBridge,
    command: ReviewAudioCommand,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    match command {
        ReviewAudioCommand::Stop => {
            bridge.review_store.active_audio_preview = None;
            Ok(())
        }
        ReviewAudioCommand::Play { patch_id, blob } => {
            bridge.review_store.active_audio_preview = Some((patch_id, blob));
            turn.to(path::<Journal>(()))
                .ask(&ReadArtifact { digest: blob.digest() }, &ArtifactContext::ReviewAudio { blob })?;
            Ok(())
        }
    }
}

/// Receives the audio `Blob` read from `Journal` for an active review audio A/B preview request.
pub fn on_review_audio_blob_read(
    bridge: &mut QueueBridge,
    answered: Answered<ArtifactRead>,
    blob: Ref<Blob>,
    turn: &mut Turn<'_, QueueBridge>,
) {
    let Answered::Yes(ArtifactRead::Found { payload, .. }) = answered else {
        return;
    };
    let bytes = turn.read(&payload);
    let mut budget = Budget::new(bytes.len().saturating_mul(4).max(65_536));
    if let Ok(decoded) = from_bytes::<Blob>(bytes, &mut budget) {
        bridge.review_store.loaded_audio_preview = Some((blob, decoded.0.len()));
    }
}

fn stage_visual_comparison(
    batch: &mut Batch,
    input: VisualComparisonInput,
    staged_blobs: &mut u32,
) -> Result<VisualComparison, Str> {
    let before_blob = match (input.before_blob, input.before_png) {
        (_, Some(bytes)) => {
            validate_image_bytes(&bytes, "before_png")?;
            let staged = batch.stage(&Blob(bytes)).map_err(|why| text!("failed to stage before_png blob: {why}"))?;
            *staged_blobs = staged_blobs.saturating_add(1);
            Some(staged)
        }
        (Some(existing), None) => Some(existing),
        (None, None) => None,
    };

    let (after_blob, inferred_dims) = match (input.after_blob, input.after_png) {
        (_, Some(bytes)) => {
            validate_image_bytes(&bytes, "after_png")?;
            let dims = parse_image_dimensions(&bytes);
            let staged = batch.stage(&Blob(bytes)).map_err(|why| text!("failed to stage after_png blob: {why}"))?;
            *staged_blobs = staged_blobs.saturating_add(1);
            (staged, dims)
        }
        (Some(existing), None) => (existing, None),
        (None, None) => {
            return Err(Str::from_static("visual comparison requires either after_blob or non-empty after_png bytes"));
        }
    };

    let (width_pixels, height_pixels) = if input.width_pixels > 0 && input.height_pixels > 0 {
        (input.width_pixels, input.height_pixels)
    } else if let Some((w, h)) = inferred_dims {
        (w, h)
    } else {
        (input.width_pixels, input.height_pixels)
    };

    Ok(VisualComparison {
        label: input.label,
        before_blob,
        after_blob,
        diff_note: input.diff_note,
        width_pixels,
        height_pixels,
    })
}

fn stage_audio_comparison(
    batch: &mut Batch,
    input: AudioComparisonInput,
    staged_blobs: &mut u32,
) -> Result<AudioComparison, Str> {
    let before_audio = match (input.before_audio, input.before_audio_bytes) {
        (_, Some(bytes)) => {
            validate_media_bytes(&bytes, "before_audio_bytes")?;
            let staged =
                batch.stage(&Blob(bytes)).map_err(|why| text!("failed to stage before_audio_bytes blob: {why}"))?;
            *staged_blobs = staged_blobs.saturating_add(1);
            Some(staged)
        }
        (Some(existing), None) => Some(existing),
        (None, None) => None,
    };

    let after_audio = match (input.after_audio, input.after_audio_bytes) {
        (_, Some(bytes)) => {
            validate_media_bytes(&bytes, "after_audio_bytes")?;
            let staged =
                batch.stage(&Blob(bytes)).map_err(|why| text!("failed to stage after_audio_bytes blob: {why}"))?;
            *staged_blobs = staged_blobs.saturating_add(1);
            staged
        }
        (Some(existing), None) => existing,
        (None, None) => {
            return Err(Str::from_static(
                "audio comparison requires either after_audio or non-empty after_audio_bytes",
            ));
        }
    };

    Ok(AudioComparison {
        label: input.label,
        before_audio,
        after_audio,
        duration_millis: input.duration_millis,
        format: input.format,
    })
}

fn validate_media_bytes(bytes: &[u8], field: &str) -> Result<(), Str> {
    if bytes.is_empty() {
        return Err(text!("{field} must not be empty"));
    }
    if bytes.len() > MAX_MEDIA_BLOB_BYTES {
        return Err(text!("{field} exceeds maximum blob size of {MAX_MEDIA_BLOB_BYTES} bytes"));
    }
    Ok(())
}

fn validate_image_bytes(bytes: &[u8], field: &str) -> Result<(), Str> {
    validate_media_bytes(bytes, field)?;
    if !bytes.starts_with(PNG_MAGIC) && !bytes.starts_with(JPEG_MAGIC) {
        return Err(text!("{field} must be valid PNG or JPEG bytes"));
    }
    Ok(())
}

/// Extracts `(width_pixels, height_pixels)` from a PNG IHDR header when present.
fn parse_image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() >= 24 && bytes.starts_with(PNG_MAGIC) && &bytes[12..16] == b"IHDR" {
        let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        if width > 0 && height > 0 {
            return Some((width, height));
        }
    }
    None
}

fn upsert_domain_card(list: &mut Vec<DomainReviewCard>, card: DomainReviewCard) {
    if let Some(existing) = list.iter_mut().find(|item| item.title == card.title && item.domain == card.domain) {
        *existing = card;
    } else {
        list.push(card);
    }
}

fn upsert_swarm_review_card(list: &mut Vec<DomainReviewCard>, card: DomainReviewCard) {
    if let Some(existing) = list.iter_mut().find(|item| item.title == card.title) {
        *existing = card;
    } else {
        list.push(card);
    }
}

fn upsert_swarm_critique(
    list: &mut Vec<DomainReviewCard>,
    domain: ReviewDomain,
    critique: ReviewCritique,
) -> DomainReviewCard {
    const SWARM_TITLE: &str = "Swarm Critique";
    if let Some(existing) = list.iter_mut().find(|item| item.title.as_str() == SWARM_TITLE) {
        if let Some(slot) = existing.critiques.iter_mut().find(|item| item.card_id == critique.card_id) {
            *slot = critique;
        } else {
            existing.critiques.push(critique);
        }
        return existing.clone();
    }
    let card = DomainReviewCard {
        title: Str::from_static(SWARM_TITLE),
        domain,
        summary: critique.summary.clone(),
        comparisons: Vec::new(),
        metrics: Vec::new(),
        critiques: vec![critique],
        audio_ab: None,
    };
    list.push(card.clone());
    card
}
