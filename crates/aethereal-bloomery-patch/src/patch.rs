//! Deployed typed `Patch` Stage (`#[stage(label = "Patch", input = Patch, bundle = false)]`, Bloomery ADR-0006 §2.3).
//!
//! Renders a typed [`Patch`] artifact with fixed-position quiet hairline actions (`Apply to main`, `Dismiss`, `Chat`),
//! `Rope`-backed unified diff hunks rendered via `RopeText`, optional Sabi Cost/Attention evidence, and attached
//! [`DomainReviewCard`] metrics and critiques.

use crate::action::{
    ApplyPatch, DismissPatch, LoadPatch, OpenAgentChat, PatchAction, PatchActionHearing, RecordPatchAttentionVerdict,
    SetStageTheme, SetStageUiScale, SubscribePatchActions,
};
use crate::diff::{DiffSection, DiffStats, ParsedDiff, parse_unified_diff};
use crate::styles::{
    action_cluster, body_text, button_hover_bg, button_press_bg, card_body, card_header, card_title, chip_strip,
    detail_row, diff_card, diff_chunk_gutter, diff_chunk_list, diff_chunk_row, diff_chunk_text, diff_file_header,
    diff_file_path, empty_card, evidence_bar, flex_spacer, hairline_btn, hairline_btn_text, hairline_rule,
    header_meta_row, header_stack, header_title, header_title_row, meta_mono, metric_pill, neutral_badge,
    neutral_badge_text, row_top, stage_header, stage_root, stage_scroll, status_dot, surface_card, tone_pill,
    tone_pill_text,
};
use aethereal_actor::{
    Answered, Anywhere, Beginning, Ended, Fault, Portability, Speaks, Subscribers, Turn, Upgrades, actor, path,
};
use aethereal_bloomery_agent::{AgentId, HeadRef, Patch, PatchId, PatchPreviewWasm, PatchReviewCard};
use aethereal_bloomery_desk_ui::DiffLineKind;
use aethereal_bloomery_desk_ui::styles::{SabiTone, WorkbenchTheme};
use aethereal_bloomery_reactor::{
    AwaitView, Reactors, View, ViewAvailable, ViewUpdated, ViewWatched, WatchState, WatchTicket, Watched,
};
use aethereal_bloomery_stage::{
    AttentionSummary, AttentionVerdict, CostSummary, CritiqueVerdict, DomainReviewCard, MetricStatus, OpenTarget,
    StageRect, TrajectoryPhase, ViewerTargetKind, WatchPatch, patch_diff_blob_for_id, stage,
};
use aethereal_bloomery_views::{ReviewAnswer, ReviewPatchDetail, ReviewPatchLookup, ReviewQuery, ReviewView};
use aethereal_data::{Bound, Budget, Ephemeral, Plain, Rope, Str, from_bytes, text, unframe_kind};
use aethereal_files::{FileRead, Files, ReadFile};
use aethereal_render::pass::Interface;
use aethereal_ui::prelude::*;

/// Resolution status of the currently displayed [`Patch`] inside [`PatchStage`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.patch_stage.resolution")]
pub enum PatchResolution {
    /// Awaiting explicit human review.
    #[default]
    Pending,
    /// Human clicked `Apply to main` (or `Apply patch`).
    Applied,
    /// Human clicked `Dismiss`.
    Dismissed,
}

impl PatchResolution {
    const fn label(self) -> &'static str {
        match self {
            Self::Pending => "Pending",
            Self::Applied => "Applied",
            Self::Dismissed => "Dismissed",
        }
    }

    const fn tone(self) -> SabiTone {
        match self {
            Self::Pending => SabiTone::Warn,
            Self::Applied => SabiTone::Clean,
            Self::Dismissed => SabiTone::Muted,
        }
    }

    const fn is_pending(self) -> bool {
        matches!(self, Self::Pending)
    }
}

#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "bloomery.patch_stage.read_ctx")]
/// Ask context for in-flight [`Files`] reads of framed [`Patch`] blobs.
pub struct PatchReadCtx {
    generation: u64,
}

/// Ask context for `Watched<ReviewView>` subscriptions owned by [`PatchStage`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.patch_stage.review_watch")]
pub struct PatchReviewWatch(WatchTicket);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.patch_stage.await_review")]
pub struct PatchAwaitReview {
    patch_id: u64,
}

#[derive(Debug, Clone, Default, Plain)]
#[kind(name = "bloomery.patch_stage.cost_slot")]
enum CostSlot {
    #[default]
    Absent,
    Present(CostSummary),
}

#[derive(Debug, Clone, Default, Plain)]
#[kind(name = "bloomery.patch_stage.attention_slot")]
enum AttentionSlot {
    #[default]
    Absent,
    Present(AttentionSummary),
}

#[derive(Debug, Clone, Default, Plain)]
#[kind(name = "bloomery.patch_stage.rect_slot")]
enum RectSlot {
    #[default]
    Unset,
    Set(StageRect),
}

#[derive(Debug, Clone, Plain)]
#[kind(name = "bloomery.patch_stage.loaded_patch")]
struct LoadedPatch {
    patch: Patch,
    diff_rope: Rope,
    stats: DiffStats,
}

