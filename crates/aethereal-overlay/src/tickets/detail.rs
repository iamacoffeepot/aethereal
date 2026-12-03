//! [`DetailCard`], a part (ADR-0056: Parts) that shows one ticket and edits it: its screenshot, which magnifies; its
//! tags and text, saved together; its status, resolved or reopened; a delete that asks first; and its comments, with a
//! reply. Its holder keeps one while a ticket is selected, so closing it drops every edit at once.

use super::styles::{
    comments_box, mono_accent, preview_card, preview_image_btn, preview_img_col, preview_picture, preview_shell,
    preview_side,
};
use aethereal_data::Plain;
use aethereal_lattice::controls::{ChromeButton, GripBar, InputBox, Tone};
use aethereal_lattice::controls::{
    ConfirmButton, ConfirmButtonProps, Confirmed, TagEditor, TagEditorOut, TagEditorProps,
};
use aethereal_lattice::palette::{Ink, Palette};
use aethereal_lattice::styles::{full_width, mono_small, mono_wrap_small, row_bar, row_between};
use aethereal_link::{TicketRow, TicketStatus};
use aethereal_ui::Axis;
use aethereal_ui::pixels::Pixels;
use aethereal_ui::prelude::*;
use core::mem;

/// What a [`DetailCard`] hands up to its holder.
#[derive(Debug, Clone, PartialEq)]
pub enum DetailOut {
    /// Its grip was dragged this far down the screen.
    Resize(f32),
    /// Magnify the screenshot.
    Magnify,
    /// Close the card.
    Close,
    /// Save the tags and text as edited.
    Save,
    /// Resolve the ticket, or reopen it.
    ToggleResolved,
    /// Delete the ticket, which the owner confirmed.
    Delete,
    /// Send the reply drafted.
    Reply,
    /// What its tag editor handed up.
    Tags(TagEditorOut),
}

/// One comment on the ticket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentItem {
    pub index: u32,
    pub author: String,
    pub body: Str,
}

/// What the card shows of its ticket, read from the ticket's row and its screenshot, when it has one in hand.
#[derive(Debug, Clone, PartialEq)]
pub struct DetailTicket {
    pub header: Str,
    pub has_picture: bool,
    pub picture: Pixels,
    pub placeholder: Str,
    pub has_logs: bool,
    pub logs_summary: Str,
    pub resolve_label: Str,
    pub comments: Vec<CommentItem>,
}

impl Default for DetailTicket {
    fn default() -> Self {
        Self {
            header: Str::empty(),
            has_picture: false,
            picture: blank(),
            placeholder: Str::empty(),
            has_logs: false,
            logs_summary: Str::empty(),
            resolve_label: Str::from_static("Resolve"),
            comments: Vec::new(),
        }
    }
}

impl DetailTicket {
    /// What the card shows of `row`, with its screenshot `picture` when it is in hand.
    #[must_use]
    pub fn of(row: &TicketRow, picture: Option<Pixels>) -> Self {
        let logs = &row.context.recent_logs;
        let first = logs.first().map_or("", String::as_str);
        let logs_summary = match logs.len() {
            0 | 1 => Str::from_args(format_args!("Log: {first}")),
            count => Str::from_args(format_args!("Logs ({count}): {first}")),
        };
        let placeholder = match row.image_bytes {
            0 => "(text / log ticket)",
            _ => "Loading screenshot...",
        };
        let resolve_label = match row.status {
            TicketStatus::Resolved => "Reopen",
            TicketStatus::Open | TicketStatus::InProgress => "Resolve",
        };
        let comments = (0..)
            .zip(&row.comments)
            .map(|(index, comment)| CommentItem {
                index,
                author: comment.author.clone(),
                body: Str::copy_str(&comment.body),
            })
            .collect();

        Self {
            header: header(row),
            has_picture: picture.is_some(),
            picture: picture.unwrap_or_else(blank),
            placeholder: Str::from_static(placeholder),
            has_logs: !logs.is_empty(),
            logs_summary,
            resolve_label: Str::from_static(resolve_label),
            comments,
        }
    }
}

/// How large the card is drawn, worked out by its holder from the screen and the owner's prefs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DetailLayout {
    pub width: Length,
    pub image_width: Length,
    pub image_height: Length,
    pub side_width: Length,
    pub comments_height: Length,
}

/// The heading of `row`'s card and of its magnified screenshot: its number, status, size, markup, and logs.
#[must_use]
pub fn header(row: &TicketRow) -> Str {
    Str::from_args(format_args!(
        "#{} · {} · {}x{} · {} markup · {} logs",
        row.id,
        row.status.as_str(),
        row.width,
        row.height,
        row.context.markup.len(),
        row.context.recent_logs.len()
    ))
}

/// A transparent pixel, drawn where no picture is in hand.
#[must_use]
pub fn blank() -> Pixels {
    Pixels::new(1, 1, vec![0, 0, 0, 0]).expect("1x1 fallback pixel")
}

/// One ticket, shown and edited.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.overlay.ticket_detail")]
pub struct DetailCard {
    id: u64,
    tags: TagEditor,
    body: String,
    reply_draft: String,
    confirm_delete: ConfirmButton,
}

