//! Domain Review Card view projections, on-demand Journal image loading, `Lightbox` zoom state, collapsible
//! `CritiqueCard` disclosures, and Audio A/B preview controls for [`Desk`].

use crate::Desk;
use crate::items::StageLens;
use crate::live::{DeskArtifactRead, DeskPatchFileDiff};
use aethereal_actor::Answered;
use aethereal_actor::{Fault, Turn, path};
use aethereal_bloomery_desk_ui::review::{self as diff_review, FileDiffLoadState};
use aethereal_bloomery_desk_ui::styles::SabiTone;
use aethereal_bloomery_journal::{Blob, Journal, ReadArtifact};
use aethereal_bloomery_stage::{
    CritiqueVerdict, DomainReviewCard, LoadPatchFileDiff, MetricStatus, PatchFileDiffLoaded, QueuedPatch,
    ReviewAudioCommand, ReviewDomain, StageBus, StageBusCommand, StageSwarmAction, SwarmRunId,
};
use aethereal_bloomery_swarm::TasteForkId;
use aethereal_data::{Budget, Digest, Str, from_bytes, text};
use aethereal_lattice::controls::{LightboxAction, LightboxItem, LightboxState, SegmentItem, SegmentItems};
use aethereal_lattice::palette::Palette;
use aethereal_ui::pixels::Pixels;
use std::collections::BTreeMap;

/// Segment id for the default Domain Review + Diff view inside `ReviewStage`.
pub const REVIEW_SURFACE_MODE_REVIEW: u32 = 0;

/// Segment id for the Diff-focused view inside `ReviewStage`.
pub const REVIEW_SURFACE_MODE_DIFF: u32 = 1;

/// Maximum Journal PNG/JPEG blob decode budget when loading a selected patch's review sheet.
const REVIEW_IMAGE_BUDGET_BYTES: usize = 16 << 20;

/// Maximum omitted or truncated files auto-loaded when a patch opens in `ReviewStage`.
pub const MAX_AUTO_LOAD_REVIEW_FILES: usize = 8;

/// Maximum on-demand full file diffs cached simultaneously for the active Review patch.
const MAX_CACHED_REVIEW_FILE_DIFFS: usize = 32;

/// Maximum total parsed diff lines retained across all on-demand loaded files for the active Review patch.
const MAX_CACHED_REVIEW_DIFF_LINES: usize = 50_000;

/// Bounded ephemeral cache of on-demand full single-file diffs for the currently open Review patch.
#[derive(Debug, Default)]
pub struct ReviewFileDiffCache {
    patch_id: Option<u64>,
    pub files: BTreeMap<Str, FileDiffLoadState>,
    loaded_order: Vec<Str>,
    cached_lines: usize,
}

impl ReviewFileDiffCache {
    /// Resets the cache for a newly opened Review patch.
    pub fn reset_for_patch(&mut self, patch_id: u64) {
        self.clear();
        self.patch_id = Some(patch_id);
    }

    /// Evicts all cached on-demand file diffs and line storage.
    pub fn clear(&mut self) {
        self.patch_id = None;
        self.files.clear();
        self.loaded_order.clear();
        self.cached_lines = 0;
    }

    /// Patch id currently associated with this cache, if any.
    #[must_use]
    pub const fn patch_id(&self) -> Option<u64> {
        self.patch_id
    }

    /// Whether an on-demand load for `path` is currently in flight.
    #[must_use]
    pub fn is_loading(&self, path: &Str) -> bool {
        matches!(self.files.get(path), Some(FileDiffLoadState::Loading))
    }

    /// Number of files currently holding full loaded diff lines in memory.
    #[must_use]
    pub fn loaded_file_count(&self) -> usize {
        self.loaded_order.len()
    }

    /// Total parsed diff lines currently retained across loaded files.
    #[must_use]
    pub const fn cached_line_count(&self) -> usize {
        self.cached_lines
    }

    /// Marks `path` as in flight for `patch_id`.
    pub fn mark_loading(&mut self, patch_id: u64, path: Str) {
        if self.patch_id != Some(patch_id) {
            self.reset_for_patch(patch_id);
        }
        self.remove_loaded_accounting(&path);
        self.files.insert(path, FileDiffLoadState::Loading);
    }