#[derive(Debug, Clone, Default, Plain)]
#[kind(name = "bloomery.patch_stage.content_slot")]
enum PatchContent {
    #[default]
    Empty,
    Loaded(Box<LoadedPatch>),
}

#[derive(Debug, Clone)]
struct DiffChunkView {
    id: u64,
    kind: DiffLineKind,
    line_range: Str,
    text: Rope,
}

#[derive(Debug, Clone)]
struct DiffSectionView {
    id: u64,
    file_path: Str,
    stats_label: Str,
    chunks: Vec<DiffChunkView>,
}

#[derive(Debug, Clone)]
struct CostEntryView {
    id: u64,
    fn_id: Str,
    bounds: Str,
    tier_label: Str,
    tier_tone: SabiTone,
}

#[derive(Debug, Clone)]
struct AttentionItemView {
    id: u64,
    item_index: u64,
    role_label: Str,
    role_tone: SabiTone,
    location: Str,
    summary: Str,
    verdict_label: Str,
    has_verdict: bool,
    helpful_active: bool,
    false_positive_active: bool,
}

#[derive(Debug, Clone)]
struct ReviewMetricView {
    id: u64,
    name: Str,
    value_delta: Str,
    status_label: Str,
    tone: SabiTone,
}

#[derive(Debug, Clone)]
struct ReviewCritiqueView {
    id: u64,
    reviewer: Str,
    verdict_label: Str,
    tone: SabiTone,
    summary: Str,
}

#[derive(Debug, Clone)]
struct ReviewCardView {
    id: u64,
    domain_label: Str,
    title: Str,
    badge: Str,
    summary: Str,
    has_summary: bool,
    has_metrics: bool,
    metrics: Vec<ReviewMetricView>,
    has_critiques: bool,
    critiques: Vec<ReviewCritiqueView>,
}

/// Deployed typed Stage for reviewing a [`Patch`] (`bloomery.patch`) artifact (Bloomery ADR-0006 §2.3).
#[derive(Bound, Portability, Upgrades)]
#[kind(name = "bloomery.patch_stage")]
pub struct PatchStage {
    #[upgrade(required)]
    ui: Screen,
    action_listeners: Subscribers<PatchActionHearing>,
    theme: WorkbenchTheme,
    last_dark_theme: WorkbenchTheme,
    content: PatchContent,
    resolution: PatchResolution,
    cost: CostSlot,
    attention: AttentionSlot,
    review_cards: Vec<DomainReviewCard>,
    load_error: Str,
    active: bool,
    generation: u64,
    rect: RectSlot,
    review_watch: Ephemeral<Watched<ReviewView>>,
}