aethereal_ui::part! { DetailCard, (palette: Palette, ticket: DetailTicket, layout: DetailLayout) -> DetailOut,
    Column {
        style: preview_shell(&palette) { width: layout.width },
        GripBar { palette: palette, axis: Axis::Column, change => self.resize() }
        Row { style: preview_card,
            Column { style: preview_img_col,
                Button {
                    style: preview_image_btn(&palette) { width: layout.image_width, height: layout.image_height },
                    click => self.magnify(),
                    Picture { show: ticket.has_picture, style: preview_picture, pixels: ticket.picture, fit: PictureFit::ScaleDown }
                    Text { show: !ticket.has_picture, style: mono_small(&palette, Ink::Dim), text: ticket.placeholder }
                }
                Text { show: ticket.has_picture, style: mono_small(&palette, Ink::Dim), "Click image to magnify" }
            }
            Column { style: preview_side { width: layout.side_width },
                Row { style: row_between,
                    Text { style: mono_accent(&palette, Ink::Lichen) { font_size: 13.0 }, text: ticket.header }
                    Row { style: row_bar,
                        ChromeButton { show: ticket.has_picture, palette: palette, tone: Tone::Neutral, click => self.magnify(), "Magnify" }
                        ChromeButton { palette: palette, tone: Tone::Neutral, click => self.close(), "Close" }
                    }
                }

                Row { style: row_bar { width: Length::Share(1.0) },
                    Text { style: mono_small(&palette, Ink::Dim), "Tags:" }
                    self.tags: TagEditor { palette: palette, out => self.tagged() }
                }

                InputBox {
                    style: full_width,
                    palette: palette,
                    text: self.body,
                    most_lines: 8,
                    enter: Enter::Submits,
                    change => |text| self.body = text,
                    submit => self.save(),
                    blur: Raises::Nothing,
                }
                Text { show: ticket.has_logs, style: mono_small(&palette, Ink::Mark), text: ticket.logs_summary }
                Row { style: row_between,
                    Row { style: row_bar,
                        ChromeButton { palette: palette, tone: Tone::Active, click => self.save(), "Save Changes" }
                        ChromeButton { palette: palette, tone: Tone::Neutral, click => self.toggle_resolved(), text: ticket.resolve_label }
                    }
                    self.confirm_delete: ConfirmButton {
                        palette: palette,
                        label: "Delete",
                        confirm_label: "Confirm Delete",
                        out => self.delete(),
                    }
                }
                Scroll { ..,
                    style: comments_box(&palette) { height: layout.comments_height, grow: 1.0 },
                    keeps: Keeps::End,
                    items: ticket.comments as c key c.index,
                    Row { style: row_bar { width: Length::Share(1.0) },
                        Text { style: mono_accent(&palette, Ink::Label), "{c.author}:" }
                        Text { style: mono_wrap_small(&palette, Ink::Text), text: c.body }
                    }
                }
                Row { style: row_bar { width: Length::Share(1.0) },
                    InputBox {
                        palette: palette,
                        text: self.reply_draft,
                        most_lines: 1,
                        enter: Enter::Submits,
                        change => |text| self.reply_draft = text,
                        submit => self.reply(),
                        blur: Raises::Nothing,
                    }
                    ChromeButton { palette: palette, tone: Tone::Neutral, click => self.reply(), "Reply" }
                }
            }
        }
    }
}

#[aethereal_ui::events]
#[allow(clippy::unused_self, reason = "a method a part's event calls takes the part")]
impl DetailCard {
    const fn resize(&mut self, by: f32) -> DetailOut {
        DetailOut::Resize(by)
    }

    const fn magnify(&mut self) -> DetailOut {
        DetailOut::Magnify
    }

    const fn close(&mut self) -> DetailOut {
        DetailOut::Close
    }

    const fn save(&mut self) -> DetailOut {
        DetailOut::Save
    }

    const fn toggle_resolved(&mut self) -> DetailOut {
        DetailOut::ToggleResolved
    }

    const fn delete(&mut self, _: Confirmed) -> DetailOut {
        DetailOut::Delete
    }

    const fn reply(&mut self) -> DetailOut {
        DetailOut::Reply
    }

    fn tagged(&mut self, out: TagEditorOut) -> DetailOut {
        DetailOut::Tags(out)
    }
}

impl DetailCard {
    /// A card for the ticket `id`, tagged `labels` and reading `body`, with no reply drafted.
    #[must_use]
    pub fn open(id: u64, labels: Vec<String>, body: String) -> Self {
        let mut tags = TagEditor::default();
        tags.set_tags(labels);

        Self { id, tags, body, reply_draft: String::new(), confirm_delete: ConfirmButton::default() }
    }

    /// This card no longer asking to confirm a delete, as a move leaves it.
    #[must_use]
    pub fn settled(mut self) -> Self {
        self.confirm_delete.reset();

        self
    }

    /// The ticket it shows.
    #[must_use]
    pub const fn id(&self) -> u64 {
        self.id
    }

    /// Adds the tags typed into its tag editor's unsubmitted input: each tag typed.
    pub fn commit_tags(&mut self) -> Vec<String> {
        self.tags.commit_draft()
    }

    /// The tags chosen.
    #[must_use]
    pub fn labels(&self) -> Vec<String> {
        self.tags.tags().to_vec()
    }

    /// The text as edited.
    #[must_use]
    pub fn body(&self) -> String {
        self.body.clone()
    }

    /// The reply drafted, leaving none.
    pub fn take_reply(&mut self) -> String {
        mem::take(&mut self.reply_draft)
    }
}
