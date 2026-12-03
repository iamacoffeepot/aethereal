//! View-model items and read-only presentation helpers for [`TicketBar`].

use super::detail::{self, DetailLayout, DetailTicket};
use super::{BarTab, TicketBar, TicketsFilter};
use aethereal_lattice::controls::Tone;
use aethereal_lattice::controls::tag_key;
use aethereal_lattice::palette::{Ink, Surface};
use aethereal_link::{TicketRow, TicketStatus};
use aethereal_render::text::Run;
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
    pub label: Str,
}

/// One clickable tag filter chip shown in the `Tickets` tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterTagChip {
    pub key: u64,
    pub idx: u8,
    pub label: Str,
    pub active: bool,
}

/// Compact ticket row item passed to `view!` in the `Tickets` tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TicketListItem {
    pub id: u64,
    pub selected: bool,
    pub status_tag: Str,
    pub tags: Vec<TagPill>,
    pub body: Str,
    pub has_reply_preview: bool,
    pub reply_preview: Str,
    pub meta: Str,
}

impl TicketListItem {
    /// The surface its card is drawn on: raised while it is selected.
    pub(super) const fn surface(&self) -> Surface {
        if self.selected {
            Surface::Raised
        } else {
            Surface::Inset
        }
    }

    /// The ink its card is edged in: lichen while it is selected.
    pub(super) const fn edge(&self) -> Ink {
        if self.selected {
            Ink::Lichen
        } else {
            Ink::Divider
        }
    }
}

impl TicketBar {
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
    pub(super) fn selected_header(&self) -> Str {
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
                let tags = row
                    .labels
                    .iter()
                    .map(|label| TagPill { key: tag_key(label), label: Str::copy_str(label) })
                    .collect();
                let body = if row.ticket.is_empty() {
                    Str::from_static("(visual markup only)")
                } else {
                    Str::copy_str(&row.ticket)
                };
                let (has_reply_preview, reply_preview) = match row.comments.last() {
                    Some(last) if last.author != "owner" => {
                        // The first 160 characters, borrowed where they end, so the preview is written once.
                        let cut = last.body.char_indices().nth(160).map(|(at, _)| at);
                        let snippet = &last.body[..cut.unwrap_or(last.body.len())];
                        let suffix = if cut.is_some() {
                            "…"
                        } else {
                            ""
                        };
                        (true, Str::from_args(format_args!("reply ({}): {snippet}{suffix}", last.author)))
                    }
                    _ => (false, Str::empty()),
                };
                let meta = Str::from_args(format_args!(
                    "{} markup · {} logs · {} replies",
                    row.context.markup.len(),
                    row.context.recent_logs.len(),
                    row.comments.len()
                ));
                TicketListItem {
                    id: row.id,
                    selected: self.selected_id() == Some(row.id),
                    status_tag: Str::from_static(row.status.as_str()),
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
                chips.push(FilterTagChip { key: tag_key(trimmed), idx, label: Str::copy_str(trimmed), active });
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
    pub(super) fn scale_label(&self) -> Str {
        Str::from_args(format_args!("{}%", (self.ui.ui_scale() * 100.0).round() as u32))
    }

    pub(super) fn collapsed_runs(&self) -> Vec<Run> {
        let open = self.tickets.iter().filter(|t| t.status != TicketStatus::Resolved).count();
        let err_count = self.logs.errors();
        let label = if open == 0 {
            Str::from_static("Tickets")
        } else {
            Str::from_args(format_args!("Tickets ({open})"))
        };
        let mut runs = vec![Run::new(label, self.ink(Ink::Text))];
        if err_count > 0 {
            runs.push(Run::new(Str::from_args(format_args!(" · {err_count} err")), self.ink(Ink::Error)));
        }
        runs
    }
    pub(super) fn tickets_tab_label(&self) -> Str {
        Str::from_args(format_args!("Tickets ({})", self.tickets.len()))
    }
    pub(super) fn logs_tab_label(&self) -> Str {
        Str::from_args(format_args!("Logs ({})", self.logs.len()))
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
    pub(super) fn filter_replied_label(&self) -> Str {
        let count = self.tickets.iter().filter(|row| needs_owner_reply(row)).count();
        if count > 0 {
            Str::from_args(format_args!("Replied ({count})"))
        } else {
            Str::from_static("Replied")
        }
    }
}