aethereal_ui::view! { PatchStage, ui,
    Column { style: stage_root(self.theme),
        Row { style: stage_header(self.theme),
            Column { style: header_stack,
                Row { style: header_title_row,
                    Column { style: status_dot(self.theme, self.resolution_tone()) }
                    Text { style: header_title(self.theme), "{self.header_title_text()}" }
                    Column { style: tone_pill(self.theme, self.resolution_tone()),
                        Text { style: tone_pill_text(self.theme, self.resolution_tone()), "{self.resolution_label()}" }
                    }
                }
                Row { style: header_meta_row,
                    Column { show: self.has_patch(), style: neutral_badge(self.theme),
                        Text { style: neutral_badge_text(self.theme), "{self.author_badge_text()}" }
                    }
                    Text { style: meta_mono(self.theme), "{self.branch_route_text()}" }
                    Text { show: self.has_diff_stats(), style: meta_mono(self.theme), "{self.diff_stats_text()}" }
                }
            }
            Row { style: action_cluster,
                Button {
                    name: patch_apply_btn,
                    disabled: !self.can_decide(),
                    style: hairline_btn(self.theme, !self.can_decide()) {
                        hover_background: button_hover_bg(self.theme, !self.can_decide()),
                        press_background: button_press_bg(self.theme, !self.can_decide()),
                    },
                    click => self.apply_patch(),
                    Text { style: hairline_btn_text(self.theme, !self.can_decide()), "{self.apply_button_label()}" }
                }
                Button {
                    name: patch_dismiss_btn,
                    disabled: !self.can_decide(),
                    style: hairline_btn(self.theme, !self.can_decide()) {
                        hover_background: button_hover_bg(self.theme, !self.can_decide()),
                        press_background: button_press_bg(self.theme, !self.can_decide()),
                    },
                    click => self.dismiss_patch(),
                    Text { style: hairline_btn_text(self.theme, !self.can_decide()), "Dismiss" }
                }
                Button {
                    name: patch_chat_btn,
                    disabled: !self.has_patch(),
                    style: hairline_btn(self.theme, !self.has_patch()) {
                        hover_background: button_hover_bg(self.theme, !self.has_patch()),
                        press_background: button_press_bg(self.theme, !self.has_patch()),
                    },
                    click => self.open_author_chat(),
                    Text { style: hairline_btn_text(self.theme, !self.has_patch()), "Chat" }
                }
            }
        }
        Column { style: hairline_rule(self.theme) }
        Row { show: self.has_sabi_evidence(), style: evidence_bar(self.theme),
            Column { show: self.has_cost_summary(), style: tone_pill(self.theme, self.cost_tone()),
                Text { style: tone_pill_text(self.theme, self.cost_tone()), "{self.cost_badge_text()}" }
            }
            Column { show: self.has_attention_summary(), style: tone_pill(self.theme, self.attention_tone()),
                Text { style: tone_pill_text(self.theme, self.attention_tone()), "{self.attention_badge_text()}" }
            }
            Text { show: self.has_build_ids(), style: meta_mono(self.theme), "{self.build_ids_text()}" }
        }
        Column { show: self.has_sabi_evidence(), style: hairline_rule(self.theme) }
        Scroll { ..,
            name: patch_body_scroll,
            style: stage_scroll(self.theme),
            Column { show: !self.load_error.is_empty(), style: empty_card(self.theme),
                Text { style: card_title(self.theme), "Could not open patch" }
                Text { style: body_text(self.theme), "{self.load_error}" }
            }
            Column { show: !self.has_patch() && self.load_error.is_empty(), style: empty_card(self.theme),
                Text { style: card_title(self.theme), "No patch loaded" }
                Text { style: body_text(self.theme), "Open a typed Patch link from Inbox or Chat to review its diff and evidence." }
            }
            Column { show: self.has_cost_entries(), style: surface_card(self.theme),
                Row { style: card_header(self.theme),
                    Text { style: card_title(self.theme), "Sabi Cost Proofs" }
                    Column { style: flex_spacer }
                    Column { style: tone_pill(self.theme, self.cost_tone()),
                        Text { style: tone_pill_text(self.theme, self.cost_tone()), "{self.cost_badge_text()}" }
                    }
                }
                Column { style: card_body,
                    items: self.cost_entry_views() as entry key entry.id,
                    Column { style: detail_row(self.theme),
                        Row { style: row_top,
                            Text { style: diff_file_path(self.theme), text: entry.fn_id }
                            Column { style: tone_pill(self.theme, entry.tier_tone),
                                Text { style: tone_pill_text(self.theme, entry.tier_tone), text: entry.tier_label }
                            }
                        }
                        Text { style: meta_mono(self.theme), text: entry.bounds }
                    }
                }
            }
            Column { show: self.has_attention_items(), style: surface_card(self.theme),
                Row { style: card_header(self.theme),
                    Text { style: card_title(self.theme), "Sabi Attention Findings" }
                    Column { style: flex_spacer }
                    Column { style: tone_pill(self.theme, self.attention_tone()),
                        Text { style: tone_pill_text(self.theme, self.attention_tone()), "{self.attention_badge_text()}" }
                    }
                }
                Column { style: card_body,
                    items: self.attention_item_views() as item key item.id,
                    Column { style: detail_row(self.theme),
                        Row { style: row_top,
                            Column { style: tone_pill(self.theme, item.role_tone),
                                Text { style: tone_pill_text(self.theme, item.role_tone), text: item.role_label }
                            }
                            Text { style: meta_mono(self.theme), text: item.location }
                            Column { show: item.has_verdict, style: neutral_badge(self.theme),
                                Text { style: neutral_badge_text(self.theme), text: item.verdict_label }
                            }
                            Column { style: flex_spacer }
                            Row { style: action_cluster,
                                Button {
                                    style: hairline_btn(self.theme, item.helpful_active) {
                                        hover_background: button_hover_bg(self.theme, item.helpful_active),
                                        press_background: button_press_bg(self.theme, item.helpful_active),
                                    },
                                    click => self.mark_attention_helpful(item.item_index),
                                    Text { style: hairline_btn_text(self.theme, item.helpful_active), "Helpful" }
                                }
                                Button {
                                    style: hairline_btn(self.theme, item.false_positive_active) {
                                        hover_background: button_hover_bg(self.theme, item.false_positive_active),
                                        press_background: button_press_bg(self.theme, item.false_positive_active),
                                    },
                                    click => self.mark_attention_false_positive(item.item_index),
                                    Text { style: hairline_btn_text(self.theme, item.false_positive_active), "False +" }
                                }
                            }
                        }
                        Text { style: body_text(self.theme), text: item.summary }
                    }
                }
            }
            Column { show: !self.review_cards.is_empty(), style: diff_chunk_list,
                items: self.review_card_views() as card key card.id,
                Column { style: surface_card(self.theme),
                    Row { style: card_header(self.theme),
                        Column { style: neutral_badge(self.theme),
                            Text { style: neutral_badge_text(self.theme), text: card.domain_label }
                        }
                        Text { style: card_title(self.theme), text: card.title }
                        Column { style: flex_spacer }
                        Text { style: meta_mono(self.theme), text: card.badge }
                    }
                    Column { style: card_body,
                        Text { show: card.has_summary, style: body_text(self.theme), text: card.summary }
                        Row { show: card.has_metrics, style: chip_strip,
                            items: card.metrics as metric key metric.id,
                            Row { style: metric_pill(self.theme),
                                Text { style: meta_mono(self.theme), text: metric.name }
                                Text { style: meta_mono(self.theme), text: metric.value_delta }
                                Column { style: tone_pill(self.theme, metric.tone),
                                    Text { style: tone_pill_text(self.theme, metric.tone), text: metric.status_label }
                                }
                            }
                        }
                        Column { show: card.has_critiques, style: diff_chunk_list,
                            items: card.critiques as critique key critique.id,
                            Column { style: detail_row(self.theme),
                                Row { style: row_top,
                                    Text { style: card_title(self.theme), text: critique.reviewer }
                                    Column { style: flex_spacer }
                                    Column { style: tone_pill(self.theme, critique.tone),
                                        Text { style: tone_pill_text(self.theme, critique.tone), text: critique.verdict_label }
                                    }
                                }
                                Text { style: body_text(self.theme), text: critique.summary }
                            }
                        }
                    }
                }
            }
            Column { show: self.has_patch() && !self.has_diff_sections(), style: empty_card(self.theme),
                Text { style: card_title(self.theme), "Empty unified diff" }
                Text { style: body_text(self.theme), "This patch carries no textual diff hunks." }
            }
            Column { show: self.has_diff_sections(), style: diff_chunk_list,
                items: self.diff_section_views() as section key section.id,
                Column { style: diff_card(self.theme),
                    Row { style: diff_file_header(self.theme),
                        Text { style: diff_file_path(self.theme), text: section.file_path }
                        Text { style: meta_mono(self.theme), text: section.stats_label }
                    }
                    Column { style: diff_chunk_list,
                        items: section.chunks as chunk key chunk.id,
                        Row { style: diff_chunk_row(self.theme, chunk.kind),
                            Text { style: diff_chunk_gutter(self.theme), text: chunk.line_range }
                            RopeText { style: diff_chunk_text(self.theme, chunk.kind), text: chunk.text }
                        }
                    }
                }
            }
        }
    }
}