    /// Stores a completed, notice, or failed on-demand diff load result while enforcing cache caps.
    pub fn insert_state(&mut self, patch_id: u64, path: Str, state: FileDiffLoadState) {
        if self.patch_id != Some(patch_id) {
            return;
        }
        self.remove_loaded_accounting(&path);
        if let FileDiffLoadState::Loaded { ref lines, .. } = state {
            let incoming = lines.len();
            while !self.loaded_order.is_empty()
                && (self.loaded_order.len() >= MAX_CACHED_REVIEW_FILE_DIFFS
                    || self.cached_lines.saturating_add(incoming) > MAX_CACHED_REVIEW_DIFF_LINES)
            {
                let evicted = self.loaded_order.remove(0);
                if let Some(FileDiffLoadState::Loaded { lines: old_lines, .. }) = self.files.remove(&evicted) {
                    self.cached_lines = self.cached_lines.saturating_sub(old_lines.len());
                }
            }
            self.cached_lines = self.cached_lines.saturating_add(incoming);
            self.loaded_order.push(path.clone());
        }
        self.files.insert(path, state);
    }

    fn remove_loaded_accounting(&mut self, path: &Str) {
        if let Some(pos) = self.loaded_order.iter().position(|entry| entry == path) {
            self.loaded_order.remove(pos);
        }
        if let Some(FileDiffLoadState::Loaded { lines, .. }) = self.files.get(path) {
            self.cached_lines = self.cached_lines.saturating_sub(lines.len());
        }
    }
}

/// Active audio A/B playback state tracked in Desk's Review surface.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ReviewAudioPlayState {
    #[default]
    Idle,
    PlayingBefore(usize),
    PlayingAfter(usize),
}

/// Active Swarm visual review (`Atelier` / `Crystallize` `TasteFork` or visual Stage Outcome) opened inside Desk's
/// Center `Review` surface reusing `#1163`'s `DomainReviewCard` and `#1161`'s `Lightbox`.
#[derive(Debug, Clone, PartialEq)]
pub struct OpenSwarmReview {
    pub run_id: SwarmRunId,
    pub title: Str,
    pub subtitle: Str,
    pub badge_label: Str,
    pub fork_id: Option<TasteForkId>,
    pub approve_label: Str,
    pub rework_label: Str,
    pub card: DomainReviewCard,
}

/// Ephemeral derived cache and interaction state for Domain Review Cards inside `DrawerViewCache`.
#[derive(Debug, Default)]
pub struct DomainReviewState {
    pub surface_mode: u32,
    pub swarm_review: Option<OpenSwarmReview>,
    pub cards: Vec<ReviewDomainCardItem>,
    pub images: BTreeMap<Digest, Pixels>,
    pub in_flight_images: Vec<Digest>,
    pub open_critiques: Vec<u64>,
    pub audio_state: ReviewAudioPlayState,
}

impl DomainReviewState {
    /// Resets per-patch transient state when switching or closing the open review patch.
    pub fn reset_for_patch(&mut self) {
        self.surface_mode = REVIEW_SURFACE_MODE_REVIEW;
        self.swarm_review = None;
        self.open_critiques.clear();
        self.audio_state = ReviewAudioPlayState::Idle;
    }
}

/// View projection for one `DomainReviewCard` rendered at the top of `ReviewStage`.
#[allow(clippy::struct_excessive_bools, reason = "independent view-model visibility flags for declarative markup")]
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewDomainCardItem {
    pub id: u64,
    pub card_index: usize,
    pub title: Str,
    pub domain_label: Str,
    pub domain_tone: SabiTone,
    pub badge_text: Str,
    pub summary: Str,
    pub has_summary: bool,
    pub has_visuals: bool,
    pub comparisons: Vec<ReviewVisualItem>,
    pub has_metrics: bool,
    pub metrics: Vec<ReviewMetricItem>,
    pub has_critiques: bool,
    pub critiques: Vec<ReviewCritiqueItem>,
    pub has_audio: bool,
    pub audio_label: Str,
    pub audio_meta: Str,
    pub audio_has_before: bool,
    pub audio_playing_before: bool,
    pub audio_playing_after: bool,
    pub audio_playing_any: bool,
}

/// View projection for one before/after (or standalone) visual comparison inside a Domain Review Card.
#[allow(clippy::struct_excessive_bools, reason = "independent frame readiness flags for declarative markup")]
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewVisualItem {
    pub id: u64,
    pub label: Str,
    pub dimensions: Str,
    pub has_dimensions: bool,
    pub diff_note: Str,
    pub has_diff_note: bool,
    pub has_before: bool,
    pub before_ready: bool,
    pub before_pixels: Pixels,
    pub before_zoom_key: u64,
    pub after_ready: bool,
    pub after_pixels: Pixels,
    pub after_zoom_key: u64,
}

/// View projection for one quantitative before/after metric pill inside a Domain Review Card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewMetricItem {
    pub id: u64,
    pub name: Str,
    pub value_delta: Str,
    pub status_label: Str,
    pub tone: SabiTone,
}

