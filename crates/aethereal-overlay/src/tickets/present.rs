//! View-model items and read-only presentation helpers for [`TicketBar`].

use super::styles::gap;
use super::{
    BarTab, DEFAULT_LABELS, DrawTool, MAX_LABEL_CHIPS, SWATCH_NAMES, SWATCHES, Stroke, TicketBar, TicketsFilter,
};
use crate::colour::{Ink, Surface};
use aethereal_link::{TicketRow, TicketStatus};
use aethereal_render::text::{Colour, Run};
use aethereal_ui::pixels::Pixels;
use aethereal_ui::prelude::*;

/// Backdrop opacity behind the full-screen preview lightbox.
const LIGHTBOX_BACKDROP_ALPHA: f32 = 0.92;

/// One swatch item passed to `view!`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SwatchItem {
    pub idx: u8,
    pub colour: Colour,
    pub border: Border,
}

/// Stable widget key for a tag label (case-insensitive FNV-1a), so removing a chip never shifts neighboring keys and
/// never carries hover highlight onto the next chip.
fn tag_key(label: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in label.trim().bytes() {
        hash ^= u64::from(byte.to_ascii_lowercase());
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }

    hash
}

/// Whether `row` has an agent/session reply that the owner has not replied to yet.
fn needs_owner_reply(row: &TicketRow) -> bool {
    row.comments.last().is_some_and(|comment| comment.author != "owner")
}

/// One removable tag pill attached to the active draft or selected ticket (`[Tag ×]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagPill {
    pub key: u64,
    pub idx: u8,
    pub label: String,
}

/// One clickable reusable tag suggestion chip passed to `view!`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabelChip {
    pub key: u64,
    pub idx: u8,
    pub label: String,
    pub custom: bool,
}

/// One clickable tag filter chip shown in the `Tickets` tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterTagChip {
    pub key: u64,
    pub idx: u8,
    pub label: String,
    pub active: bool,
}

/// One active color-keyed annotation row shown when strokes use 2+ colors.
#[derive(Debug, Clone, PartialEq)]
pub struct ColorNoteItem {
    pub idx: u8,
    pub name: String,
    pub colour: Colour,
    pub text: String,
}

/// Compact ticket row item passed to `view!` in the `Tickets` tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TicketListItem {
    pub id: u64,
    pub selected: bool,
    pub status_tag: String,
    pub tags: Vec<TagPill>,
    pub body: String,
    pub has_reply_preview: bool,
    pub reply_preview: String,
    pub meta: String,
}

/// One comment item passed to `view!` inside the detail popout card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentItem {
    pub index: u32,
    pub author: String,
    pub body: String,
}

/// One console log item passed to `view!` in the `Logs` tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogListItem {
    pub idx: u16,
    pub is_error: bool,
    pub badge: String,
    pub actor: String,
    pub text: String,
    pub attached: bool,
}

pub(super) fn parse_csv_tags(raw: &str) -> Vec<String> {
    raw.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect()
}