impl Controls for PatchStage {}

#[aethereal_ui::events]
impl PatchStage {
    fn apply_patch(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let PatchContent::Loaded(loaded) = &self.content else {
            return Ok(());
        };
        if !self.resolution.is_pending() {
            return Ok(());
        }
        let action = PatchAction::Apply(ApplyPatch {
            patch_id: loaded.patch.patch_id,
            source_branch: loaded.patch.source_branch.clone(),
            target_branch: loaded.patch.target_branch.clone(),
        });
        self.resolution = PatchResolution::Applied;
        self.emit_action(&action, turn)?;
        stage::publish(self, turn)
    }

    fn dismiss_patch(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let PatchContent::Loaded(loaded) = &self.content else {
            return Ok(());
        };
        if !self.resolution.is_pending() {
            return Ok(());
        }
        let action = PatchAction::Dismiss(DismissPatch { patch_id: loaded.patch.patch_id });
        self.resolution = PatchResolution::Dismissed;
        self.emit_action(&action, turn)?;
        stage::publish(self, turn)
    }

    fn open_author_chat(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let PatchContent::Loaded(loaded) = &self.content else {
            return Ok(());
        };
        let action = PatchAction::OpenChat(OpenAgentChat { agent: loaded.patch.author });
        self.emit_action(&action, turn)
    }

    fn mark_attention_helpful(&mut self, turn: &mut Turn<'_, Self>, item_index: u64) -> Result<(), Fault> {
        self.record_attention_verdict(item_index, AttentionVerdict::RealCatch, turn)
    }

    fn mark_attention_false_positive(&mut self, turn: &mut Turn<'_, Self>, item_index: u64) -> Result<(), Fault> {
        self.record_attention_verdict(item_index, AttentionVerdict::Noise, turn)
    }
}

impl PatchStage {
    /// Current screen state, exposed for headless `Screen::inspect` verification.
    #[must_use]
    pub const fn screen(&self) -> &Screen {
        &self.ui
    }

    /// Current human decision state (`Pending`, `Applied`, or `Dismissed`).
    #[must_use]
    pub const fn resolution(&self) -> PatchResolution {
        self.resolution
    }

    /// Active Bloomery workbench theme (`Sumi`, `Obsidian`, `Kuro`, or `Washi`).
    #[must_use]
    pub const fn theme(&self) -> WorkbenchTheme {
        self.theme
    }

    fn emit_action(&self, action: &PatchAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.action_listeners.references().is_empty() {
            turn.to(&self.action_listeners).send(action)?;
        }
        Ok(())
    }

    fn record_attention_verdict(
        &mut self,
        item_index: u64,
        verdict: AttentionVerdict,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let PatchContent::Loaded(loaded) = &self.content else {
            return Ok(());
        };
        let patch_id = loaded.patch.patch_id;
        let Ok(idx) = usize::try_from(item_index) else {
            return Ok(());
        };
        let AttentionSlot::Present(summary) = &mut self.attention else {
            return Ok(());
        };
        let Some(item) = summary.items.get_mut(idx) else {
            return Ok(());
        };
        item.verdict = verdict;
        let action = PatchAction::RecordAttentionVerdict(RecordPatchAttentionVerdict {
            patch_id,
            frame_id: item.frame_id.clone(),
            fingerprint: item.fingerprint.clone(),
            verdict,
        });
        self.emit_action(&action, turn)
    }

