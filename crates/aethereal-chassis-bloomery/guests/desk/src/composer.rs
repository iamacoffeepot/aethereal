//! Chat thread view-model, prompt composer, markdown preview, attachment chips, and queued turns for [`Desk`].

use crate::code::{
    code_display_lines, code_line_count, format_code_stats, has_oversized_code, is_oversized_code, language_pill_label,
    pack_code_block_key,
};
use crate::desk_state::{
    ActiveAgent, ComposerDraft, ComposerDraftKey, MarkupBufferKey, MarkupHistoryEntry, MarkupSurfaceKey,
    MarkupUndoEntry, StageMarkup,
};
use crate::items::{
    AttachmentChipItem, CHIP_PAYLOAD_MASK, ChatItem, ChatPatchChipItem, ChatSegmentItem, PIN_CHIP_TAG, QueuedMessage,
    QueuedMessageItem, REC_CHIP_TAG, STROKE_CHIP_TAG, StageLens, ThinkingDot, clamp_chip_label, format_exact_utc,
    format_time_ago, pin_chip_preview, recording_chip_preview, strip_one_token_from_draft, strip_token_from_draft,
    stroke_chip_preview, tool_call_items,
};
use crate::tool_group::PillTone;
use crate::{ComposerNode, CopiedCodeBlock, Desk, DeskNode};
use aethereal_actor::{Fault, Tick, Turn};
use aethereal_bloomery_desk_ui::canvas::{self, ToolMode};
use aethereal_bloomery_desk_ui::styles;
use aethereal_bloomery_desk_ui::thinking;
use aethereal_bloomery_desk_ui::thread::{ChatMessage, ChatRole, MessageSource};
use aethereal_bloomery_stage::{ProjectId, ProjectRosterState, StageBusCommand, StageId};
use aethereal_bloomery_views::{DeskRequested, PinTarget, Stroke, format_attachment_badge, format_markup_prompt};
use aethereal_data::{Str, text};
use aethereal_lattice::icons::Icon;
use aethereal_render::text::Colour;
use aethereal_ui::markdown::{Blocks, Body, Document, Prose};
use aethereal_ui::prelude::*;
use core::fmt::Write as _;
use core::mem;

impl Desk {
    #[must_use]
    pub fn effort_menu_open(&self) -> bool {
        self.ui.popup_open(&DeskNode::composer(ComposerNode::EffortBtn).path())
    }

    #[must_use]
    pub fn show_inline_undo_btn(&self) -> bool {
        self.can_undo_stroke()
    }

    #[must_use]
    pub fn show_inline_clear_btn(&self) -> bool {
        self.has_attachments()
    }