/// View projection for one collapsible `CritiqueCard` verdict inside a Domain Review Card.
#[allow(clippy::struct_excessive_bools, reason = "independent view-model visibility flags for declarative markup")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewCritiqueItem {
    pub id: u64,
    pub header: Str,
    pub verdict_label: Str,
    pub verdict_tone: SabiTone,
    pub score_label: Str,
    pub has_score: bool,
    pub summary: Str,
    pub has_summary: bool,
    pub open: bool,
    pub has_findings: bool,
    pub findings: Vec<ReviewFindingItem>,
}

/// One bullet finding rendered inside an expanded [`ReviewCritiqueItem`] `Disclosure`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewFindingItem {
    pub id: u64,
    pub text: Str,
}

#[aethereal_ui::events]
impl Desk {
    /// Switches the Review surface between `Review` (Domain Cards + Diff) and `Diff` (Diff-focused).
    pub fn select_review_surface_mode(&mut self, mode: u32) {
        self.drawer_cache.domain_review.surface_mode = mode;
    }

    /// Magnifies one Before or After comparison image inside Desk's unified zoom/pan/stepping `Lightbox`, populating
    /// the deck with every loaded visual comparison on that card so the reviewer can step across Before/After sheets.
    pub fn open_review_visual_lightbox(&mut self, frame_key: u64) {
        let Some((card_index, comp_index, is_after)) = decode_frame_key(frame_key) else {
            return;
        };
        let card_owned: DomainReviewCard = if self.is_swarm_review_active() {
            let Some(active) = &self.drawer_cache.domain_review.swarm_review else {
                return;
            };
            if card_index != 0 {
                return;
            }
            active.card.clone()
        } else {
            let Some(patch) = self.open_review_patch() else {
                return;
            };
            let Some(card) = patch.review_cards.get(card_index) else {
                return;
            };
            card.clone()
        };
        let card = &card_owned;

        let mut items = Vec::new();
        let mut clicked_index = None;
        for (idx, comp) in card.comparisons.iter().enumerate() {
            let base = if comp.label.as_str().trim().is_empty() {
                card.title.as_str()
            } else {
                comp.label.as_str()
            };
            let dims = comp.dimensions_label();
            let diff = comp.diff_note.as_str().trim();
            let badge = if !dims.is_empty() && !diff.is_empty() {
                text!("{} · {diff}", dims.as_str())
            } else if !dims.is_empty() {
                dims
            } else if !diff.is_empty() {
                Str::copy_str(diff)
            } else {
                Str::empty()
            };

            if let Some(before) = comp.before_blob {
                if let Some(pixels) = self.drawer_cache.domain_review.images.get(&before.digest()).cloned() {
                    if idx == comp_index && !is_after {
                        clicked_index = Some(items.len());
                    }
                    items.push(LightboxItem::new(pixels, text!("{base} — Before")).with_badge(badge.clone()));
                }
            }
            if let Some(pixels) = self.drawer_cache.domain_review.images.get(&comp.after_blob.digest()).cloned() {
                if idx == comp_index && is_after {
                    clicked_index = Some(items.len());
                }
                items.push(LightboxItem::new(pixels, text!("{base} — After")).with_badge(badge));
            }
        }
        let Some(start_index) = clicked_index else {
            return;
        };
        self.review_lightbox.open_at(items, start_index);
    }

    /// Applies zoom, pan, fit-mode, stepping, or dismissal actions raised by Desk's review `Lightbox`.
    pub fn on_review_lightbox(&mut self, action: LightboxAction) {
        let closing = matches!(action, LightboxAction::Closed);
        self.review_lightbox.apply(action);
        if closing {
            self.settle_focus();
        }
    }

    /// Toggles expansion of one critic `Disclosure` row inside the open Review card.
    pub fn toggle_review_critique(&mut self, critique_id: u64) {
        let open = &mut self.drawer_cache.domain_review.open_critiques;
        if let Some(pos) = open.iter().position(|existing| *existing == critique_id) {
            open.remove(pos);
        } else {
            open.push(critique_id);
        }
        self.refresh_review_domain_cache();
    }

    /// Starts audio A/B playback for the `Before` (A) clip of `card_index`.
    pub fn play_review_audio_before(&mut self, turn: &mut Turn<'_, Self>, card_index: usize) -> Result<(), Fault> {
        let Some((patch_id, blob)) = self.review_audio_blob(card_index, false) else {
            return Ok(());
        };
        self.drawer_cache.domain_review.audio_state = ReviewAudioPlayState::PlayingBefore(card_index);
        self.refresh_review_domain_cache();
        self.send_stage_command(&StageBusCommand::ReviewAudioPreview(ReviewAudioCommand::Play { patch_id, blob }), turn)
    }