    const fn has_patch(&self) -> bool {
        matches!(self.content, PatchContent::Loaded(_))
    }

    const fn can_decide(&self) -> bool {
        self.has_patch() && self.resolution.is_pending()
    }

    fn header_title_text(&self) -> Str {
        match &self.content {
            PatchContent::Empty => Str::from_static("Patch Review"),
            PatchContent::Loaded(loaded) if loaded.patch.summary.is_empty() => text!("{}", loaded.patch.patch_id),
            PatchContent::Loaded(loaded) => loaded.patch.summary.clone(),
        }
    }

    fn resolution_label(&self) -> Str {
        Str::from_static(self.resolution.label())
    }

    const fn resolution_tone(&self) -> SabiTone {
        if !self.has_patch() {
            return SabiTone::Muted;
        }
        self.resolution.tone()
    }

    fn author_badge_text(&self) -> Str {
        match &self.content {
            PatchContent::Empty => Str::empty(),
            PatchContent::Loaded(loaded) => text!("{}", loaded.patch.author),
        }
    }

    fn branch_route_text(&self) -> Str {
        match &self.content {
            PatchContent::Empty => Str::from_static("Waiting for Patch input"),
            PatchContent::Loaded(loaded) => {
                text!("{} -> {}", loaded.patch.source_branch, loaded.patch.target_branch)
            }
        }
    }

    fn apply_button_label(&self) -> Str {
        match &self.content {
            PatchContent::Loaded(loaded) if loaded.patch.target_branch == HeadRef::EngineMain => {
                Str::from_static("Apply to main")
            }
            PatchContent::Loaded(_) => Str::from_static("Apply patch"),
            PatchContent::Empty => Str::from_static("Apply to main"),
        }
    }

    const fn has_diff_stats(&self) -> bool {
        match &self.content {
            PatchContent::Loaded(loaded) => loaded.stats.files > 0,
            PatchContent::Empty => false,
        }
    }

    fn diff_stats_text(&self) -> Str {
        match &self.content {
            PatchContent::Loaded(loaded) => loaded.stats.summary_label(),
            PatchContent::Empty => Str::empty(),
        }
    }

    fn has_build_ids(&self) -> bool {
        match &self.content {
            PatchContent::Loaded(loaded) => !loaded.patch.build_ids.is_empty(),
            PatchContent::Empty => false,
        }
    }

    fn build_ids_text(&self) -> Str {
        match &self.content {
            PatchContent::Loaded(loaded) => {
                let count = loaded.patch.build_ids.len();
                let noun = if count == 1 {
                    "build"
                } else {
                    "builds"
                };
                text!("{count} verified {noun}")
            }
            PatchContent::Empty => Str::empty(),
        }
    }

    fn has_cost_summary(&self) -> bool {
        matches!(&self.cost, CostSlot::Present(summary) if summary.is_present())
    }

    fn has_attention_summary(&self) -> bool {
        matches!(&self.attention, AttentionSlot::Present(_))
    }

    fn has_sabi_evidence(&self) -> bool {
        self.has_cost_summary() || self.has_attention_summary()
    }

    fn has_cost_entries(&self) -> bool {
        matches!(&self.cost, CostSlot::Present(summary) if !summary.entries.is_empty())
    }

    fn has_attention_items(&self) -> bool {
        matches!(&self.attention, AttentionSlot::Present(summary) if summary.has_findings())
    }

    fn cost_badge_text(&self) -> Str {
        match &self.cost {
            CostSlot::Absent => Str::empty(),
            CostSlot::Present(summary) => summary.badge_text(),
        }
    }

    fn cost_tone(&self) -> SabiTone {
        match &self.cost {
            CostSlot::Absent => SabiTone::Muted,
            CostSlot::Present(summary) if summary.budget_breaches > 0 => SabiTone::Danger,
            CostSlot::Present(summary) if summary.super_linear_count > 0 => SabiTone::Warn,
            CostSlot::Present(summary) if summary.proved_closed_count > 0 => SabiTone::Clean,
            CostSlot::Present(_) => SabiTone::Muted,
        }
    }

    fn attention_badge_text(&self) -> Str {
        match &self.attention {
            AttentionSlot::Absent => Str::empty(),
            AttentionSlot::Present(summary) => summary.badge_text(),
        }
    }

    fn attention_tone(&self) -> SabiTone {
        match &self.attention {
            AttentionSlot::Absent => SabiTone::Muted,
            AttentionSlot::Present(summary)
                if summary.open_defects > 0
                    || matches!(
                        summary.phase,
                        TrajectoryPhase::ObjectiveEscalation | TrajectoryPhase::BudgetRegression
                    ) =>
            {
                SabiTone::Danger
            }
            AttentionSlot::Present(summary) if summary.discharged_count > 0 || summary.open_hotspots > 0 => {
                SabiTone::Warn
            }
            AttentionSlot::Present(summary) if summary.phase == TrajectoryPhase::Clean => SabiTone::Clean,
            AttentionSlot::Present(_) => SabiTone::Muted,
        }
    }