impl TicketBar {
    pub(super) fn active_bg(&self) -> Colour {
        self.surface(Surface::Raised)
    }
    pub(super) fn idle_bg(&self) -> Colour {
        self.surface(Surface::Inset)
    }
    pub(super) fn divider_border(&self) -> Border {
        Border { width: 1.0, colour: self.ink(Ink::Divider) }
    }
    pub(super) fn active_border(&self) -> Border {
        Border { width: 1.0, colour: self.ink(Ink::Lichen) }
    }
    pub(super) fn danger_border(&self) -> Border {
        Border { width: 1.0, colour: self.ink(Ink::Error) }
    }
    pub(super) fn font_body(&self) -> f32 {
        (13.0 * self.ui_scale).round()
    }
    pub(super) fn font_small(&self) -> f32 {
        (12.0 * self.ui_scale).round()
    }
    pub(super) fn label_col_width(&self) -> Length {
        Length::Pixels((86.0 * self.ui_scale).round())
    }
    pub(super) fn dock_justify(&self) -> Distribute {
        if self.dock_top {
            Distribute::Start
        } else {
            Distribute::End
        }
    }
    pub(super) fn dock_gap(&self) -> Gap {
        gap(0.0, (22.0 * self.ui_scale).round())
    }
    pub(super) fn tray_width(&self) -> Length {
        let base = if self.wide {
            1500.0
        } else {
            980.0
        };
        Length::Pixels((base * self.ui_scale).round())
    }
    pub(super) fn preview_width_px(&self) -> f32 {
        let base = if self.wide {
            1560.0
        } else {
            1060.0
        };
        (base * self.ui_scale).round()
    }
    pub(super) fn preview_width(&self) -> Length {
        Length::Pixels(self.preview_width_px())
    }
    pub(super) fn preview_img_width_px(&self) -> f32 {
        let max_img = (self.preview_width_px() * 0.56).round();
        (self.preview_height * 1.55).round().min(max_img)
    }
    pub(super) fn preview_img_width(&self) -> Length {
        Length::Pixels(self.preview_img_width_px())
    }
    pub(super) fn preview_side_width(&self) -> Length {
        let avail = (self.preview_width_px() - self.preview_img_width_px() - 40.0).max(280.0);
        Length::Pixels(avail.round())
    }
    pub(super) fn preview_img_height(&self) -> Length {
        Length::Pixels(self.preview_height.round())
    }
    pub(super) fn list_max_height(&self) -> Length {
        Length::Pixels(self.tray_list_height.round())
    }
    pub(super) fn comments_height(&self) -> Length {
        Length::Pixels((self.preview_height - 175.0).max(96.0).round())
    }
    pub(super) fn swatch_px(&self) -> Length {
        Length::Pixels((20.0 * self.ui_scale).round())
    }
    pub(super) fn color_dot_px(&self) -> Length {
        Length::Pixels((10.0 * self.ui_scale).round())
    }
    pub(super) fn lightbox_dims(&self) -> (f32, f32) {
        let vp = self.ui.viewport();
        let scale = vp.scale.max(0.001);
        let vw = (vp.size.x / scale).max(640.0);
        let vh = (vp.size.y / scale).max(400.0);
        ((vw * 0.90).round(), (vh * 0.80).round())
    }
    pub(super) fn lightbox_width(&self) -> Length {
        Length::Pixels(self.lightbox_dims().0)
    }
    pub(super) fn lightbox_height(&self) -> Length {
        Length::Pixels(self.lightbox_dims().1)
    }
    pub(super) fn lightbox_img_width(&self) -> Length {
        Length::Pixels((self.lightbox_dims().0 - 18.0).max(100.0))
    }
    pub(super) fn lightbox_img_height(&self) -> Length {
        Length::Pixels((self.lightbox_dims().1 - 18.0).max(100.0))
    }
    pub(super) fn lightbox_bg(&self) -> Colour {
        let base = self.surface(Surface::Deepest);
        Colour { alpha: LIGHTBOX_BACKDROP_ALPHA, ..base }
    }