    #[must_use]
    pub fn show_composer_step_buttons(&self) -> bool {
        !self.paint_open() || self.sidebar_width_pixels() >= 460.0
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub const fn show_void_hero(&self) -> bool {
        false
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub const fn show_void_floating_chrome(&self) -> bool {
        false
    }

    #[must_use]
    pub fn queued_send_tooltip(&self) -> &'static str {
        if self.is_waiting() {
            "Interrupt active turn and send now"
        } else {
            "Send queued message now"
        }
    }

    #[must_use]
    pub fn prompt_placeholder(&self) -> Str {
        if self.active_agent.is_none() || self.active_agent.is_draft() {
            return Str::from_static("What should this agent do?");
        }
        if let Some(agent) = self.active_agent_summary() {
            let clean = sanitize_placeholder_title(agent.title.as_str());
            return text!("Message {clean}…");
        }
        Str::from_static("What should this agent do?")
    }

    /// Saves the current tab's unsent composer state under its active typed key and restores `next_key`'s draft.
    pub fn switch_composer_draft(&mut self, next_key: ComposerDraftKey) {
        let prev_key = self.drawer_cache.composer_draft_key;
        if prev_key == next_key {
            return;
        }
        self.stash_composer_draft_for(prev_key);
        self.drawer_cache.composer_draft_key = next_key;
        self.restore_composer_draft_for(next_key);
    }

    /// Active typed surface key for per-`(agent, stage_surface)` markup isolation.
    #[must_use]
    pub fn active_markup_surface_key(&self) -> MarkupSurfaceKey {
        match self.active_lens {
            StageLens::StageTab(tab_id) => MarkupSurfaceKey::StageTab(tab_id),
            StageLens::File => self.active_open_file_tab().map_or_else(
                || MarkupSurfaceKey::ProjectApp(self.active_stage_id()),
                |tab| MarkupSurfaceKey::FileTab(tab.id),
            ),
            _ => MarkupSurfaceKey::ProjectApp(self.active_stage_id()),
        }
    }

    /// Active typed `(agent, stage_surface)` key for viewport strokes, pins, and recordings.
    #[must_use]
    pub fn active_markup_buffer_key(&self) -> MarkupBufferKey {
        MarkupBufferKey { agent: self.active_agent, surface: self.active_markup_surface_key() }
    }

    /// Switches the active markup buffer strictly per `(agent, stage_surface)` so marks drawn on one stage never bleed
    /// onto another stage (for example Sandbox marks onto Pong).
    pub fn sync_active_markup_buffer(&mut self) {
        let next_key = self.active_markup_buffer_key();
        let prev_key = self.drawer_cache.markup_buffer_key;
        if prev_key == next_key {
            return;
        }
        let stashed = StageMarkup {
            strokes: mem::take(&mut self.strokes),
            undone_strokes: mem::take(&mut self.undone_strokes),
            pins: mem::take(&mut self.pins),
            recordings: mem::take(&mut self.recordings),
            history: mem::take(&mut self.drawer_cache.markup_history),
            undone: mem::take(&mut self.drawer_cache.markup_undone),
        };
        if stashed.is_empty() {
            self.drawer_cache.markup_buffers.retain(|(k, _)| *k != prev_key);
        } else if let Some((_, slot)) = self.drawer_cache.markup_buffers.iter_mut().find(|(k, _)| *k == prev_key) {
            *slot = stashed;
        } else {
            self.drawer_cache.markup_buffers.push((prev_key, stashed));
        }

        self.drawer_cache.markup_buffer_key = next_key;
        let restored = if let Some(pos) = self.drawer_cache.markup_buffers.iter().position(|(k, _)| *k == next_key) {
            self.drawer_cache.markup_buffers.swap_remove(pos).1
        } else {
            StageMarkup::default()
        };
        self.strokes = restored.strokes;
        self.undone_strokes = restored.undone_strokes;
        self.pins = restored.pins;
        self.recordings = restored.recordings;
        self.drawer_cache.markup_history = restored.history;
        self.drawer_cache.markup_undone = restored.undone;
        self.pen_preview.clear();
        self.tool = ToolMode::None;
        self.xray_leave();
    }

    /// Captures unsent prompt text and `MD` preview toggle for `key` (viewport markup is isolated per `(agent, stage)`).
    pub fn stash_composer_draft_for(&mut self, key: ComposerDraftKey) {
        let draft = ComposerDraft {
            text: Str::copy_str(self.state.draft()),
            strokes: Vec::new(),
            undone_strokes: Vec::new(),
            pins: Vec::new(),
            recordings: Vec::new(),
            md_preview: !self.markdown_raw,
        };
        if draft.is_empty() {
            self.drawer_cache.composer_drafts.retain(|(existing, _)| *existing != key);
        } else if let Some((_, slot)) =
            self.drawer_cache.composer_drafts.iter_mut().find(|(existing, _)| *existing == key)
        {
            *slot = draft;
        } else {
            self.drawer_cache.composer_drafts.push((key, draft));
        }
    }

    /// Loads any stashed unsent composer state for `key` and synchronizes the per-`(agent, stage)` markup buffer.
    pub fn restore_composer_draft_for(&mut self, key: ComposerDraftKey) {
        let restored =
            if let Some(pos) = self.drawer_cache.composer_drafts.iter().position(|(existing, _)| *existing == key) {
                self.drawer_cache.composer_drafts.swap_remove(pos).1
            } else {
                ComposerDraft::default()
            };
        self.state.type_line(String::from(restored.text.as_str()));
        self.sync_active_markup_buffer();
        self.markdown_raw = !restored.md_preview;
        self.draft_doc = if self.markdown_raw {
            Document::default()
        } else {
            Document::new(self.state.draft())
        };
    }

    /// Rebinds a stashed or active draft key when a `Draft` tab promotes to a live `Agent`.
    pub fn rebind_composer_draft(&mut self, from: ComposerDraftKey, to: ComposerDraftKey) {
        if self.drawer_cache.composer_draft_key == from {
            self.drawer_cache.composer_draft_key = to;
        }
        for (existing, _) in &mut self.drawer_cache.composer_drafts {
            if *existing == from {
                *existing = to;
            }
        }
        if self.drawer_cache.markup_buffer_key.agent == from.agent {
            self.drawer_cache.markup_buffer_key.agent = to.agent;
        }
        for (existing, _) in &mut self.drawer_cache.markup_buffers {
            if existing.agent == from.agent {
                existing.agent = to.agent;
            }
        }
    }

    /// Drops any stashed unsent composer draft belonging to a closed draft tab.
    pub fn discard_composer_draft(&mut self, agent: ActiveAgent) {
        self.drawer_cache.composer_drafts.retain(|(key, _)| key.agent != agent);
        self.drawer_cache.markup_buffers.retain(|(key, _)| key.agent != agent);
    }

    /// Returns the user's outbound prompt text directly without injecting project-folder or stage-driven instructions.
    /// Projects are strictly UI organization; agent system prompts come strictly from each agent's own archetype card.
    #[must_use]
    pub fn outbound_request_text(&self, prompt: &Str) -> Str {
        prompt.clone()
    }

    #[must_use]
    pub fn show_docked_empty_state(&self) -> bool {
        self.thread.is_empty()
    }

    #[must_use]
    pub fn card_width(&self) -> f32 {
        self.sidebar_width_pixels()
    }

    #[must_use]
    pub fn void_chat_max_height(&self) -> f32 {
        (self.viewport_height_pixels() * 0.50).clamp(180.0, 440.0)
    }

    #[must_use]
    pub fn ready_to_send(&self) -> bool {
        self.state.has_draft() || self.has_attachments()
    }

    #[must_use]
    pub fn show_stop_button(&self) -> bool {
        self.is_active_chat_running()
    }

    #[must_use]
    pub const fn show_send_icon(&self) -> bool {
        true
    }

    #[must_use]
    pub fn submit_tooltip(&self) -> &'static str {
        if self.is_active_chat_running() && !self.ready_to_send() {
            "Stop active agent turn (Enter)"
        } else if self.is_waiting() {
            "Queue message for next turn (Enter)"
        } else {
            "Send with attached markup (Enter)"
        }
    }