    fn has_diff_sections(&self) -> bool {
        match &self.content {
            PatchContent::Loaded(loaded) => !loaded.diff_rope.is_empty(),
            PatchContent::Empty => false,
        }
    }

    fn parsed_diff(&self) -> ParsedDiff {
        match &self.content {
            PatchContent::Loaded(loaded) => parse_unified_diff(&loaded.diff_rope),
            PatchContent::Empty => ParsedDiff::default(),
        }
    }

    fn diff_section_views(&self) -> Vec<DiffSectionView> {
        self.parsed_diff().sections.into_iter().map(section_to_view).collect()
    }

    fn cost_entry_views(&self) -> Vec<CostEntryView> {
        let CostSlot::Present(summary) = &self.cost else {
            return Vec::new();
        };
        summary
            .entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let tier_tone = if entry.super_linear {
                    SabiTone::Warn
                } else if entry.assumes_open {
                    SabiTone::Muted
                } else {
                    SabiTone::Clean
                };
                CostEntryView {
                    id: u64::try_from(index).unwrap_or(0).saturating_add(1),
                    fn_id: entry.fn_id.clone(),
                    bounds: text!(
                        "time {} · space {} · allocs {}",
                        entry.time_bound,
                        entry.space_bound,
                        entry.allocs_bound
                    ),
                    tier_label: Str::from_static(entry.proof_tier.label()),
                    tier_tone,
                }
            })
            .collect()
    }

    fn attention_item_views(&self) -> Vec<AttentionItemView> {
        let AttentionSlot::Present(summary) = &self.attention else {
            return Vec::new();
        };
        summary
            .items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let item_index = u64::try_from(index).unwrap_or(0);
                let verdict_label = match item.verdict {
                    AttentionVerdict::Unrated => Str::empty(),
                    AttentionVerdict::RealCatch => Str::from_static("Helpful"),
                    AttentionVerdict::Noise => Str::from_static("Noise"),
                    AttentionVerdict::TasteOnly => Str::from_static("Taste"),
                    AttentionVerdict::Defer => Str::from_static("Deferred"),
                };
                AttentionItemView {
                    id: item_index.saturating_add(1),
                    item_index,
                    role_label: Str::from_static(item.role.label()),
                    role_tone: if item.objective_score >= 70 {
                        SabiTone::Danger
                    } else {
                        SabiTone::Warn
                    },
                    location: item.location.clone(),
                    summary: item.summary.clone(),
                    has_verdict: !verdict_label.is_empty(),
                    verdict_label,
                    helpful_active: item.verdict == AttentionVerdict::RealCatch,
                    false_positive_active: item.verdict == AttentionVerdict::Noise,
                }
            })
            .collect()
    }

    fn review_card_views(&self) -> Vec<ReviewCardView> {
        self.review_cards
            .iter()
            .enumerate()
            .map(|(index, card)| {
                let metrics: Vec<ReviewMetricView> = card
                    .metrics
                    .iter()
                    .enumerate()
                    .map(|(m_idx, metric)| {
                        let status = metric.status();
                        ReviewMetricView {
                            id: u64::try_from(m_idx).unwrap_or(0).saturating_add(1),
                            name: metric.name.clone(),
                            value_delta: metric.format_value_and_delta(),
                            status_label: Str::from_static(status.label()),
                            tone: metric_tone(status),
                        }
                    })
                    .collect();
                let critiques: Vec<ReviewCritiqueView> = card
                    .critiques
                    .iter()
                    .enumerate()
                    .map(|(c_idx, critique)| ReviewCritiqueView {
                        id: u64::try_from(c_idx).unwrap_or(0).saturating_add(1),
                        reviewer: critique.reviewer_role.clone(),
                        verdict_label: Str::from_static(critique.verdict.label()),
                        tone: critique_tone(critique.verdict),
                        summary: critique.summary.clone(),
                    })
                    .collect();
                ReviewCardView {
                    id: u64::try_from(index).unwrap_or(0).saturating_add(1),
                    domain_label: Str::from_static(card.domain.label()),
                    title: card.title.clone(),
                    badge: card.badge_text(),
                    summary: card.summary.clone(),
                    has_summary: !card.summary.is_empty(),
                    has_metrics: !metrics.is_empty(),
                    metrics,
                    has_critiques: !critiques.is_empty(),
                    critiques,
                }
            })
            .collect()
    }

    fn hydrate_patch(&mut self, load: LoadPatch) {
        let mut diff_rope = Rope::new();
        if !load.diff_text.is_empty() {
            diff_rope.push(load.diff_text);
            diff_rope.freeze();
        }
        let parsed = parse_unified_diff(&diff_rope);
        self.content =
            PatchContent::Loaded(Box::new(LoadedPatch { patch: load.patch, diff_rope, stats: parsed.stats }));
        self.resolution = PatchResolution::Pending;
        self.cost = match load.cost {
            Some(summary) => CostSlot::Present(summary),
            None => CostSlot::Absent,
        };
        self.attention = match load.attention {
            Some(summary) => AttentionSlot::Present(summary),
            None => AttentionSlot::Absent,
        };
        self.review_cards = load.review_cards;
        self.load_error = Str::empty();
    }
}