    /// Starts audio A/B playback for the `After` (B) clip of `card_index`.
    pub fn play_review_audio_after(&mut self, turn: &mut Turn<'_, Self>, card_index: usize) -> Result<(), Fault> {
        let Some((patch_id, blob)) = self.review_audio_blob(card_index, true) else {
            return Ok(());
        };
        self.drawer_cache.domain_review.audio_state = ReviewAudioPlayState::PlayingAfter(card_index);
        self.refresh_review_domain_cache();
        self.send_stage_command(&StageBusCommand::ReviewAudioPreview(ReviewAudioCommand::Play { patch_id, blob }), turn)
    }

    /// Stops any active audio A/B preview playback.
    pub fn stop_review_audio(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.drawer_cache.domain_review.audio_state == ReviewAudioPlayState::Idle {
            return Ok(());
        }
        self.drawer_cache.domain_review.audio_state = ReviewAudioPlayState::Idle;
        self.refresh_review_domain_cache();
        self.send_stage_command(&StageBusCommand::ReviewAudioPreview(ReviewAudioCommand::Stop), turn)
    }

    /// Approves and advances the waiting Swarm `TasteFork` currently open in Center `Review`.
    pub fn approve_open_swarm_review(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.answer_open_swarm_review(true, turn)
    }

    /// Requests changes (rework) on the waiting Swarm `TasteFork` currently open in Center `Review`.
    pub fn rework_open_swarm_review(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.answer_open_swarm_review(false, turn)
    }

    /// Automatically requests full single-file diffs for up to `MAX_AUTO_LOAD_REVIEW_FILES` omitted or truncated
    /// files in the currently open Review patch.
    pub fn auto_load_open_review_diffs(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(patch) = self.open_review_patch().cloned() else {
            return Ok(());
        };
        if self.drawer_cache.review_file_diffs.patch_id() != Some(patch.id) {
            self.drawer_cache.review_file_diffs.reset_for_patch(patch.id);
        }
        let files = diff_review::parse_patch_files(&patch);
        let mut dispatched = false;
        let mut attempted = self.drawer_cache.review_file_diffs.files.len();
        for file in files {
            if attempted >= MAX_AUTO_LOAD_REVIEW_FILES {
                break;
            }
            if !file.completeness.needs_full_diff() {
                continue;
            }
            if self.drawer_cache.review_file_diffs.files.contains_key(&file.path) {
                continue;
            }
            self.drawer_cache.review_file_diffs.mark_loading(patch.id, file.path.clone());
            turn.to(path::<StageBus>(())).ask(
                &LoadPatchFileDiff { patch_id: patch.id, path: file.path.clone() },
                &DeskPatchFileDiff { patch_id: patch.id, path: file.path },
            )?;
            attempted += 1;
            dispatched = true;
        }
        if dispatched {
            self.refresh_review_view_cache();
        }
        Ok(())
    }

    /// Manually requests (or retries) the full single-file unified diff for `file_index` in the open Review patch.
    pub fn load_review_file_diff_impl(&mut self, turn: &mut Turn<'_, Self>, file_index: usize) -> Result<(), Fault> {
        let Some(patch) = self.open_review_patch().cloned() else {
            return Ok(());
        };
        let files = diff_review::parse_patch_files(&patch);
        let Some(file) = files.get(file_index) else {
            return Ok(());
        };
        if self.drawer_cache.review_file_diffs.is_loading(&file.path) {
            return Ok(());
        }
        self.drawer_cache.review_file_diffs.mark_loading(patch.id, file.path.clone());
        self.refresh_review_view_cache();
        turn.to(path::<StageBus>(())).ask(
            &LoadPatchFileDiff { patch_id: patch.id, path: file.path.clone() },
            &DeskPatchFileDiff { patch_id: patch.id, path: file.path.clone() },
        )?;
        Ok(())
    }