    /// Button label for the inline Chat `Preview` CTA on a queued patch card.
    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub const fn queued_patch_preview_label(&self, previewing: bool) -> &'static str {
        if previewing {
            "Previewing"
        } else {
            "Preview"
        }
    }

    /// Ready patch associated with the active chat tab (preferring the active agent's branch, else active stage).
    #[must_use]
    pub fn active_chat_ready_patch(&self) -> Option<(u64, bool)> {
        if let Some(patch_id) = self.active_agent_open_patch_id() {
            if let Some(patch) = self.stage_hub.patches.iter().find(|patch| patch.id == patch_id) {
                return Some((patch.id, patch.previewing));
            }
        }
        let stage = self.active_stage_id();
        self.stage_hub.patches.iter().rev().find(|patch| patch.stage == stage).map(|patch| (patch.id, patch.previewing))
    }

    #[must_use]
    pub fn has_queued_messages(&self) -> bool {
        !self.queued_messages.is_empty()
    }

    #[must_use]
    pub fn queued_message_items(&self) -> Vec<QueuedMessageItem> {
        self.queued_messages
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let body = if item.attachments.is_empty() {
                    item.text.clone()
                } else {
                    text!("{} ({})", item.text, item.attachments)
                };
                QueuedMessageItem { id: item.id, ordinal: text!("{}.", index + 1), body }
            })
            .collect()
    }

    #[must_use]
    pub fn has_attachments(&self) -> bool {
        !self.strokes.is_empty() || !self.pins.is_empty() || !self.recordings.is_empty()
    }

    #[must_use]
    pub fn show_markup_chips_divider(&self) -> bool {
        self.has_attachments()
    }

    #[must_use]
    pub fn can_undo_stroke(&self) -> bool {
        !self.strokes.is_empty() || !self.pins.is_empty()
    }

    #[must_use]
    pub fn attachment_chips(&self) -> Vec<AttachmentChipItem> {
        let mut chips = Vec::with_capacity(self.pins.len() + self.strokes.len() + self.recordings.len());
        for held in &self.pins {
            let (title, detail) = pin_chip_preview(held);
            let icon = match &held.pin.target {
                PinTarget::Element(_) | PinTarget::Backdrop => Icon::Inspect,
                PinTarget::Spot => Icon::Pin,
            };
            let summary = held.pin.label.as_str().trim_matches(':');
            chips.push(AttachmentChipItem {
                id: PIN_CHIP_TAG | u64::from(held.pin.id),
                icon,
                show_icon: true,
                has_dot: false,
                dot_colour: Colour::CLEAR,
                label: clamp_chip_label(summary, 20),
                title,
                detail,
            });
        }
        for (index, stroke) in self.strokes.iter().enumerate() {
            let (kind, icon, ink) = match stroke {
                Stroke::Pen { ink, .. } => ("Pen", Icon::Pen, *ink),
                Stroke::Arrow { ink, .. } => ("Arrow", Icon::Arrow, *ink),
                Stroke::Box { ink, .. } => ("Box", Icon::Box, *ink),
            };
            let dot_colour = canvas::INKS[usize::from(ink).min(canvas::INKS.len() - 1)];
            let (title, detail) = stroke_chip_preview(index, stroke);
            chips.push(AttachmentChipItem {
                id: STROKE_CHIP_TAG | (index as u64),
                icon,
                show_icon: true,
                has_dot: true,
                dot_colour,
                label: text!("{kind} {}", index + 1),
                title,
                detail,
            });
        }
        for seq in &self.recordings {
            let (title, detail) = recording_chip_preview(seq);
            chips.push(AttachmentChipItem {
                id: REC_CHIP_TAG | (seq.id & CHIP_PAYLOAD_MASK),
                icon: Icon::Inspect,
                show_icon: false,
                has_dot: true,
                dot_colour: styles::HANKO_VERMILION,
                label: text!("Rec {}f", seq.frames.len()),
                title,
                detail,
            });
        }
        chips
    }

    #[must_use]
    pub fn paint_open(&self) -> bool {
        self.tool.is_paint()
    }

    #[must_use]
    pub fn is_pen(&self) -> bool {
        self.tool == ToolMode::Pen
    }

    #[must_use]
    pub fn is_arrow(&self) -> bool {
        self.tool == ToolMode::Arrow
    }

    #[must_use]
    pub fn is_box(&self) -> bool {
        self.tool == ToolMode::Box
    }

    #[must_use]
    pub fn is_pick(&self) -> bool {
        self.tool == ToolMode::Pick
    }

    /// Active tool taking momentary Hold-`Alt` inspection into account (including over open popovers).
    #[must_use]
    pub fn effective_tool(&self) -> ToolMode {
        if self.ui.held().alt {
            ToolMode::Inspect
        } else {
            self.tool
        }
    }

    #[must_use]
    pub fn is_inspect(&self) -> bool {
        self.effective_tool() == ToolMode::Inspect
    }

    #[must_use]
    pub fn ink_is_0(&self) -> bool {
        self.ink == 0
    }

    #[must_use]
    pub fn ink_is_1(&self) -> bool {
        self.ink == 1
    }

    #[must_use]
    pub fn ink_is_2(&self) -> bool {
        self.ink == 2
    }

    #[must_use]
    pub fn ink_is_3(&self) -> bool {
        self.ink == 3
    }

    #[must_use]
    pub fn msg_swirl(&self, active: bool) -> f32 {
        if active {
            self.sakura_swirl()
        } else {
            0.0
        }
    }

    /// Synchronizes the cached incremental Markdown [`Document`] when the composer's rendered preview is active.
    pub fn sync_draft_doc(&mut self) {
        if !self.markdown_raw {
            self.draft_doc.set(self.state.draft());
        }
    }

    /// Whether the thinking row shows: a request is worked on and nothing has come back for it yet.
    #[must_use]
    pub fn shows_thinking(&self) -> bool {
        self.state.waits() && self.thread.awaits_reply()
    }

    /// The thinking row's pulsing dots.
    #[must_use]
    pub fn thinking_dots(&self) -> Vec<ThinkingDot> {
        (0..thinking::DOTS)
            .map(|place| {
                let colour =
                    Colour { alpha: thinking::strength(place, self.animation_nanos()), ..styles::THINKING_DOT };

                ThinkingDot { place, colour }
            })
            .collect()
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub fn fold_chevron(&self, open: bool) -> SvgSource {
        let chevron = if open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        };
        chevron.source()
    }

    #[must_use]
    pub fn chat_items(&self) -> Vec<ChatItem> {
        if self.thread.is_empty() || !self.chat_open {
            return Vec::new();
        }
        let reply = self.thread.reply().map(|msg| msg.id);
        let ready_patch = self.active_chat_ready_patch();
        let mut items: Vec<ChatItem> = self.thread.messages().iter().map(|msg| self.chat_item(msg, reply)).collect();
        if let Some((patch_id, previewing)) = ready_patch {
            if let Some(item) = items.iter_mut().rev().find(|item| is_queued_patch_tools_item(item)) {
                item.queued_patch_id = patch_id;
                item.has_queued_patch = true;
                item.queued_patch_previewing = previewing;
            }
        }
        items
    }

    /// Whether the oversized code block `(message_id, block_index)` is currently expanded in chat.
    #[must_use]
    pub fn is_code_block_expanded(&self, message_id: u64, block_index: u32) -> bool {
        self.drawer_cache.expanded_code_blocks.contains(&(message_id, block_index))
    }

    /// Whether the oversized code block `(message_id, block_index)` was most recently copied to the clipboard.
    #[must_use]
    pub fn is_code_block_copied(&self, message_id: u64, block_index: u32) -> bool {
        self.drawer_cache.copied_code_block == CopiedCodeBlock::Block { message_id, block_index }
    }

    /// Looks up the verbatim code string of block `block_index` inside chat message `message_id`.
    #[must_use]
    pub fn code_block_source(&self, message_id: u64, block_index: u32) -> Option<Str> {
        let msg = self.thread.messages().iter().find(|msg| msg.id == message_id)?;
        let blocks = msg.text.blocks();
        let block = blocks.iter().find(|block| block.index == block_index)?;
        match &*block.body {
            Body::Code { code, .. } => Some(code.clone()),
            _ => None,
        }
    }

    /// Projects `blocks` into interleaved Markdown prose blocks and collapsible oversized code-card segments.
    fn chat_code_segments(&self, message_id: u64, blocks: &Blocks) -> Vec<ChatSegmentItem> {
        blocks
            .iter()
            .map(|block| {
                let key = u64::from(block.index);
                if let Body::Code { language, code, .. } = &*block.body {
                    if is_oversized_code(code.as_str()) {
                        let expanded = self.is_code_block_expanded(message_id, block.index);
                        let copied = self.is_code_block_copied(message_id, block.index);
                        let lines = code_line_count(code.as_str());
                        let toggle_label = if expanded {
                            Str::from_static("Collapse")
                        } else {
                            Str::from_static("Expand")
                        };
                        let copy_label = if copied {
                            Str::from_static("Copied")
                        } else {
                            Str::from_static("Copy")
                        };
                        let code_lines = if expanded {
                            code_display_lines(code)
                        } else {
                            Vec::new()
                        };
                        return ChatSegmentItem {
                            key,
                            prose_block: None,
                            is_code: true,
                            code_key: pack_code_block_key(message_id, block.index),
                            language_label: language_pill_label(language.as_str()),
                            stats_label: format_code_stats(lines, code.len()),
                            expanded,
                            toggle_label,
                            copy_label,
                            code_lines,
                        };
                    }
                }
                ChatSegmentItem {
                    key,
                    prose_block: Some(block.clone()),
                    is_code: false,
                    code_key: 0,
                    language_label: Str::empty(),
                    stats_label: Str::empty(),
                    expanded: false,
                    toggle_label: Str::empty(),
                    copy_label: Str::empty(),
                    code_lines: Vec::new(),
                }
            })
            .collect()
    }

    #[must_use]
    pub fn chat_item(&self, msg: &ChatMessage, reply: Option<u64>) -> ChatItem {
        let is_user = msg.role == ChatRole::User;
        let is_partner = msg.role == ChatRole::Partner;
        let is_prose = is_user || is_partner;
        let swirling = is_partner && self.state.waits() && Some(msg.id) == reply;
        let blocks = msg.text.blocks();
        let oversized = is_prose && has_oversized_code(&blocks);
        let segments = if oversized {
            self.chat_code_segments(msg.id, &blocks)
        } else {
            Vec::new()
        };
        let (tools_open, tools_title, tools_tone, tools_outcome, tools_outcome_tone, tools_pills, calls) = match &msg
            .role
        {
            ChatRole::Tools(group) => {
                let expanded = group.is_expanded();
                let summary = group.activity_summary(self.now_nanos);
                let calls = if expanded {
                    tool_call_items(group)
                } else {
                    Vec::new()
                };
                (expanded, summary.headline, summary.tone, summary.outcome, summary.outcome_tone, summary.pills, calls)
            }
            ChatRole::User | ChatRole::Partner | ChatRole::Note => {
                (false, Str::empty(), PillTone::Neutral, Str::empty(), PillTone::Neutral, Vec::new(), Vec::new())
            }
        };
        let tools_has_outcome = !tools_outcome.is_empty();
        let (has_source_header, source_is_trigger, source_label) = match &msg.source {
            MessageSource::Direct => (false, false, Str::empty()),
            MessageSource::PeerAgent { sender } => (true, false, text!("from {}", sender.as_str())),
            MessageSource::SubscribedTrigger { event } => (true, true, text!("on {}", event.as_str())),
        };
        let patch_chips: Vec<ChatPatchChipItem> =
            msg.patch_refs.iter().map(|r| ChatPatchChipItem { patch_id: r.patch_id, label: r.label.clone() }).collect();
        let has_patch_chips = !patch_chips.is_empty();

        ChatItem {
            id: msg.id,
            is_user,
            is_partner,
            swirling,
            blocks,
            has_oversized_code: oversized,
            segments,
            text: msg.text.rope(),
            attachments: msg.attachments.clone(),
            has_attachments: !msg.attachments.is_empty(),
            time_ago: format_time_ago(msg.sent_wall_secs, self.wall_now_secs),
            exact_time: format_exact_utc(msg.sent_wall_secs),
            is_prose,
            is_tools: matches!(msg.role, ChatRole::Tools(_)),
            is_note: msg.role == ChatRole::Note,
            tools_open,
            tools_title,
            tools_tone,
            tools_outcome,
            tools_has_outcome,
            tools_outcome_tone,
            tools_pills,
            calls,
            queued_patch_id: 0,
            has_queued_patch: false,
            queued_patch_previewing: false,
            has_source_header,
            source_is_trigger,
            source_label,
            patch_chips,
            has_patch_chips,
        }
    }

    #[must_use]
    pub fn is_markdown_raw(&self) -> bool {
        self.markdown_raw
    }

    #[must_use]
    pub fn is_markdown_rendered(&self) -> bool {
        !self.markdown_raw
    }

    #[must_use]
    pub fn draft_blocks(&self) -> Blocks {
        self.draft_doc.blocks()
    }

    #[must_use]
    pub fn prose_style(&self) -> Prose {
        styles::bloom_prose(self.theme)
    }

    /// Pops the most recent viewport mark (stroke OR pin) in true chronological LIFO order.
    pub fn undo_stroke(&mut self) {
        if self.pen_preview.finish().is_some() {
            return;
        }
        while let Some(entry) = self.drawer_cache.markup_history.pop() {
            match entry {
                MarkupHistoryEntry::Stroke => {
                    if let Some(last) = self.strokes.pop() {
                        self.undone_strokes.push(last.clone());
                        self.drawer_cache.markup_undone.push(MarkupUndoEntry::Stroke(last));
                        return;
                    }
                }
                MarkupHistoryEntry::Pin(pin_id) => {
                    if let Some(pos) = self.pins.iter().position(|held| held.pin.id == pin_id) {
                        let removed = self.pins.remove(pos);
                        let still_has_label = self.pins.iter().any(|held| held.pin.label == removed.pin.label);
                        let cleaned = if still_has_label {
                            strip_one_token_from_draft(self.state.draft(), removed.pin.label.as_str())
                        } else {
                            strip_token_from_draft(self.state.draft(), removed.pin.label.as_str())
                        };
                        self.state.type_line(cleaned);
                        self.sync_draft_doc();
                        self.drawer_cache.markup_undone.push(MarkupUndoEntry::Pin(Box::new(removed)));
                        return;
                    }
                }
            }
        }
        if let Some(last) = self.strokes.pop() {
            self.undone_strokes.push(last.clone());
            self.drawer_cache.markup_undone.push(MarkupUndoEntry::Stroke(last));
        } else if let Some(removed) = self.pins.pop() {
            let still_has_label = self.pins.iter().any(|held| held.pin.label == removed.pin.label);
            let cleaned = if still_has_label {
                strip_one_token_from_draft(self.state.draft(), removed.pin.label.as_str())
            } else {
                strip_token_from_draft(self.state.draft(), removed.pin.label.as_str())
            };
            self.state.type_line(cleaned);
            self.sync_draft_doc();
            self.drawer_cache.markup_undone.push(MarkupUndoEntry::Pin(Box::new(removed)));
        }
    }

    /// Restores the most recently undone viewport mark (stroke OR pin) in true LIFO order.
    pub fn redo_stroke(&mut self) {
        if let Some(entry) = self.drawer_cache.markup_undone.pop() {
            match entry {
                MarkupUndoEntry::Stroke(stroke) => {
                    self.strokes.push(stroke);
                    let _ = self.undone_strokes.pop();
                    self.drawer_cache.markup_history.push(MarkupHistoryEntry::Stroke);
                }
                MarkupUndoEntry::Pin(held) => {
                    let pin_id = held.pin.id;
                    let next = crate::pins::append_pin_token_to_draft(self.state.draft(), held.pin.label.as_str());
                    self.pins.push(*held);
                    self.state.type_line(next);
                    self.sync_draft_doc();
                    self.drawer_cache.markup_history.push(MarkupHistoryEntry::Pin(pin_id));
                }
            }
            return;
        }
        if let Some(stroke) = self.undone_strokes.pop() {
            self.strokes.push(stroke);
            self.drawer_cache.markup_history.push(MarkupHistoryEntry::Stroke);
        }
    }

    pub fn focus_line(&mut self) {
        self.ui.focus(&DeskNode::composer(ComposerNode::Prompt).path());
    }

    /// Clears active markup strokes, pins, recorded sequences, undo history, and drag preview once submitted or captured.
    pub fn clear_submitted_markup(&mut self) {
        self.strokes.clear();
        self.pins.clear();
        self.recordings.clear();
        self.undone_strokes.clear();
        self.drawer_cache.markup_history.clear();
        self.drawer_cache.markup_undone.clear();
        self.pen_preview.clear();
    }

    /// Formats a concise attachment summary for strokes, pins, and recorded step sequences traveling with a request.
    #[must_use]
    pub fn format_attachments(&self) -> Str {
        let recorded_frames: usize = self.recordings.iter().map(|seq| seq.frames.len()).sum();
        format_attachment_badge(self.strokes.len(), self.pins.len(), recorded_frames)
    }

    /// Builds final outbound prompt text, expanding clean per-frame tick & annotation metadata for any `Rec Nf` chip.
    pub fn compose_outbound_text(&self) -> Str {
        let base = self.state.draft().trim();
        let mut out = self.expand_optimize_command(base).unwrap_or_else(|| {
            if !base.is_empty() {
                String::from(base)
            } else if !self.recordings.is_empty() {
                String::from("(attached recording)")
            } else {
                String::from("(attached markup)")
            }
        });
        for seq in &self.recordings {
            let _ = write!(out, "\n[Recorded sequence #{} on {} ({} frames):", seq.id, seq.stage, seq.frames.len());
            for frame in &seq.frames {
                let pins_label = if frame.pin_labels.is_empty() {
                    String::from("none")
                } else {
                    frame.pin_labels.iter().map(Str::as_str).collect::<Vec<_>>().join(", ")
                };
                let _ = write!(
                    out,
                    "\n  - Frame {} (tick {}, {}): {} strokes, pins: {}",
                    frame.frame_index,
                    frame.tick,
                    frame.trigger.as_str(),
                    frame.stroke_count,
                    pins_label
                );
                if !frame.summary.is_empty() {
                    let _ = write!(out, " · {}", frame.summary.as_str());
                }
            }
            out.push(']');
        }
        Str::from_owned(out)
    }

    /// Handles lightweight local slash commands (`/rename`, `/state`, `/action`) directly from Main's prompt.
    fn restore_project_slash_command(&mut self, arg: &str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let now_secs = turn.wall_time().secs();
        let parsed_project = arg.parse::<u32>().ok().filter(|&n| n > 0).map(ProjectId::new);
        self.state.type_line(String::new());
        self.draft_doc = Document::default();
        self.chat_open = true;
        self.wall_now_secs = now_secs;
        if let Some(project) = parsed_project {
            let stage_id = StageId::Project(project);
            if self.is_stage_deleted(stage_id) || self.is_stage_archived(stage_id) {
                self.set_project_roster(project, ProjectRosterState::Active, turn)?;
                self.ensure_project_expanded(stage_id);
                self.thread.notice(text!("Restored project **{project}**."), now_secs);
            } else {
                self.thread.notice(text!("No archived or soft-deleted project `{project}`."), now_secs);
            }
        } else {
            self.thread.notice(text!("Pass a numeric project id (for example `/restore-project 3`)."), now_secs);
        }
        Ok(())
    }

    pub fn try_local_slash_command(&mut self, turn: &mut Turn<'_, Self>) -> Result<bool, Fault> {
        let trimmed_owned = Str::copy_str(self.state.draft().trim());
        let trimmed = trimmed_owned.as_str();
        if trimmed.eq_ignore_ascii_case("/compact") {
            self.state.type_line(String::new());
            self.draft_doc = Document::default();
            self.chat_open = true;
            self.trigger_compact(turn)?;
            return Ok(true);
        }
        if trimmed.eq_ignore_ascii_case("/hibernate") {
            self.state.type_line(String::new());
            self.draft_doc = Document::default();
            self.chat_open = true;
            self.trigger_hibernate(turn)?;
            return Ok(true);
        }
        if trimmed.eq_ignore_ascii_case("/deleted-projects") {
            self.state.type_line(String::new());
            self.draft_doc = Document::default();
            self.chat_open = true;
            let now_secs = turn.wall_time().secs();
            self.wall_now_secs = now_secs;
            if self.deleted_stages.is_empty() {
                self.thread.notice(Str::from_static("No soft-deleted projects."), now_secs);
            } else {
                let list = self.deleted_stages.iter().map(|p| format!("{}", p.number())).collect::<Vec<_>>().join(", ");
                self.thread
                    .notice(text!("Soft-deleted projects: {list}. Restore with `/restore-project <id>`."), now_secs);
            }
            return Ok(true);
        }
        if trimmed.eq_ignore_ascii_case("/restore-project") {
            let now_secs = turn.wall_time().secs();
            self.wall_now_secs = now_secs;
            self.chat_open = true;
            self.thread
                .notice(Str::from_static("Pass a numeric project id (for example `/restore-project 3`)."), now_secs);
            self.focus_line();
            return Ok(true);
        }
        if let Some(arg) = trimmed.strip_prefix("/restore-project ").map(str::trim).filter(|s| !s.is_empty()) {
            let arg = arg.to_owned();
            self.restore_project_slash_command(&arg, turn)?;
            return Ok(true);
        }
        if trimmed.eq_ignore_ascii_case("/rename") {
            let now_secs = turn.wall_time().secs();
            self.wall_now_secs = now_secs;
            self.chat_open = true;
            self.thread.notice(Str::from_static("Pass a project title (for example `/rename Arena`)."), now_secs);
            self.focus_line();
            return Ok(true);
        }
        if let Some(rest) = trimmed.strip_prefix("/rename ") {
            let new_title = rest.trim();
            let now_secs = turn.wall_time().secs();
            self.wall_now_secs = now_secs;
            self.chat_open = true;
            if new_title.is_empty() {
                self.thread.notice(Str::from_static("Pass a project title (for example `/rename Arena`)."), now_secs);
                self.focus_line();
                return Ok(true);
            }
            if let StageId::Project(project) = self.active_stage_id() {
                let title = Str::copy_str(new_title);
                if let Some(state) = self.stage_hub.stages.iter_mut().find(|item| item.id == StageId::Project(project))
                {
                    state.title = title.clone();
                }
                self.send_stage_command(&StageBusCommand::RenameStage { id: project, title: title.clone() }, turn)?;
                self.state.type_line(String::new());
                self.draft_doc = Document::default();
                self.thread.notice(text!("Renamed stage to **{title}**."), now_secs);
                return Ok(true);
            }
            self.thread.notice(Str::from_static("Select a project stage before renaming it."), now_secs);
            self.focus_line();
            return Ok(true);
        }
        let action_arg = trimmed.strip_prefix("/state ").or_else(|| trimmed.strip_prefix("/action "));
        if let Some(rest) = action_arg {
            let query = rest.trim();
            let now_secs = turn.wall_time().secs();
            self.wall_now_secs = now_secs;
            self.state.type_line(String::new());
            self.draft_doc = Document::default();
            self.chat_open = true;
            if query.is_empty() {
                self.thread.notice(Str::from_static("Pass an action name (for example `/action reset`)."), now_secs);
                return Ok(true);
            }
            if let StageLens::StageTab(tab_id) = self.active_lens {
                let matched = self.active_standalone_stage_tab().and_then(|tab| {
                    tab.actions.iter().find(|item| {
                        item.id.as_str().eq_ignore_ascii_case(query) || item.label.as_str().eq_ignore_ascii_case(query)
                    })
                });
                if let Some(item) = matched {
                    let action_id = item.id.clone();
                    let display_label = item.label.clone();
                    self.send_stage_command(
                        &StageBusCommand::Viewer(aethereal_bloomery_stage::StageViewerAction::ControlStageTab {
                            pane: aethereal_bloomery_stage::PaneId::PRIMARY,
                            tab_id,
                            control: aethereal_bloomery_stage::StageControl::TriggerAction(action_id),
                        }),
                        turn,
                    )?;
                    self.thread.notice(text!("Triggered stage action **{display_label}**."), now_secs);
                } else {
                    self.thread.notice(text!("No stage action `{query}` is declared on the active stage."), now_secs);
                }
                return Ok(true);
            }
            if let StageId::Project(project) = self.active_stage_id() {
                let matched = self.active_stage_state().and_then(|state| {
                    state.actions.iter().find(|item| {
                        item.id.as_str().eq_ignore_ascii_case(query) || item.label.as_str().eq_ignore_ascii_case(query)
                    })
                });
                if let Some(item) = matched {
                    let action_id = item.id.clone();
                    let display_label = item.label.clone();
                    self.send_stage_command(
                        &StageBusCommand::TriggerAction { stage: project, action: action_id },
                        turn,
                    )?;
                    self.thread.notice(text!("Triggered stage action **{display_label}**."), now_secs);
                } else {
                    self.thread.notice(text!("No stage action `{query}` is declared on the active stage."), now_secs);
                }
                return Ok(true);
            }
            self.thread.notice(Str::from_static("No active stage is open to receive stage actions."), now_secs);
            return Ok(true);
        }
        if trimmed.eq_ignore_ascii_case("/state") || trimmed.eq_ignore_ascii_case("/action") {
            let now_secs = turn.wall_time().secs();
            self.wall_now_secs = now_secs;
            self.chat_open = true;
            self.thread.notice(Str::from_static("Pass an action name (for example `/action reset`)."), now_secs);
            self.focus_line();
            return Ok(true);
        }
        if self.try_direct_agent_tool_slash_command(turn)? {
            return Ok(true);
        }
        if looks_like_slash_command(trimmed) && self.expand_optimize_command(trimmed).is_none() {
            let cmd = trimmed.split_whitespace().next().unwrap_or(trimmed);
            let now_secs = turn.wall_time().secs();
            self.wall_now_secs = now_secs;
            self.chat_open = true;
            self.thread.notice(format_unknown_slash_command_notice(cmd), now_secs);
            self.focus_line();
            return Ok(true);
        }
        Ok(false)
    }

    /// Pops and dispatches the front queued outbound message once an active turn settles naturally.
    pub fn dispatch_next_queued(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(front) = self.queued_messages.first() else {
            return Ok(());
        };
        if self.link.mark_queued_capture_dispatch(front.id) {
            return Ok(());
        }
        let next = self.queued_messages.remove(0);
        self.dispatch_queued_message(next, turn)
    }

    /// Dispatches one [`QueuedMessage`] immediately as the active turn.
    pub fn dispatch_queued_message(&mut self, next: QueuedMessage, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let now_secs = turn.wall_time().secs();
        self.wall_now_secs = now_secs;
        self.state.begin_waiting(next.text.clone());
        let _ = self.thread.asked(next.text.clone(), next.attachments.clone(), now_secs);
        self.sync_chat_clock_timer(turn)?;
        if let ActiveAgent::Draft(draft_id) = self.active_agent {
            let base_content = self.outbound_request_text(&next.text);
            let outbound_prompt = format_markup_prompt(
                &base_content,
                self.ui.logical_size(),
                &next.strokes,
                &next.pins,
                &next.pin_sources,
                &next.pin_viewers,
                &[],
            );
            self.chat_open = true;
            self.sent_attachments = next.attachments;
            self.tool = ToolMode::None;
            turn.subscribe::<Tick>();
            self.initialize_draft_on_first_send(draft_id, &next.text, &outbound_prompt, next.media, turn)?;
            return Ok(());
        }
        if let Some(agent_id) = self.active_agent.agent_id() {
            let sources = next
                .pin_sources
                .iter()
                .map(|entry| aethereal_ui::SourceLocation {
                    file: entry.source.file.clone(),
                    line: entry.source.line,
                    style: entry.source.style.clone(),
                })
                .collect();
            let base_content = self.outbound_request_text(&next.text);
            let content = format_markup_prompt(
                &base_content,
                self.ui.logical_size(),
                &next.strokes,
                &next.pins,
                &next.pin_sources,
                &next.pin_viewers,
                &[],
            );
            self.chat_open = true;
            self.sent_attachments = next.attachments;
            self.tool = ToolMode::None;
            turn.subscribe::<Tick>();
            self.presubscribe_agent_prompt_session(agent_id, turn)?;
            let action =
                aethereal_bloomery_stage::StageAgentAction::Prompt { agent_id, content, media: next.media, sources };
            self.send_stage_command(&StageBusCommand::Agent(action), turn)?;
            return Ok(());
        }
        let session = match self.request_session(turn)? {
            Ok(session) => session,
            Err(refused) => {
                self.thread.notice(text!("**This desk cannot open a session:** {refused}"), now_secs);
                self.state.settle();
                self.sync_chat_clock_timer(turn)?;
                return Ok(());
            }
        };
        let requested = DeskRequested {
            session,
            text: self.outbound_request_text(&next.text),
            viewport: self.ui.logical_size(),
            strokes: next.strokes,
            pins: next.pins,
            media: next.media,
            pin_sources: next.pin_sources,
            pin_viewers: next.pin_viewers,
        };
        self.chat_open = true;
        self.sent_attachments = next.attachments;
        turn.subscribe::<Tick>();
        self.enqueue_request(requested, turn)
    }
}