    pub(super) fn is_collapsed(&self) -> bool {
        !self.expanded
    }
    pub(super) fn in_new(&self) -> bool {
        self.tab == BarTab::New
    }
    pub(super) fn in_tickets(&self) -> bool {
        self.tab == BarTab::Tickets
    }
    pub(super) fn in_logs(&self) -> bool {
        self.tab == BarTab::Logs
    }
    pub(super) fn shows_paint_strip(&self) -> bool {
        self.paint_open || !self.strokes.is_empty() || self.paused
    }
    pub(super) fn forces_screenshot(&self) -> bool {
        !self.strokes.is_empty() || self.has_frozen_frame()
    }
    pub(super) fn can_toggle_screenshot(&self) -> bool {
        !self.forces_screenshot()
    }
    pub(super) fn can_draw(&self) -> bool {
        self.expanded && self.tab == BarTab::New && self.tool.paints() && !self.lightbox_open && self.is_capture_idle()
    }
    pub(super) fn shows_preview(&self) -> bool {
        self.expanded && self.tab == BarTab::Tickets && self.selected_ticket().is_some()
    }
    pub(super) fn shows_lightbox(&self) -> bool {
        self.lightbox_open && self.shows_preview() && self.has_selected_picture()
    }
    pub(super) fn has_selected_picture(&self) -> bool {
        self.selected_id.is_some_and(|id| self.has_cached_preview(id))
    }
    pub(super) fn missing_selected_picture(&self) -> bool {
        !self.has_selected_picture()
    }
    pub(super) fn selected_picture(&self) -> Pixels {
        self.selected_id
            .and_then(|id| self.cached_preview(id))
            .unwrap_or_else(|| Pixels::new(1, 1, vec![0, 0, 0, 0]).expect("1x1 fallback pixel"))
    }
    pub(super) fn preview_placeholder(&self) -> String {
        match self.selected_ticket() {
            Some(row) if row.image_bytes == 0 => String::from("(text / log ticket)"),
            Some(_) => String::from("Loading screenshot..."),
            None => String::new(),
        }
    }
    pub(super) fn selected_header(&self) -> String {
        let Some(row) = self.selected_ticket() else {
            return String::new();
        };

        format!(
            "#{} · {} · {}x{} · {} markup · {} logs",
            row.id,
            row.status.as_str(),
            row.width,
            row.height,
            row.context.markup.len(),
            row.context.recent_logs.len()
        )
    }
    pub(super) fn selected_has_logs(&self) -> bool {
        self.selected_ticket().is_some_and(|t| !t.context.recent_logs.is_empty())
    }
    pub(super) fn selected_logs_summary(&self) -> String {
        let Some(row) = self.selected_ticket() else {
            return String::new();
        };
        let count = row.context.recent_logs.len();
        let first = row.context.recent_logs.first().map_or("", String::as_str);
        if count <= 1 {
            format!("Log: {first}")
        } else {
            format!("Logs ({count}): {first}")
        }
    }
    pub(super) fn selected_comments(&self) -> Vec<CommentItem> {
        let Some(row) = self.selected_ticket() else {
            return Vec::new();
        };

        row.comments
            .iter()
            .enumerate()
            .map(|(i, c)| CommentItem {
                index: u32::try_from(i).unwrap_or(u32::MAX),
                author: c.author.clone(),
                body: c.body.clone(),
            })
            .collect()
    }

    pub(super) fn has_toast(&self) -> bool {
        !self.toast.is_empty()
    }
    pub(super) fn tag_input_closed(&self) -> bool {
        !self.tag_input_open
    }
    pub(super) fn edit_tag_input_closed(&self) -> bool {
        !self.edit_tag_input_open
    }
    pub(super) fn visible_tickets(&self) -> Vec<TicketListItem> {
        let tag_filter = self.filter_tag.trim().to_ascii_lowercase();
        let mut rows: Vec<&TicketRow> = self
            .tickets
            .iter()
            .filter(|row| match self.filter {
                TicketsFilter::Open => row.status != TicketStatus::Resolved,
                TicketsFilter::Replied => needs_owner_reply(row),
                TicketsFilter::All => true,
            })
            .filter(|row| tag_filter.is_empty() || row.labels.iter().any(|lbl| lbl.eq_ignore_ascii_case(&tag_filter)))
            .collect();
        if self.filter == TicketsFilter::Replied {
            rows.sort_by(|a, b| {
                let a_ts = a.comments.last().map_or(0, |c| c.created_unix_secs);
                let b_ts = b.comments.last().map_or(0, |c| c.created_unix_secs);
                b_ts.cmp(&a_ts).then_with(|| b.id.cmp(&a.id))
            });
        }
        rows.into_iter()
            .map(|row| {
                let tags = row
                    .labels
                    .iter()
                    .enumerate()
                    .map(|(i, label)| TagPill {
                        key: tag_key(label),
                        idx: u8::try_from(i).unwrap_or(u8::MAX),
                        label: label.clone(),
                    })
                    .collect();
                let body = if row.ticket.is_empty() {
                    String::from("(visual markup only)")
                } else {
                    row.ticket.clone()
                };
                let (has_reply_preview, reply_preview) = match row.comments.last() {
                    Some(last) if last.author != "owner" => {
                        let snippet: String = last.body.chars().take(160).collect();
                        let suffix = if last.body.chars().count() > 160 {
                            "…"
                        } else {
                            ""
                        };
                        (true, format!("reply ({}): {snippet}{suffix}", last.author))
                    }
                    _ => (false, String::new()),
                };
                let meta = format!(
                    "{} markup · {} logs · {} replies",
                    row.context.markup.len(),
                    row.context.recent_logs.len(),
                    row.comments.len()
                );
                TicketListItem {
                    id: row.id,
                    selected: self.selected_id == Some(row.id),
                    status_tag: String::from(row.status.as_str()),
                    tags,
                    body,
                    has_reply_preview,
                    reply_preview,
                    meta,
                }
            })
            .collect()
    }
    pub(super) fn filter_tag_chips(&self) -> Vec<FilterTagChip> {
        let mut seen: Vec<String> = Vec::new();
        let mut chips: Vec<FilterTagChip> = Vec::new();
        let current = self.filter_tag.trim().to_ascii_lowercase();
        for row in &self.tickets {
            for lbl in &row.labels {
                let trimmed = lbl.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let lower = trimmed.to_ascii_lowercase();
                if seen.contains(&lower) {
                    continue;
                }
                let idx = u8::try_from(chips.len()).unwrap_or(u8::MAX);
                let active = !current.is_empty() && lower == current;
                seen.push(lower);
                chips.push(FilterTagChip { key: tag_key(trimmed), idx, label: trimmed.to_owned(), active });
            }
        }

        chips
    }
    pub(super) fn has_filter_tags(&self) -> bool {
        !self.filter_tag_chips().is_empty()
    }
    pub(super) fn visible_tickets_empty(&self) -> bool {
        self.visible_tickets().is_empty()
    }
    pub(super) fn has_visible_tickets(&self) -> bool {
        !self.visible_tickets_empty()
    }