    /// Applies an answered on-demand full single-file diff into `Desk`'s Review diff cache, ignoring stale replies.
    pub fn on_patch_file_diff_loaded(
        &mut self,
        answered: Answered<PatchFileDiffLoaded>,
        ctx: DeskPatchFileDiff,
        turn: &mut Turn<'_, Self>,
    ) {
        if self.open_review.patch_id() != Some(ctx.patch_id) {
            return;
        }
        let next_state = match answered {
            Answered::Yes(PatchFileDiffLoaded::Loaded { patch_id, added_lines, removed_lines, patch, .. })
                if patch_id == ctx.patch_id =>
            {
                let raw = turn.read_utf8(&patch);
                let lines = diff_review::parse_single_file_hunks(raw);
                FileDiffLoadState::Loaded { added: added_lines, removed: removed_lines, lines }
            }
            Answered::Yes(PatchFileDiffLoaded::BinaryOrOversized { reason, .. }) => FileDiffLoadState::Notice(reason),
            Answered::Yes(PatchFileDiffLoaded::Unchanged { .. }) => {
                FileDiffLoadState::Notice(Str::from_static("No textual changes in this file"))
            }
            Answered::Yes(PatchFileDiffLoaded::Unavailable { reason, .. }) => FileDiffLoadState::Failed(reason),
            _ => FileDiffLoadState::Failed(Str::from_static("Full diff loader did not respond")),
        };
        self.drawer_cache.review_file_diffs.insert_state(ctx.patch_id, ctx.path, next_state);
        self.refresh_review_view_cache();
    }

    /// Number of files currently holding full on-demand loaded diff lines in the active Review cache.
    #[must_use]
    pub fn review_loaded_diff_file_count(&self) -> usize {
        self.drawer_cache.review_file_diffs.loaded_file_count()
    }

    /// Total parsed diff lines currently held in the active Review on-demand diff cache.
    #[must_use]
    pub fn review_loaded_diff_line_count(&self) -> usize {
        self.drawer_cache.review_file_diffs.cached_line_count()
    }

    /// Returns from Center Visual Review back to the Center Stage `Swarm` Topology Map.
    pub fn back_to_swarm_from_review(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.review_lightbox.close();
        self.set_active_lens(StageLens::Swarm, turn)?;
        self.sync_stage_rect(turn)?;
        self.settle_focus();
        Ok(())
    }
}

impl Desk {
    fn review_audio_blob(
        &self,
        card_index: usize,
        is_after: bool,
    ) -> Option<(u64, aethereal_bloomery_journal::Ref<Blob>)> {
        let patch = self.open_review_patch()?;
        let audio = patch.review_cards.get(card_index)?.audio_ab.as_ref()?;
        let blob = if is_after {
            audio.after_audio
        } else {
            audio.before_audio?
        };
        Some((patch.id, blob))
    }

    /// Resolves the `aethereal-lattice` [`Palette`] matching Desk's active `WorkbenchTheme`.
    #[must_use]
    pub fn lattice_palette(&self) -> Palette {
        self.theme.lattice_palette()
    }

    /// Whether the currently open Review patch carries one or more [`DomainReviewCard`]s.
    #[must_use]
    pub fn review_has_domain_cards(&self) -> bool {
        !self.drawer_cache.domain_review.cards.is_empty()
    }

    /// Whether the Domain Review Cards section is currently visible in `ReviewStage`.
    #[must_use]
    pub fn show_review_domain_cards(&self) -> bool {
        self.review_has_domain_cards() && self.drawer_cache.domain_review.surface_mode == REVIEW_SURFACE_MODE_REVIEW
    }

    /// Active segment id (`0` = Review, `1` = Diff) inside `ReviewStage`'s `SegmentedControl`.
    #[must_use]
    pub fn review_surface_mode(&self) -> u32 {
        self.drawer_cache.domain_review.surface_mode
    }

    /// Segment items (`Review` | `Diff`) shown in the Review bar when Domain Review Cards exist.
    #[must_use]
    pub fn review_surface_mode_items(&self) -> SegmentItems {
        let count = self.drawer_cache.domain_review.cards.len();
        let review_label = if count > 1 {
            text!("Review ({count})")
        } else {
            Str::from_static("Review")
        };
        [
            SegmentItem::new(REVIEW_SURFACE_MODE_REVIEW, review_label),
            SegmentItem::new(REVIEW_SURFACE_MODE_DIFF, Str::from_static("Diff")),
        ]
        .into_iter()
        .collect()
    }

    /// Cached view items for all [`DomainReviewCard`]s on the currently open Review patch.
    #[must_use]
    pub fn review_domain_card_items(&self) -> Vec<ReviewDomainCardItem> {
        self.drawer_cache.domain_review.cards.clone()
    }

    /// Current modal state for Desk's full-screen visual `Lightbox`.
    #[must_use]
    pub fn review_lightbox_state(&self) -> LightboxState {
        self.review_lightbox.clone()
    }