fn is_queued_patch_tools_item(item: &ChatItem) -> bool {
    item.is_tools
        && (item.tools_title.as_str().contains("queued patch")
            || item.tools_title.as_str().contains("Queued patch")
            || item.tools_pills.iter().any(|pill| pill.label.as_str() == "Queued patch"))
}

/// Keeps composer placeholders concise so long auto-titles never read like truncated sentences.
fn sanitize_placeholder_title(raw: &str) -> Str {
    let trimmed = raw.trim().trim_end_matches(['…', '.', '!', '?']);
    let single_line: String = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
    if single_line.is_empty() {
        return Str::from_static("chat");
    }
    if single_line.chars().count() <= 20 {
        return Str::from_owned(single_line);
    }
    let prefix: String = single_line.chars().take(19).collect();
    let clipped = prefix.rfind(' ').filter(|&idx| idx >= 8).map_or(prefix.as_str(), |idx| &prefix[..idx]).trim_end();
    text!("{clipped}…")
}

/// Built-in slash commands supported in the Desk composer.
pub const BUILTIN_SLASH_COMMANDS: &[&str] =
    &["/compact", "/hibernate", "/rename", "/action", "/state", "/deleted-projects", "/restore-project", "/optimize"];

/// Whether `trimmed` begins with a single-segment `/command` token rather than a filesystem path (such as
/// `/Users/me/file.rs`) or a bare `/` separator.
#[must_use]
pub(crate) fn looks_like_slash_command(trimmed: &str) -> bool {
    let Some(first_token) = trimmed.split_whitespace().next() else {
        return false;
    };
    let Some(name) = first_token.strip_prefix('/') else {
        return false;
    };
    !name.is_empty() && !name.contains('/')
}