fn section_to_view(section: DiffSection) -> DiffSectionView {
    let chunks = section
        .chunks
        .into_iter()
        .map(|chunk| DiffChunkView { id: chunk.id, kind: chunk.kind, line_range: chunk.line_range, text: chunk.text })
        .collect();
    DiffSectionView {
        id: section.id,
        file_path: section.file_path,
        stats_label: text!("+{} -{}", section.added, section.removed),
        chunks,
    }
}

const fn metric_tone(status: MetricStatus) -> SabiTone {
    match status {
        MetricStatus::Pass => SabiTone::Clean,
        MetricStatus::Neutral => SabiTone::Muted,
        MetricStatus::Warn => SabiTone::Warn,
        MetricStatus::Regressed => SabiTone::Danger,
    }
}

const fn critique_tone(verdict: CritiqueVerdict) -> SabiTone {
    match verdict {
        CritiqueVerdict::Approve => SabiTone::Clean,
        CritiqueVerdict::NeedsWork => SabiTone::Warn,
        CritiqueVerdict::Block => SabiTone::Danger,
        CritiqueVerdict::Analysis => SabiTone::Muted,
    }
}

#[aethereal_bloomery_stage::stage(label = "Patch", input = Patch, bundle = false)]
#[actor(parent = Anywhere, key = u64, with(aethereal_ui::screen), depends(Files, Reactors))]
impl PatchStage {
    fn begin(config: PinConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let ui = Screen::begin(Target::of::<Interface>(config.frame), config.viewport, turn)?;
        let stage_actor = Self {
            ui,
            action_listeners: Subscribers::new(),
            theme: WorkbenchTheme::Sumi,
            last_dark_theme: WorkbenchTheme::Sumi,
            content: PatchContent::Empty,
            resolution: PatchResolution::Pending,
            cost: CostSlot::Absent,
            attention: AttentionSlot::Absent,
            review_cards: Vec::new(),
            load_error: Str::empty(),
            active: true,
            generation: 0,
            rect: RectSlot::Unset,
            review_watch: Ephemeral::default(),
        };
        stage::begin(&stage_actor, turn)?;
        stage::begin_viewer(config.name, turn)?;
        Ok(stage_actor)
    }

    /// Subscribes a listener actor to typed [`PatchAction`] events emitted by header buttons.
    #[tell]
    fn subscribe_actions(
        &mut self,
        _: SubscribePatchActions,
        turn: &mut Turn<'_, Self, Speaks<PatchActionHearing>>,
    ) -> Result<(), Fault> {
        let _ = self.action_listeners.subscribe(turn, *turn.from());
        Ok(())
    }

    #[ended]
    fn on_listener_ended(&mut self, ended: Ended) {
        let _ = self.action_listeners.ended(&ended);
    }

    /// Loads a typed [`Patch`], unified diff, and optional Sabi/review evidence into this stage.
    #[tell]
    fn load_patch(&mut self, load: LoadPatch, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.hydrate_patch(load);
        stage::publish(self, turn)
    }

    /// Binds `Watched<ReviewView>` directly to `ReviewQuery::Patch(patch_id)` on `Reactors`.
    #[tell]
    fn watch_patch(&mut self, watch: WatchPatch, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let _ = self.review_watch.watch(ReviewQuery::Patch(watch.patch_id), turn, PatchReviewWatch)?;
        Ok(())
    }

    #[tell]
    fn on_review_updated(&mut self, updated: ViewUpdated, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.review_watch.on_updated(&updated, turn) {
            return self.apply_review_watch(turn);
        }
        Ok(())
    }

    #[answer]
    fn on_review_watched(
        &mut self,
        (answered, PatchReviewWatch(ticket)): (Answered<ViewWatched>, PatchReviewWatch),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.review_watch.on_watched(ticket, answered, turn)? {
            let needs_wait = matches!(self.review_watch.state(), WatchState::NotDeployed | WatchState::Faulted);
            if needs_wait {
                if let Some(ReviewQuery::Patch(patch_id)) = self.review_watch.query() {
                    let patch_id = *patch_id;
                    let _ = turn
                        .to(path::<Reactors>(()))
                        .ask(&AwaitView { view: ReviewView::NAME }, &PatchAwaitReview { patch_id });
                    return Ok(());
                }
            }
            return self.apply_review_watch(turn);
        }
        Ok(())
    }

    #[answer]
    fn on_review_available(
        &mut self,
        (answered, ctx): (Answered<ViewAvailable>, PatchAwaitReview),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if matches!(answered, Answered::Yes(ViewAvailable::Ready)) {
            let _ = self.review_watch.watch(ReviewQuery::Patch(ctx.patch_id), turn, PatchReviewWatch);
        }
        Ok(())
    }

    /// Switches this stage to any of the four Bloomery Studio [`WorkbenchTheme`] palettes.
    #[tell]
    fn set_stage_theme(&mut self, set: SetStageTheme, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.theme = set.theme;
        if set.theme.is_dark() {
            self.last_dark_theme = set.theme;
        }
        Ok(())
    }

