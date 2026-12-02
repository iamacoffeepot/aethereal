//! View-model items and read-only presentation helpers for [`TicketBar`].

use super::{BarTab, SWATCH_NAMES, SWATCHES, TicketBar, TicketsFilter};
use crate::colour::{Ink, Surface};
use crate::widgets::{Tone, tag_key};
use aethereal_link::{TicketRow, TicketStatus};
use aethereal_render::text::{Colour, Run};
use aethereal_ui::pixels::Pixels;
use aethereal_ui::prelude::*;

/// One swatch item passed to `view!`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SwatchItem {
    pub idx: u8,
    pub colour: Colour,
    pub border: Border,
}

/// Whether `row` has an agent/session reply that the owner has not replied to yet.
fn needs_owner_reply(row: &TicketRow) -> bool {
    row.comments.last().is_some_and(|comment| comment.author != "owner")
}

/// One read-only tag badge on a ticket's row, under its stable key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagPill {
    pub key: u64,
    pub label: String,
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
    pub(super) fn dock_justify(&self) -> Distribute {
        if self.dock_top {
            Distribute::Start
        } else {
            Distribute::End
        }
    }
    fn max_panel_width(&self) -> f32 {
        (self.ui.logical_size().x - 32.0).max(480.0)
    }
    pub(super) fn tray_width(&self) -> Length {
        let base: f32 = if self.wide {
            1500.0
        } else {
            980.0
        };
        Length::Pixels(base.min(self.max_panel_width()).round())
    }
    pub(super) fn preview_width_px(&self) -> f32 {
        let base: f32 = if self.wide {
            1560.0
        } else {
            1060.0
        };
        base.min(self.max_panel_width()).round()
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
        self.expanded
            && self.tab == BarTab::New
            && self.tool.paints()
            && !self.lightbox.is_open()
            && self.is_capture_idle()
    }
    pub(super) fn shows_preview(&self) -> bool {
        self.expanded && self.tab == BarTab::Tickets && self.selected_ticket().is_some()
    }
    pub(super) fn has_selected_picture(&self) -> bool {
        self.selected_id.is_some_and(|id| self.has_cached_preview(id))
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
                let tags =
                    row.labels.iter().map(|label| TagPill { key: tag_key(label), label: label.clone() }).collect();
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
    pub(super) fn has_visible_tickets(&self) -> bool {
        !self.visible_tickets().is_empty()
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

    pub(super) fn attached_logs_summary(&self) -> String {
        let count = self.attached_logs.len();
        let first = self.attached_logs.first().map_or("", String::as_str);
        if count <= 1 {
            format!("Attached log: {first}")
        } else {
            format!("Attached logs ({count}): {first}")
        }
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub(super) fn scale_label(&self) -> String {
        format!("{}%", (self.ui.ui_scale() * 100.0).round() as u32)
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
    pub(super) fn tickets_tab_label(&self) -> String {
        format!("Tickets ({})", self.tickets.len())
    }
    pub(super) fn logs_tab_label(&self) -> String {
        format!("Logs ({})", self.recent_logs.len())
    }
    pub(super) fn tab_tone(&self, tab: BarTab) -> Tone {
        if self.tab == tab {
            return Tone::Active;
        }
        if tab == BarTab::Logs {
            if self.recent_logs.iter().any(|l| l.is_error) {
                return Tone::ErrorText;
            }
            if !self.recent_logs.is_empty() {
                return Tone::Warn;
            }
            return Tone::Muted;
        }
        Tone::Neutral
    }
    pub(super) fn filter_tone(&self, filter: TicketsFilter) -> Tone {
        match filter {
            TicketsFilter::Open | TicketsFilter::All => Tone::raised_if(self.filter == filter),
            TicketsFilter::Replied => {
                if self.filter == TicketsFilter::Replied {
                    Tone::Active
                } else if self.tickets.iter().any(needs_owner_reply) {
                    Tone::Accent
                } else {
                    Tone::Muted
                }
            }
        }
    }
    pub(super) fn filter_replied_label(&self) -> String {
        let count = self.tickets.iter().filter(|row| needs_owner_reply(row)).count();
        if count > 0 {
            format!("Replied ({count})")
        } else {
            String::from("Replied")
        }
    }
    pub(super) fn paint_toggle_label(&self) -> String {
        let count = self.strokes.len();
        if count == 0 {
            String::from("Paint")
        } else {
            format!("Paint ({count})")
        }
    }
    pub(super) fn logs_attach_label(&self) -> String {
        let attached = self.attached_logs.len();
        let total = self.recent_logs.len();
        if attached > 0 {
            format!("Logs ({attached} pinned)")
        } else if total > 0 {
            format!("+ Logs ({total})")
        } else {
            String::from("+ Logs")
        }
    }
    pub(super) fn logs_attach_tone(&self) -> Tone {
        if !self.attached_logs.is_empty() {
            Tone::Mark
        } else if !self.recent_logs.is_empty() {
            Tone::Neutral
        } else {
            Tone::Muted
        }
    }
    pub(super) fn selected_resolve_label(&self) -> &'static str {
        if self.selected_ticket().is_some_and(|t| t.status == TicketStatus::Resolved) {
            "Reopen"
        } else {
            "Resolve"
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
}
