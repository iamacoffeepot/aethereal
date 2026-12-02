//! View-model items and read-only presentation helpers for [`TicketBar`].

use super::detail::{self, DetailLayout, DetailTicket};
use super::{BarTab, TicketBar, TicketsFilter};
use crate::colour::{Ink, Surface};
use crate::widgets::{Tone, tag_key};
use aethereal_link::{TicketRow, TicketStatus};
use aethereal_render::text::{Colour, Run};
use aethereal_ui::pixels::Pixels;
use aethereal_ui::prelude::*;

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

impl TicketBar {
    pub(super) fn active_bg(&self) -> Colour {
        self.surface(Surface::Raised)
    }
    pub(super) fn idle_bg(&self) -> Colour {
        self.surface(Surface::Inset)
    }
    pub(super) fn divider_border(&self) -> Border {
        self.palette.border(Ink::Divider)
    }
    pub(super) fn active_border(&self) -> Border {
        self.palette.border(Ink::Lichen)
    }
    pub(super) fn dock_justify(&self) -> Distribute {
        if self.prefs.dock_top {
            Distribute::Start
        } else {
            Distribute::End
        }
    }
    fn max_panel_width(&self) -> f32 {
        (self.ui.logical_size().x - 32.0).max(480.0)
    }
    pub(super) fn tray_width(&self) -> Length {
        let base: f32 = if self.prefs.wide {
            1500.0
        } else {
            980.0
        };
        Length::Pixels(base.min(self.max_panel_width()).round())
    }
    fn preview_width_px(&self) -> f32 {
        let base: f32 = if self.prefs.wide {
            1560.0
        } else {
            1060.0
        };
        base.min(self.max_panel_width()).round()
    }
    fn preview_img_width_px(&self) -> f32 {
        let max_img = (self.preview_width_px() * 0.56).round();
        (self.prefs.preview_height * 1.55).round().min(max_img)
    }
    /// How large the selected ticket's card is drawn.
    pub(super) fn detail_layout(&self) -> DetailLayout {
        let side = (self.preview_width_px() - self.preview_img_width_px() - 40.0).max(280.0);
        DetailLayout {
            width: Length::Pixels(self.preview_width_px()),
            image_width: Length::Pixels(self.preview_img_width_px()),
            image_height: Length::Pixels(self.prefs.preview_height.round()),
            side_width: Length::Pixels(side.round()),
            comments_height: Length::Pixels((self.prefs.preview_height - 175.0).max(96.0).round()),
        }
    }
    pub(super) fn list_max_height(&self) -> Length {
        Length::Pixels(self.prefs.tray_list_height.round())
    }
    pub(super) fn forces_screenshot(&self) -> bool {
        self.paint.has_strokes() || self.has_frozen_frame()
    }
    pub(super) fn can_draw(&self) -> bool {
        self.prefs.shows(BarTab::New) && self.paint.paints() && !self.lightbox.is_open() && self.is_capture_idle()
    }
    pub(super) fn shows_preview(&self) -> bool {
        self.prefs.shows(BarTab::Tickets) && self.selected_ticket().is_some()
    }
    pub(super) fn has_selected_picture(&self) -> bool {
        self.selected_id().is_some_and(|id| self.has_cached_preview(id))
    }
    pub(super) fn selected_picture(&self) -> Pixels {
        self.selected_id().and_then(|id| self.cached_preview(id)).unwrap_or_else(detail::blank)
    }
    pub(super) fn selected_header(&self) -> String {
        self.selected_ticket().map(detail::header).unwrap_or_default()
    }
    /// What the selected ticket's card shows of it.
    pub(super) fn detail_ticket(&self) -> DetailTicket {
        self.selected_ticket().map(|row| DetailTicket::of(row, self.cached_preview(row.id))).unwrap_or_default()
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
                    selected: self.selected_id() == Some(row.id),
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

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub(super) fn scale_label(&self) -> String {
        format!("{}%", (self.ui.ui_scale() * 100.0).round() as u32)
    }

    pub(super) fn collapsed_runs(&self) -> Vec<Run> {
        let open = self.tickets.iter().filter(|t| t.status != TicketStatus::Resolved).count();
        let err_count = self.logs.errors();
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
        format!("Logs ({})", self.logs.len())
    }
    pub(super) fn tab_tone(&self, tab: BarTab) -> Tone {
        if self.prefs.tab == tab {
            return Tone::Active;
        }
        if tab == BarTab::Logs {
            if self.logs.errors() > 0 {
                return Tone::ErrorText;
            }
            if !self.logs.is_empty() {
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
}