    pub(super) fn recent_logs_empty(&self) -> bool {
        self.recent_logs.is_empty()
    }
    pub(super) fn has_recent_logs(&self) -> bool {
        !self.recent_logs.is_empty()
    }
    pub(super) fn log_items(&self) -> Vec<LogListItem> {
        self.recent_logs
            .iter()
            .enumerate()
            .map(|(i, entry)| {
                let formatted = entry.formatted();
                LogListItem {
                    idx: u16::try_from(i).unwrap_or(u16::MAX),
                    is_error: entry.is_error,
                    badge: String::from(if entry.is_error {
                        "ERROR"
                    } else {
                        "WARN"
                    }),
                    actor: entry.actor.clone(),
                    text: entry.text.clone(),
                    attached: self.attached_logs.contains(&formatted),
                }
            })
            .collect()
    }

    pub(super) fn active_tag_pills(&self) -> Vec<TagPill> {
        parse_csv_tags(&self.labels)
            .into_iter()
            .enumerate()
            .map(|(i, label)| TagPill { key: tag_key(&label), idx: u8::try_from(i).unwrap_or(u8::MAX), label })
            .collect()
    }

    pub(super) fn edit_tag_pills(&self) -> Vec<TagPill> {
        parse_csv_tags(&self.edit_labels)
            .into_iter()
            .enumerate()
            .map(|(i, label)| TagPill { key: tag_key(&label), idx: u8::try_from(i).unwrap_or(u8::MAX), label })
            .collect()
    }

    pub(super) fn unselected_label_chips(&self) -> Vec<LabelChip> {
        let active_set: Vec<String> =
            parse_csv_tags(&self.labels).into_iter().map(|s| s.to_ascii_lowercase()).collect();
        let mut seen: Vec<String> = Vec::new();
        let mut chips: Vec<LabelChip> = Vec::new();
        let mut push_chip = |raw: &str, custom: bool| {
            let trimmed = raw.trim();
            if trimmed.is_empty() || chips.len() >= MAX_LABEL_CHIPS {
                return;
            }
            let lower = trimmed.to_ascii_lowercase();
            if active_set.contains(&lower) || seen.contains(&lower) {
                return;
            }
            let idx = u8::try_from(chips.len()).unwrap_or(u8::MAX);
            seen.push(lower);
            chips.push(LabelChip { key: tag_key(trimmed), idx, label: trimmed.to_owned(), custom });
        };
        for tag in &self.saved_tags {
            let is_default = DEFAULT_LABELS.iter().any(|d| d.eq_ignore_ascii_case(tag));
            push_chip(tag, !is_default);
        }
        for row in &self.tickets {
            for lbl in &row.labels {
                push_chip(lbl, false);
            }
        }
        for default_lbl in DEFAULT_LABELS {
            push_chip(default_lbl, false);
        }

        chips
    }