    /// Applies the studio UI scale multiplier to this stage's [`Screen`].
    #[tell]
    fn set_stage_ui_scale(&mut self, set: SetStageUiScale, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.ui.set_ui_scale(set.scale);
        Ok(())
    }

    #[answer]
    fn on_patch_file_read(
        &mut self,
        (answered, ctx): (Answered<FileRead>, PatchReadCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx.generation != self.generation {
            return Ok(());
        }
        match answered {
            Answered::Yes(FileRead::Read { bytes }) => {
                let raw = turn.read(&bytes);
                match unframe_kind::<Patch>(raw) {
                    Ok(payload) => match from_bytes::<Patch>(payload, &mut Budget::new(1 << 20)) {
                        Ok(patch) => {
                            self.hydrate_patch(LoadPatch {
                                patch,
                                diff_text: Str::empty(),
                                cost: None,
                                attention: None,
                                review_cards: Vec::new(),
                            });
                            stage::publish(self, turn)?;
                        }
                        Err(err) => {
                            self.load_error = text!("Invalid Patch payload: {err:?}");
                        }
                    },
                    Err(err) => {
                        self.load_error = text!("Invalid Patch frame: {err:?}");
                    }
                }
            }
            Answered::Yes(FileRead::Missing | FileRead::Unavailable | FileRead::Failed) => {
                self.load_error = Str::from_static("Failed to read Patch file.");
            }
            Answered::No(why) => {
                self.load_error = text!("Files did not answer Patch read: {why:?}");
            }
        }
        Ok(())
    }

    #[stage]
    fn title(&self) -> Str {
        self.header_title_text()
    }

    #[stage]
    fn summary(&self) -> Str {
        match &self.content {
            PatchContent::Empty => Str::from_static("Patch"),
            PatchContent::Loaded(loaded) => text!("{} · {}", loaded.patch.patch_id, self.resolution.label()),
        }
    }

    #[stage]
    fn active(&self) -> bool {
        self.active
    }

    #[stage]
    fn on_active(&mut self, active: bool) {
        self.active = active;
    }

    #[stage]
    fn on_theme(&mut self, dark: bool) {
        if dark {
            if !self.theme.is_dark() {
                self.theme = self.last_dark_theme;
            }
        } else {
            if self.theme.is_dark() {
                self.last_dark_theme = self.theme;
            }
            self.theme = WorkbenchTheme::Washi;
        }
    }

    #[stage]
    fn on_rect(&mut self, rect: Option<StageRect>) {
        self.rect = match rect {
            Some(value) => RectSlot::Set(value),
            None => RectSlot::Unset,
        };
    }

    #[stage]
    fn on_viewer_active(&mut self, active: bool, _turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.active = active;
        Ok(())
    }

    #[stage]
    fn on_open(&mut self, open: OpenTarget, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.generation = self.generation.saturating_add(1);
        self.load_error = Str::empty();
        if open.kind != ViewerTargetKind::File {
            self.load_error = Str::from_static("Patch stage expects a framed Patch file.");
            return Ok(());
        }
        let read = ReadFile { mount: open.mount, path: open.path };
        turn.to(path::<Files>(())).ask(&read, &PatchReadCtx { generation: self.generation })?;
        Ok(())
    }
}

impl PatchStage {
    fn apply_review_watch(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let WatchState::Ready { value: ReviewAnswer::Patch(lookup), .. } = self.review_watch.state() else {
            return Ok(());
        };
        match lookup {
            ReviewPatchLookup::Found(detail) => {
                let load = load_patch_from_review_detail(detail);
                self.hydrate_patch(load);
                stage::publish(self, turn)
            }
            ReviewPatchLookup::Missing => Ok(()),
        }
    }
}

fn load_patch_from_review_detail(detail: &ReviewPatchDetail) -> LoadPatch {
    let author = match &detail.summary.branch {
        HeadRef::DeskAgent(agent) => *agent,
        _ => AgentId::new(1),
    };
    let diff_text = if detail.diff_lines.is_empty() {
        Str::empty()
    } else {
        let mut buf = String::new();
        for (index, line) in detail.diff_lines.iter().enumerate() {
            if index > 0 {
                buf.push('\n');
            }
            buf.push_str(line.as_str());
        }
        Str::from_owned(buf)
    };
    let summary = if detail.summary.summary.is_empty() {
        detail.summary.title.clone()
    } else {
        detail.summary.summary.clone()
    };
    let patch = Patch {
        patch_id: PatchId::new(detail.summary.id),
        author,
        source_branch: detail.summary.branch.clone(),
        target_branch: HeadRef::EngineMain,
        summary,
        diff_blob: patch_diff_blob_for_id(detail.summary.id),
        build_ids: Vec::new(),
        review_card: PatchReviewCard::Absent,
        sabi_evidence: Vec::new(),
        preview_wasm: PatchPreviewWasm::Absent,
    };
    let cost = detail.summary.cost.is_present().then(|| detail.summary.cost.clone());
    let attention = (detail.summary.attention.has_findings() || detail.summary.attention.has_overrides())
        .then(|| detail.summary.attention.clone());
    LoadPatch { patch, diff_text, cost, attention, review_cards: detail.summary.review_cards.clone() }
}