/// Formats the unknown-command notice listing every built-in slash command.
#[must_use]
pub(crate) fn format_unknown_slash_command_notice(cmd: &str) -> Str {
    let mut available = String::new();
    for (idx, name) in BUILTIN_SLASH_COMMANDS.iter().enumerate() {
        if idx > 0 {
            available.push_str(", ");
        }
        available.push('`');
        available.push_str(name);
        available.push('`');
    }
    text!("Unknown command `{cmd}`. Available commands: {available} (or any live tool offered by the selected agent).")
}

#[cfg(test)]
mod tests {
    use super::{BUILTIN_SLASH_COMMANDS, format_unknown_slash_command_notice, looks_like_slash_command};

    #[test]
    fn looks_like_slash_command_distinguishes_paths_from_commands() {
        // Catches file paths or comments starting with `/` being intercepted as unknown slash commands.
        assert!(!looks_like_slash_command("/Users/me/file.rs is broken"));
        assert!(!looks_like_slash_command("/tmp/foo.log"));
        assert!(!looks_like_slash_command("/crates/foo/src/lib.rs"));
        assert!(!looks_like_slash_command("// line comment"));
        assert!(!looks_like_slash_command("/"));
        assert!(!looks_like_slash_command("/ spaced"));
        assert!(!looks_like_slash_command("normal message /tmp/file"));

        assert!(looks_like_slash_command("/bogus"));
        assert!(looks_like_slash_command("/compcat"));
        assert!(looks_like_slash_command("/bogus with args"));
    }

    #[test]
    fn unknown_command_notice_lists_every_builtin_slash_command() {
        // Catches the unknown-command notice drifting out of sync and omitting supported built-in slash commands.
        let notice = format_unknown_slash_command_notice("/bogus");
        for command in BUILTIN_SLASH_COMMANDS {
            assert!(
                notice.as_str().contains(command),
                "unknown command notice must list `{command}`, got: {}",
                notice.as_str()
            );
        }
    }
}