    pub(super) fn has_multi_color_strokes(&self) -> bool {
        self.active_color_indices().len() >= 2
    }
    pub(super) fn active_color_notes(&self) -> Vec<ColorNoteItem> {
        let active = self.active_color_indices();
        if active.len() < 2 {
            return Vec::new();
        }
        active
            .into_iter()
            .map(|idx| {
                let i = usize::from(idx);
                ColorNoteItem {
                    idx,
                    name: String::from(SWATCH_NAMES[i]),
                    colour: SWATCHES[i],
                    text: self.color_notes.get(i).cloned().unwrap_or_default(),
                }
            })
            .collect()
    }

    pub(super) fn has_attached_logs(&self) -> bool {
        !self.attached_logs.is_empty()
    }
    pub(super) fn attached_logs_summary(&self) -> String {
        let count = self.attached_logs.len();
        let first = self.attached_logs.first().map_or("", String::as_str);
        if count <= 1 {
            format!("Attached log: {first}")
        } else {
            format!("Attached logs ({count}): {first}")
        }
    }

    pub(super) fn strokes_clone(&self) -> Vec<Stroke> {
        self.strokes.clone()
    }
    pub(super) fn preview_clone(&self) -> Option<Stroke> {
        self.preview.clone()
    }
    pub(super) fn tag_draft_clone(&self) -> String {
        self.tag_draft.clone()
    }
    pub(super) fn edit_tag_draft_clone(&self) -> String {
        self.edit_tag_draft.clone()
    }
    pub(super) fn body_clone(&self) -> String {
        self.body.clone()
    }
    pub(super) fn edit_body_clone(&self) -> String {
        self.edit_body.clone()
    }
    pub(super) fn reply_draft_clone(&self) -> String {
        self.reply_draft.clone()
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub(super) fn scale_label(&self) -> String {
        format!("{}%", (self.ui_scale * 100.0).round() as u32)
    }

    pub(super) fn collapsed_runs(&self) -> Vec<Run> {
        let open = self.tickets.iter().filter(|t| t.status != TicketStatus::Resolved).count();
        let err_count = self.recent_logs.iter().filter(|l| l.is_error).count();
        let mut runs = vec![Run {
            text: if open == 0 {
                String::from("Tickets")
            } else {
                format!("Tickets ({open})")
            },
            colour: self.ink(Ink::Text),
        }];
        if err_count > 0 {
            runs.push(Run { text: format!(" · {err_count} err"), colour: self.ink(Ink::Error) });
        }
        runs
    }
    pub(super) fn new_tab_runs(&self) -> Vec<Run> {
        let colour = if self.tab == BarTab::New {
            self.ink(Ink::Lichen)
        } else {
            self.ink(Ink::Text)
        };
        vec![Run { text: String::from("+ New"), colour }]
    }
    pub(super) fn tickets_tab_runs(&self) -> Vec<Run> {
        let colour = if self.tab == BarTab::Tickets {
            self.ink(Ink::Lichen)
        } else {
            self.ink(Ink::Text)
        };
        vec![Run { text: format!("Tickets ({})", self.tickets.len()), colour }]
    }
    pub(super) fn logs_tab_runs(&self) -> Vec<Run> {
        let has_err = self.recent_logs.iter().any(|l| l.is_error);
        let colour = if self.tab == BarTab::Logs {
            self.ink(Ink::Lichen)
        } else if has_err {
            self.ink(Ink::Error)
        } else if !self.recent_logs.is_empty() {
            self.ink(Ink::Mark)
        } else {
            self.ink(Ink::Dim)
        };
        vec![Run { text: format!("Logs ({})", self.recent_logs.len()), colour }]
    }
    pub(super) fn shows_tray_grip(&self) -> bool {
        self.tab != BarTab::New
    }
    pub(super) fn active_pill_runs(&self, pill: &TagPill) -> Vec<Run> {
        vec![Run { text: format!("{} ×", pill.label), colour: self.ink(Ink::Lichen) }]
    }
    pub(super) fn quick_chip_runs(&self, chip: &LabelChip) -> Vec<Run> {
        vec![Run { text: format!("+ {}", chip.label), colour: self.ink(Ink::Dim) }]
    }
    pub(super) fn add_tag_chip_runs(&self) -> Vec<Run> {
        vec![Run { text: String::from("+"), colour: self.ink(Ink::Lichen) }]
    }
    pub(super) fn confirm_tag_runs(&self) -> Vec<Run> {
        vec![Run { text: String::from("Add"), colour: self.ink(Ink::Lichen) }]
    }
    pub(super) fn row_tag_runs(&self, tag: &TagPill) -> Vec<Run> {
        vec![Run { text: tag.label.clone(), colour: self.ink(Ink::Lichen) }]
    }
    pub(super) fn shot_paint_runs(&self) -> Vec<Run> {
        vec![Run { text: String::from("Shot + Paint"), colour: self.ink(Ink::Lichen) }]
    }
    pub(super) fn frozen_runs(&self) -> Vec<Run> {
        vec![Run { text: String::from("Frozen 1:1"), colour: self.ink(Ink::Mark) }]
    }
    pub(super) fn create_ticket_runs(&self) -> Vec<Run> {
        vec![Run { text: String::from("Create Ticket"), colour: self.ink(Ink::Lichen) }]
    }
    pub(super) fn all_tags_runs(&self) -> Vec<Run> {
        let colour = if self.filter_tag.is_empty() {
            self.ink(Ink::Lichen)
        } else {
            self.ink(Ink::Dim)
        };
        vec![Run { text: String::from("All Tags"), colour }]
    }
    pub(super) fn filter_all_tags_bg(&self) -> Colour {
        if self.filter_tag.is_empty() {
            self.active_bg()
        } else {
            self.surface(Surface::Deepest)
        }
    }
    pub(super) fn filter_all_tags_border(&self) -> Border {
        if self.filter_tag.is_empty() {
            self.active_border()
        } else {
            self.divider_border()
        }
    }
    pub(super) fn filter_chip_bg(&self, active: bool) -> Colour {
        if active {
            self.active_bg()
        } else {
            self.surface(Surface::Deepest)
        }
    }
    pub(super) fn filter_chip_border(&self, active: bool) -> Border {
        if active {
            self.active_border()
        } else {
            self.divider_border()
        }
    }
    pub(super) fn filter_chip_runs(&self, chip: &FilterTagChip) -> Vec<Run> {
        let colour = if chip.active {
            self.ink(Ink::Lichen)
        } else {
            self.ink(Ink::Dim)
        };
        vec![Run { text: chip.label.clone(), colour }]
    }
    pub(super) fn dock_runs(&self) -> Vec<Run> {
        let text = if self.dock_top {
            "Bottom"
        } else {
            "Top"
        };
        vec![Run { text: String::from(text), colour: self.ink(Ink::Text) }]
    }
    pub(super) fn paint_toggle_runs(&self) -> Vec<Run> {
        let count = self.strokes.len();
        let text = if count == 0 {
            String::from("Paint")
        } else {
            format!("Paint ({count})")
        };
        let colour = if self.shows_paint_strip() {
            self.ink(Ink::Lichen)
        } else {
            self.ink(Ink::Text)
        };
        vec![Run { text, colour }]
    }
    pub(super) fn logs_attach_runs(&self) -> Vec<Run> {
        let attached = self.attached_logs.len();
        let total = self.recent_logs.len();
        let (text, colour) = if attached > 0 {
            (format!("Logs ({attached} pinned)"), self.ink(Ink::Mark))
        } else if total > 0 {
            (format!("+ Logs ({total})"), self.ink(Ink::Text))
        } else {
            (String::from("+ Logs"), self.ink(Ink::Dim))
        };
        vec![Run { text, colour }]
    }
    pub(super) fn snap_ui_runs(&self) -> Vec<Run> {
        vec![Run { text: String::from("Snap UI"), colour: self.ink(Ink::Text) }]
    }
    pub(super) fn pause_runs(&self) -> Vec<Run> {
        let (text, colour) = if self.paused {
            ("Unfreeze", self.ink(Ink::Mark))
        } else {
            ("Freeze", self.ink(Ink::Text))
        };
        vec![Run { text: String::from(text), colour }]
    }
    pub(super) fn shot_toggle_runs(&self) -> Vec<Run> {
        let (text, colour) = if self.include_screenshot {
            ("+ Screen", self.ink(Ink::Lichen))
        } else {
            ("Text Only", self.ink(Ink::Dim))
        };
        vec![Run { text: String::from(text), colour }]
    }
    pub(super) fn clear_logs_runs(&self) -> Vec<Run> {
        vec![Run { text: String::from("Clear Logs"), colour: self.ink(Ink::Dim) }]
    }
    pub(super) fn plus_ticket_runs(&self) -> Vec<Run> {
        vec![Run { text: String::from("+ Ticket"), colour: self.ink(Ink::Lichen) }]
    }
    pub(super) fn update_runs(&self) -> Vec<Run> {
        vec![Run { text: String::from("Save Changes"), colour: self.ink(Ink::Lichen) }]
    }
    pub(super) fn magnify_runs(&self) -> Vec<Run> {
        vec![Run { text: String::from("Magnify"), colour: self.ink(Ink::Text) }]
    }
    pub(super) fn close_lightbox_runs(&self) -> Vec<Run> {
        vec![Run { text: String::from("Close (Esc)"), colour: self.ink(Ink::Text) }]
    }
    pub(super) fn selected_resolve_runs(&self) -> Vec<Run> {
        let resolved = self.selected_ticket().is_some_and(|t| t.status == TicketStatus::Resolved);
        let text = if resolved {
            "Reopen"
        } else {
            "Resolve"
        };
        vec![Run { text: String::from(text), colour: self.ink(Ink::Text) }]
    }

    pub(super) fn new_tab_bg(&self) -> Colour {
        if self.tab == BarTab::New {
            self.active_bg()
        } else {
            self.idle_bg()
        }
    }
    pub(super) fn new_tab_border(&self) -> Border {
        if self.tab == BarTab::New {
            self.active_border()
        } else {
            self.divider_border()
        }
    }
    pub(super) fn tickets_tab_bg(&self) -> Colour {
        if self.tab == BarTab::Tickets {
            self.active_bg()
        } else {
            self.idle_bg()
        }
    }
    pub(super) fn tickets_tab_border(&self) -> Border {
        if self.tab == BarTab::Tickets {
            self.active_border()
        } else {
            self.divider_border()
        }
    }
    pub(super) fn logs_tab_bg(&self) -> Colour {
        if self.tab == BarTab::Logs {
            self.active_bg()
        } else {
            self.idle_bg()
        }
    }
    pub(super) fn logs_tab_border(&self) -> Border {
        if self.tab == BarTab::Logs {
            self.active_border()
        } else {
            self.divider_border()
        }
    }
    pub(super) fn paint_toggle_bg(&self) -> Colour {
        if self.shows_paint_strip() {
            self.active_bg()
        } else {
            self.idle_bg()
        }
    }
    pub(super) fn paint_toggle_border(&self) -> Border {
        if self.shows_paint_strip() {
            self.active_border()
        } else {
            self.divider_border()
        }
    }
    pub(super) fn logs_attach_bg(&self) -> Colour {
        if self.attached_logs.is_empty() {
            self.idle_bg()
        } else {
            self.active_bg()
        }
    }
    pub(super) fn logs_attach_border(&self) -> Border {
        if self.attached_logs.is_empty() {
            self.divider_border()
        } else {
            Border { width: 1.0, colour: self.ink(Ink::Mark) }
        }
    }
    pub(super) fn filter_open_bg(&self) -> Colour {
        if self.filter == TicketsFilter::Open {
            self.active_bg()
        } else {
            self.idle_bg()
        }
    }
    pub(super) fn filter_replied_bg(&self) -> Colour {
        if self.filter == TicketsFilter::Replied {
            self.active_bg()
        } else {
            self.idle_bg()
        }
    }
    pub(super) fn filter_replied_border(&self) -> Border {
        let pending = self.tickets.iter().any(needs_owner_reply);
        if self.filter == TicketsFilter::Replied || pending {
            self.active_border()
        } else {
            self.divider_border()
        }
    }
    pub(super) fn filter_replied_runs(&self) -> Vec<Run> {
        let count = self.tickets.iter().filter(|row| needs_owner_reply(row)).count();
        let text = if count > 0 {
            format!("Replied ({count})")
        } else {
            String::from("Replied")
        };
        let colour = if self.filter == TicketsFilter::Replied || count > 0 {
            self.ink(Ink::Lichen)
        } else {
            self.ink(Ink::Dim)
        };
        vec![Run { text, colour }]
    }
    pub(super) fn filter_all_bg(&self) -> Colour {
        if self.filter == TicketsFilter::All {
            self.active_bg()
        } else {
            self.idle_bg()
        }
    }
    pub(super) fn wide_bg(&self) -> Colour {
        if self.wide {
            self.active_bg()
        } else {
            self.idle_bg()
        }
    }
    pub(super) fn dock_bg(&self) -> Colour {
        if self.dock_top {
            self.active_bg()
        } else {
            self.idle_bg()
        }
    }
    pub(super) fn pause_bg(&self) -> Colour {
        if self.paused {
            self.active_bg()
        } else {
            self.idle_bg()
        }
    }
    pub(super) fn pause_border(&self) -> Border {
        if self.paused {
            Border { width: 1.0, colour: self.ink(Ink::Mark) }
        } else {
            self.divider_border()
        }
    }
    pub(super) fn shot_toggle_bg(&self) -> Colour {
        if self.include_screenshot {
            self.active_bg()
        } else {
            self.idle_bg()
        }
    }
    pub(super) fn row_bg(&self, selected: bool) -> Colour {
        if selected {
            self.active_bg()
        } else {
            self.idle_bg()
        }
    }
    pub(super) fn row_border(&self, selected: bool) -> Border {
        if selected {
            self.active_border()
        } else {
            self.divider_border()
        }
    }
    pub(super) fn log_row_border(&self, is_error: bool) -> Border {
        if is_error {
            self.danger_border()
        } else {
            self.divider_border()
        }
    }
    pub(super) fn log_badge_ink(&self, is_error: bool) -> Colour {
        if is_error {
            self.ink(Ink::Error)
        } else {
            self.ink(Ink::Mark)
        }
    }
    pub(super) fn log_attach_btn_bg(&self, attached: bool) -> Colour {
        if attached {
            self.active_bg()
        } else {
            self.idle_bg()
        }
    }
    pub(super) fn swatches(&self) -> Vec<SwatchItem> {
        SWATCHES
            .iter()
            .enumerate()
            .map(|(i, &colour)| {
                let idx = u8::try_from(i).unwrap_or(0);
                let border = if self.colour == idx {
                    Border { width: 2.0, colour: self.ink(Ink::Text) }
                } else {
                    Border { width: 1.0, colour: self.ink(Ink::Divider) }
                };
                SwatchItem { idx, colour, border }
            })
            .collect()
    }
    pub(super) fn size_s_bg(&self) -> Colour {
        if self.size_idx == 0 {
            self.active_bg()
        } else {
            self.idle_bg()
        }
    }
    pub(super) fn size_m_bg(&self) -> Colour {
        if self.size_idx == 1 {
            self.active_bg()
        } else {
            self.idle_bg()
        }
    }
    pub(super) fn size_l_bg(&self) -> Colour {
        if self.size_idx == 2 {
            self.active_bg()
        } else {
            self.idle_bg()
        }
    }
    pub(super) fn nav_bg(&self) -> Colour {
        if self.tool == DrawTool::Navigate {
            self.active_bg()
        } else {
            self.idle_bg()
        }
    }
    pub(super) fn nav_border(&self) -> Border {
        if self.tool == DrawTool::Navigate {
            self.active_border()
        } else {
            self.divider_border()
        }
    }
    pub(super) fn brush_bg(&self) -> Colour {
        if self.tool == DrawTool::Brush {
            self.active_bg()
        } else {
            self.idle_bg()
        }
    }
    pub(super) fn brush_border(&self) -> Border {
        if self.tool == DrawTool::Brush {
            self.active_border()
        } else {
            self.divider_border()
        }
    }
    pub(super) fn box_bg(&self) -> Colour {
        if self.tool == DrawTool::Box {
            self.active_bg()
        } else {
            self.idle_bg()
        }
    }
    pub(super) fn box_border(&self) -> Border {
        if self.tool == DrawTool::Box {
            self.active_border()
        } else {
            self.divider_border()
        }
    }
    pub(super) fn arrow_bg(&self) -> Colour {
        if self.tool == DrawTool::Arrow {
            self.active_bg()
        } else {
            self.idle_bg()
        }
    }
    pub(super) fn arrow_border(&self) -> Border {
        if self.tool == DrawTool::Arrow {
            self.active_border()
        } else {
            self.divider_border()
        }
    }
}