    /// Opens a Swarm visual review card inside Desk's Center `Review` surface reusing `#1163`'s `DomainReviewCard`.
    pub fn open_swarm_visual_review(
        &mut self,
        review: OpenSwarmReview,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.review_lightbox.close();
        self.drawer_cache.domain_review.surface_mode = REVIEW_SURFACE_MODE_REVIEW;
        self.drawer_cache.domain_review.open_critiques.clear();
        self.drawer_cache.domain_review.audio_state = ReviewAudioPlayState::Idle;
        self.drawer_cache.domain_review.swarm_review = Some(review);
        self.refresh_review_domain_cache();
        self.request_open_review_images(turn);
        self.set_active_lens(StageLens::SwarmReview, turn)?;
        self.sync_stage_rect(turn)?;
        self.settle_focus();
        Ok(())
    }

    fn answer_open_swarm_review(&mut self, approve_advance: bool, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(active) = self.drawer_cache.domain_review.swarm_review.clone() else {
            return Ok(());
        };
        let Some(fork_id) = active.fork_id else {
            return Ok(());
        };
        let choice = if approve_advance {
            active.approve_label
        } else {
            active.rework_label
        };
        self.drawer_cache.domain_review.swarm_review = None;
        self.review_lightbox.close();
        self.refresh_review_domain_cache();
        self.set_active_lens(StageLens::Swarm, turn)?;
        let action = StageSwarmAction::AnswerTasteFork { run_id: active.run_id, fork_id, choice, approve_advance };
        self.send_stage_command(&StageBusCommand::Swarm(action), turn)?;
        self.sync_stage_rect(turn)?;
        self.settle_focus();
        Ok(())
    }

    /// Requests any uncached `Journal` PNG/JPEG blobs for the currently selected Review patch or Swarm Visual Review.
    pub fn request_open_review_images(&mut self, turn: &mut Turn<'_, Self>) {
        let mut digests: Vec<Digest> = Vec::new();
        if let Some(active) = &self.drawer_cache.domain_review.swarm_review {
            for comp in &active.card.comparisons {
                if let Some(before) = comp.before_blob {
                    digests.push(before.digest());
                }
                digests.push(comp.after_blob.digest());
            }
        }
        if let Some(patch) = self.open_review_patch() {
            for card in &patch.review_cards {
                for comp in &card.comparisons {
                    if let Some(before) = comp.before_blob {
                        digests.push(before.digest());
                    }
                    digests.push(comp.after_blob.digest());
                }
            }
        }

        for digest in digests {
            if self.drawer_cache.domain_review.images.contains_key(&digest)
                || self.drawer_cache.domain_review.in_flight_images.contains(&digest)
            {
                continue;
            }
            self.drawer_cache.domain_review.in_flight_images.push(digest);
            let _ =
                turn.to(path::<Journal>(())).ask(&ReadArtifact { digest }, &DeskArtifactRead::ReviewImage { digest });
        }
    }

    /// Handles a `Journal::ReadArtifact` response for a selected patch's review image blob.
    pub fn on_review_image_blob_loaded(&mut self, digest: Digest, bytes: &[u8]) {
        self.drawer_cache.domain_review.in_flight_images.retain(|pending| *pending != digest);
        let Ok(blob) = from_bytes::<Blob>(bytes, &mut Budget::new(REVIEW_IMAGE_BUDGET_BYTES)) else {
            return;
        };
        let Ok(pixels) = Pixels::decode(&blob.0) else {
            return;
        };
        self.drawer_cache.domain_review.images.insert(digest, pixels);
        self.refresh_review_domain_cache();
    }

    /// Clears in-flight marker if a review image blob read fails or returns missing.
    pub fn on_review_image_blob_failed(&mut self, digest: Digest) {
        self.drawer_cache.domain_review.in_flight_images.retain(|pending| *pending != digest);
    }

    /// Rebuilds the cached `ReviewDomainCardItem` list for the currently open Swarm Visual Review or Review patch.
    pub fn refresh_review_domain_cache(&mut self) {
        if let Some(active) = self.drawer_cache.domain_review.swarm_review.clone() {
            let state = &self.drawer_cache.domain_review;
            let fallback = placeholder_pixels();
            let card_item = build_one_card_item(
                0,
                &active.card,
                &state.images,
                &state.open_critiques,
                state.audio_state,
                &fallback,
            );
            self.drawer_cache.domain_review.cards = vec![card_item];
            return;
        }
        let Some(patch) = self.open_review_patch().cloned() else {
            self.drawer_cache.domain_review.cards.clear();
            return;
        };
        let state = &self.drawer_cache.domain_review;
        self.drawer_cache.domain_review.cards =
            build_domain_card_items(&patch, &state.images, &state.open_critiques, state.audio_state);
    }
}

/// Concise domain review badge summary for a Queue drawer patch card (empty when no cards are attached).
#[must_use]
pub fn queue_patch_domain_badge(patch: &QueuedPatch) -> Str {
    let Some(first) = patch.review_cards.first() else {
        return Str::empty();
    };
    if patch.review_cards.len() == 1 {
        first.badge_text()
    } else {
        text!("{} · +{} cards", first.badge_text().as_str(), patch.review_cards.len() - 1)
    }
}

fn build_domain_card_items(
    patch: &QueuedPatch,
    images: &BTreeMap<Digest, Pixels>,
    open_critiques: &[u64],
    audio_state: ReviewAudioPlayState,
) -> Vec<ReviewDomainCardItem> {
    let fallback = placeholder_pixels();
    patch
        .review_cards
        .iter()
        .enumerate()
        .map(|(card_index, card)| build_one_card_item(card_index, card, images, open_critiques, audio_state, &fallback))
        .collect()
}

fn build_one_card_item(
    card_index: usize,
    card: &DomainReviewCard,
    images: &BTreeMap<Digest, Pixels>,
    open_critiques: &[u64],
    audio_state: ReviewAudioPlayState,
    fallback: &Pixels,
) -> ReviewDomainCardItem {
    let comparisons = build_visual_items(card_index, card, images, fallback);
    let metrics = build_metric_items(card_index, card);
    let critiques = build_critique_items(card_index, card, open_critiques);
    let (has_audio, audio_label, audio_meta, audio_has_before) = extract_audio_meta(card);

    let audio_playing_before = audio_state == ReviewAudioPlayState::PlayingBefore(card_index);
    let audio_playing_after = audio_state == ReviewAudioPlayState::PlayingAfter(card_index);
    let audio_playing_any = audio_playing_before || audio_playing_after;

    ReviewDomainCardItem {
        id: u64::try_from(card_index).unwrap_or(0) + 1,
        card_index,
        title: card.title.clone(),
        domain_label: Str::from_static(card.domain.label()),
        domain_tone: domain_card_tone(card),
        badge_text: card.badge_text(),
        summary: card.summary.clone(),
        has_summary: !card.summary.as_str().trim().is_empty(),
        has_visuals: !comparisons.is_empty(),
        comparisons,
        has_metrics: !metrics.is_empty(),
        metrics,
        has_critiques: !critiques.is_empty(),
        critiques,
        has_audio,
        audio_label,
        audio_meta,
        audio_has_before,
        audio_playing_before,
        audio_playing_after,
        audio_playing_any,
    }
}

fn build_visual_items(
    card_index: usize,
    card: &DomainReviewCard,
    images: &BTreeMap<Digest, Pixels>,
    fallback: &Pixels,
) -> Vec<ReviewVisualItem> {
    card.comparisons
        .iter()
        .enumerate()
        .map(|(comp_index, comp)| {
            let before_pixels_opt = comp.before_blob.and_then(|blob| images.get(&blob.digest()).cloned());
            let after_pixels_opt = images.get(&comp.after_blob.digest()).cloned();
            let dimensions = comp.dimensions_label();
            let has_dimensions = !dimensions.is_empty();
            let has_diff_note = !comp.diff_note.as_str().trim().is_empty();
            ReviewVisualItem {
                id: encode_item_id(card_index, comp_index),
                label: comp.label.clone(),
                dimensions,
                has_dimensions,
                diff_note: comp.diff_note.clone(),
                has_diff_note,
                has_before: comp.before_blob.is_some(),
                before_ready: before_pixels_opt.is_some(),
                before_pixels: before_pixels_opt.unwrap_or_else(|| fallback.clone()),
                before_zoom_key: encode_frame_key(card_index, comp_index, false),
                after_ready: after_pixels_opt.is_some(),
                after_pixels: after_pixels_opt.unwrap_or_else(|| fallback.clone()),
                after_zoom_key: encode_frame_key(card_index, comp_index, true),
            }
        })
        .collect()
}

fn build_metric_items(card_index: usize, card: &DomainReviewCard) -> Vec<ReviewMetricItem> {
    card.metrics
        .iter()
        .enumerate()
        .map(|(metric_index, metric)| {
            let status = metric.status();
            ReviewMetricItem {
                id: encode_item_id(card_index, metric_index),
                name: metric.name.clone(),
                value_delta: metric.format_value_and_delta(),
                status_label: Str::from_static(status.label()),
                tone: metric_status_tone(status),
            }
        })
        .collect()
}

fn build_critique_items(card_index: usize, card: &DomainReviewCard, open_critiques: &[u64]) -> Vec<ReviewCritiqueItem> {
    card.critiques
        .iter()
        .enumerate()
        .map(|(critique_index, critique)| {
            let id = encode_item_id(card_index, critique_index);
            let verdict_label = Str::from_static(critique.verdict.label());
            let score_label = critique.score_percent.map_or_else(Str::empty, |pct| text!("{pct}%"));
            let has_score = !score_label.is_empty();
            let header = if has_score {
                text!("{} · {} ({})", critique.reviewer_role.as_str(), verdict_label.as_str(), score_label.as_str())
            } else {
                text!("{} · {}", critique.reviewer_role.as_str(), verdict_label.as_str())
            };
            let findings: Vec<ReviewFindingItem> = critique
                .findings
                .iter()
                .enumerate()
                .map(|(finding_index, line)| ReviewFindingItem {
                    id: (id << 16) | u64::try_from(finding_index).unwrap_or(u64::MAX),
                    text: text!("• {}", line.as_str()),
                })
                .collect();
            ReviewCritiqueItem {
                id,
                header,
                verdict_label,
                verdict_tone: critique_verdict_tone(critique.verdict),
                score_label,
                has_score,
                summary: critique.summary.clone(),
                has_summary: !critique.summary.as_str().trim().is_empty(),
                open: open_critiques.contains(&id),
                has_findings: !findings.is_empty(),
                findings,
            }
        })
        .collect()
}

fn extract_audio_meta(card: &DomainReviewCard) -> (bool, Str, Str, bool) {
    card.audio_ab.as_ref().map_or_else(
        || (false, Str::empty(), Str::empty(), false),
        |audio| {
            let fmt = audio.format.as_str().trim();
            let dur = audio.duration_label();
            let meta = match (fmt.is_empty(), dur.is_empty()) {
                (true, true) => Str::from_static("Audio A/B"),
                (false, true) => Str::copy_str(&fmt.to_ascii_uppercase()),
                (true, false) => dur,
                (false, false) => text!("{} · {}", fmt.to_ascii_uppercase(), dur.as_str()),
            };
            (true, audio.label.clone(), meta, audio.before_audio.is_some())
        },
    )
}

fn domain_card_tone(card: &DomainReviewCard) -> SabiTone {
    if card.worst_critique_verdict() == Some(CritiqueVerdict::Block)
        || card.worst_metric_status() == MetricStatus::Regressed
    {
        return SabiTone::Danger;
    }
    if card.worst_critique_verdict() == Some(CritiqueVerdict::NeedsWork)
        || card.worst_metric_status() == MetricStatus::Warn
    {
        return SabiTone::Warn;
    }
    if card.worst_critique_verdict() == Some(CritiqueVerdict::Approve)
        || card.worst_metric_status() == MetricStatus::Pass
    {
        return SabiTone::Clean;
    }
    match card.domain {
        ReviewDomain::Visual | ReviewDomain::Audio | ReviewDomain::Performance | ReviewDomain::General => {
            SabiTone::Muted
        }
    }
}

const fn metric_status_tone(status: MetricStatus) -> SabiTone {
    match status {
        MetricStatus::Pass => SabiTone::Clean,
        MetricStatus::Neutral => SabiTone::Muted,
        MetricStatus::Warn => SabiTone::Warn,
        MetricStatus::Regressed => SabiTone::Danger,
    }
}

const fn critique_verdict_tone(verdict: CritiqueVerdict) -> SabiTone {
    match verdict {
        CritiqueVerdict::Approve => SabiTone::Clean,
        CritiqueVerdict::NeedsWork => SabiTone::Warn,
        CritiqueVerdict::Block => SabiTone::Danger,
        CritiqueVerdict::Analysis => SabiTone::Muted,
    }
}

fn encode_item_id(card_index: usize, item_index: usize) -> u64 {
    let c = u64::try_from(card_index).unwrap_or(0);
    let i = u64::try_from(item_index).unwrap_or(0);
    ((c + 1) << 20) | (i + 1)
}

fn encode_frame_key(card_index: usize, comp_index: usize, is_after: bool) -> u64 {
    let c = u64::try_from(card_index).unwrap_or(0);
    let i = u64::try_from(comp_index).unwrap_or(0);
    (c << 21) | (i << 1) | u64::from(is_after)
}

fn decode_frame_key(key: u64) -> Option<(usize, usize, bool)> {
    let is_after = (key & 1) == 1;
    let comp_index = usize::try_from((key >> 1) & 0xfffff).ok()?;
    let card_index = usize::try_from(key >> 21).ok()?;
    Some((card_index, comp_index, is_after))
}

fn placeholder_pixels() -> Pixels {
    Pixels::new(1, 1, vec![0, 0, 0, 0]).unwrap_or_else(|_| unreachable!("1x1 RGBA buffer is always valid"))
}
