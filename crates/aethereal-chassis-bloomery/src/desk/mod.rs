//! [`Desk`]: the hotel desk, the one place a person asks Bloomery for anything. Pinned on `CorkBoard` at
//! `PinLayer::Top`, its full-window box passes clicks straight through to the board beneath when no markup tool is
//! active, and hosts an inline Paint (`Pen`, `Arrow`, `Box` + 4 ink swatches), Spatial Pin (`:pin_N:`), and X-Ray
//! Element Inspector (`Alt` / toolbar button) strip directly inside the composer card.

mod canvas;
mod live;
mod marks;
mod state;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod stress_tests;
mod styles;
mod thinking;
mod thread;
mod tool_group;
mod view;

pub use aethereal_bloomery_views::{DeskRequested, PickPin, Stroke, format_attachment_badge};
pub use canvas::{DockAnchor, InspectTarget, ToolMode, dock_gutters};
pub use live::{DeskAppend, DeskCaptureTool, DeskHead, DeskLink, DeskQuery, DeskStageMedia};
pub use state::{Activity, DeskState, Placement, Submission, Visibility};
pub use thread::{ChatMessage, ChatRole, Moment, Thread};
pub use tool_group::{Reported, ToolGroup, ToolStatus};

use aethereal_actor::{
    Answered, Anywhere, Beginning, Fault, Portability, Portable, TakeOverError, Tick, Turn, Upgrade, Upgrades, actor,
};
use aethereal_data::{Bound, text};
use aethereal_lattice::icons::Icon;
use aethereal_lattice::palette::{Ink, Opacity, Palette, Surface, Theme};
use aethereal_math::Vec2;
use aethereal_mobius_acp::{AcpSessions, AcpStreamEvent};
use aethereal_mobius_journal::{Advanced, Appended, HeadIs, Journal, Staged};
use aethereal_mobius_reactor::{Reactors, ViewQueried};
use aethereal_render::frame::Frame;
use aethereal_render::pass::Interface;
use aethereal_render::text::Colour;
use aethereal_tools::{Called, Sheets, Tools};
use aethereal_ui::markdown::{Blocks, Document, Images, Prose};
use aethereal_ui::pixels::Pixels;
use aethereal_ui::prelude::*;
use aethereal_ui::{First, ItemKey, Segment};
use aethereal_window::WindowId;
use core::time::Duration;
pub use view::DeskNode;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

/// View projection for one of the thinking row's pulsing dots.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThinkingDot {
    pub place: u64,
    pub colour: Colour,
}

/// View projection for one call's row inside an open tool group, and its tooltip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCallItem {
    /// Its place among its group's calls, keying its row.
    pub place: u64,
    /// What it does or did, in a person's words.
    pub label: Str,
    pub status: ToolStatus,
    pub word: Str,
    /// Its tooltip's first line: the tool as the agent named it, and how it stands.
    pub raw: Str,
    /// Its input as the agent sent it, for its tooltip.
    pub input: Str,
    pub has_input: bool,
}

/// View projection for one rendered chat row inside `view!`.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::struct_excessive_bools, reason = "view projection flags for ChatItem markup")]
pub struct ChatItem {
    pub id: u64,
    pub is_user: bool,
    pub is_partner: bool,
    pub swirling: bool,
    pub text: Rope,
    pub blocks: Blocks,
    pub attachments: Str,
    pub has_attachments: bool,
    pub time_ago: Str,
    pub exact_time: Str,
    /// Whether it is prose in a bubble: the person's turn or the agent's.
    pub is_prose: bool,
    /// Whether it is a collapsible group of the agent's tool calls.
    pub is_tools: bool,
    /// Whether it is a muted note the desk added itself.
    pub is_note: bool,
    /// Whether a tool group's list of calls shows.
    pub tools_open: bool,
    pub tools_title: Str,
    pub calls: Vec<ToolCallItem>,
}

/// Formats a compact human-readable relative age (`just now`, `14s ago`, `3m ago`, `2h ago`, `1d ago`).
fn format_time_ago(sent_secs: u64, now_secs: u64) -> Str {
    if sent_secs == 0 || now_secs == 0 {
        return text!("just now");
    }
    let diff = now_secs.saturating_sub(sent_secs);
    if diff < 10 {
        text!("just now")
    } else if diff < 60 {
        text!("{diff}s ago")
    } else if diff < 3600 {
        text!("{}m ago", diff / 60)
    } else if diff < 86_400 {
        text!("{}h ago", diff / 3600)
    } else {
        text!("{}d ago", diff / 86_400)
    }
}

/// Formats a Unix timestamp in seconds as `YYYY-MM-DD HH:MM:SS UTC` using Howard Hinnant's civil-from-days algorithm.
#[allow(
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    reason = "civil calendar arithmetic over positive Unix timestamps"
)]
fn format_exact_utc(secs: u64) -> Str {
    if secs == 0 {
        return text!("Timestamp pending");
    }
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;

    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 {
        mp + 3
    } else {
        mp - 9
    };
    let year = y + i64::from(m <= 2);

    text!("{year:04}-{m:02}-{d:02} {hour:02}:{min:02}:{sec:02} UTC")
}

/// The rows of an open tool group's calls.
fn tool_call_items(group: &ToolGroup) -> Vec<ToolCallItem> {
    (0..)
        .zip(group.calls())
        .map(|(place, call)| {
            let word = call.status().word();
            ToolCallItem {
                place,
                label: call.label(),
                status: call.status(),
                word: Str::from_static(word),
                raw: text!("{} · {word}", call.raw()),
                input: call.input().clone(),
                has_input: !call.input().is_empty(),
            }
        })
        .collect()
}

/// Fast, unobtrusive tooltip hover delay.
const TIP_DELAY: Duration = Duration::from_millis(320);

/// The desk: its screen, Bloom's palette, what it shows and holds, active paint/picker/inspect markup, and program time.
#[derive(Bound, Portability)]
#[kind(name = "bloomery.desk")]
pub struct Desk {
    pub(crate) ui: Screen,
    palette: Palette,
    state: DeskState,
    /// The program's time as the latest `Tick` told it, driving the swirling cherry blossom stamp while waiting.
    now_nanos: u64,
    /// Latest host wall-clock time in whole seconds since Unix epoch for live relative chat timestamps.
    wall_now_secs: u64,
    /// Active paint, pin, or inspect mode on the full-viewport `MarkupCanvas`.
    tool: ToolMode,
    /// Selected ink swatch index (`0..4`).
    ink: u8,
    /// Committed markup strokes over the viewport (attached to the next message when sent).
    strokes: Vec<Stroke>,
    /// Redo stack for strokes undone via Ctrl+Z / Cmd+Z.
    undone_strokes: Vec<Stroke>,
    /// Live stroke currently being dragged.
    preview: Option<Stroke>,
    /// Spatial pins & inspected references attached to the next message.
    pins: Vec<PickPin>,
    /// Next pin id (`1`, `2`, …).
    next_pin: u32,
    /// Summary of attachments sent with the active waiting request (e.g. `"2 strokes · 1 pin"`).
    sent_attachments: Str,
    /// `true` = raw Markdown editing (`TextInput`); `false` = live rendered Markdown preview (`Markdown`).
    markdown_raw: bool,
    /// The conversation rendered in the scrollable column above the bar.
    thread: Thread,
    /// Incrementally parsed Markdown preview of the active composer draft.
    draft_doc: Document,
    /// Whether the scrollable chat column above the bar is currently expanded.
    chat_open: bool,
    /// `false` = rendered Markdown in chat bubbles (default); `true` = raw Markdown source.
    chat_markdown_raw: bool,
    /// Active flex-grid docking anchor for the composer bar, chat column, and collapsed stamp pill.
    anchor: DockAnchor,
    /// Live logical pointer position while dragging the top grip dimples.
    drag_pos: Option<Vec2>,
    /// Currently highlighted magnetic snap slot while dragging the top grip dimples.
    drag_target: Option<DockAnchor>,
    /// Window hosting this desk when pinned to a main frame, used for annotated-viewport screenshots.
    window: Option<WindowId>,
    /// Live connection to `Journal`, `Reactors`, `AcpSessions`, and `Tools`.
    link: DeskLink,
}

impl Desk {
    /// What it shows and holds.
    #[must_use]
    pub const fn state(&self) -> &DeskState {
        &self.state
    }

    /// Swirl phase `[0.0, 1.0)` for the cherry blossom stamp: `0.0` at rest; while Bloomery works on a request, its
    /// blossom turns one petal against its stamens and settles every 2.8 seconds ([`marks::bloom_turn`]).
    fn sakura_swirl(&self) -> f32 {
        const SWIRL_CYCLE_NANOS: u64 = 2_800_000_000;
        if !self.state.waits() {
            return 0.0;
        }
        #[allow(clippy::cast_precision_loss)]
        let phase = (self.now_nanos % SWIRL_CYCLE_NANOS) as f32 / SWIRL_CYCLE_NANOS as f32;

        phase
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    fn tip_delay(&self) -> Duration {
        TIP_DELAY
    }

    fn submit_colour(&self) -> Colour {
        if self.ready_to_send() {
            self.palette.surface(Surface::Raised)
        } else {
            Colour::opaque(0.240, 0.115, 0.178)
        }
    }

    fn tool_icon_colour(&self, active: bool) -> Colour {
        if active {
            self.palette.surface(Surface::Raised)
        } else {
            self.palette.ink(Ink::Dim)
        }
    }

    fn pen_colour(&self) -> Colour {
        self.tool_icon_colour(self.tool == ToolMode::Pen)
    }

    fn arrow_colour(&self) -> Colour {
        self.tool_icon_colour(self.tool == ToolMode::Arrow)
    }

    fn box_colour(&self) -> Colour {
        self.tool_icon_colour(self.tool == ToolMode::Box)
    }

    fn pick_colour(&self) -> Colour {
        self.tool_icon_colour(self.tool == ToolMode::Pick)
    }

    fn inspect_colour(&self) -> Colour {
        self.tool_icon_colour(self.is_inspect())
    }

    fn fold_colour(&self) -> Colour {
        self.palette.ink(Ink::Dim)
    }

    /// The fold chevron of a tool group's header: in the text's own ink, so it reads as clearly as the words beside it.
    fn chevron_colour(&self) -> Colour {
        self.palette.ink(Ink::Text)
    }

    fn grip_colour(&self) -> Colour {
        self.palette.ink(Ink::Divider)
    }

    fn grip_hover_colour(&self) -> Colour {
        self.palette.ink(Ink::Dim)
    }

    fn shows_chat_above(&self) -> bool {
        self.shows_chat() && !self.anchor.chat_below()
    }

    fn shows_chat_below(&self) -> bool {
        self.shows_chat() && self.anchor.chat_below()
    }

    fn card_width(&self) -> f32 {
        let size = self.ui.logical_size();
        if size.x > 100.0 {
            let (gx, _, _) = dock_gutters(size.x, size.y);
            gx.mul_add(-2.0, size.x).clamp(320.0, 580.0)
        } else {
            580.0
        }
    }

    fn ready_to_send(&self) -> bool {
        self.state.has_draft() || self.has_markup()
    }

    fn has_markup(&self) -> bool {
        !self.strokes.is_empty() || !self.pins.is_empty()
    }

    fn paint_open(&self) -> bool {
        self.tool.is_paint()
    }

    fn paint_closed(&self) -> bool {
        !self.tool.is_paint()
    }

    fn is_pen(&self) -> bool {
        self.tool == ToolMode::Pen
    }

    fn is_arrow(&self) -> bool {
        self.tool == ToolMode::Arrow
    }

    fn is_box(&self) -> bool {
        self.tool == ToolMode::Box
    }

    fn is_pick(&self) -> bool {
        self.tool == ToolMode::Pick
    }

    /// Active tool taking momentary Hold-`Alt` inspection into account (button toggles `self.tool`, holding `Alt`
    /// activates `ToolMode::Inspect` for as long as `Alt` is held down).
    fn effective_tool(&self) -> ToolMode {
        if self.ui.held().alt {
            ToolMode::Inspect
        } else {
            self.tool
        }
    }

    fn is_inspect(&self) -> bool {
        self.effective_tool() == ToolMode::Inspect
    }

    fn ink_is_0(&self) -> bool {
        self.ink == 0
    }

    fn ink_is_1(&self) -> bool {
        self.ink == 1
    }

    fn ink_is_2(&self) -> bool {
        self.ink == 2
    }

    fn ink_is_3(&self) -> bool {
        self.ink == 3
    }

    fn shows_chat(&self) -> bool {
        self.state.placement() == Placement::Docked && !self.thread.is_empty()
    }

    fn shows_chat_scroll(&self) -> bool {
        self.shows_chat() && self.chat_open
    }

    fn chat_max_height(&self) -> f32 {
        let vh = self.ui.logical_size().y;
        if vh > 100.0 {
            (vh * 0.44).clamp(220.0, 520.0)
        } else {
            360.0
        }
    }

    fn chat_toggle_label(&self) -> String {
        if self.chat_open {
            String::from("Hide chat")
        } else {
            let n = self.thread.len();
            if n == 1 {
                String::from("Show chat (1)")
            } else {
                format!("Show chat ({n})")
            }
        }
    }

    fn msg_swirl(&self, active: bool) -> f32 {
        if active {
            self.sakura_swirl()
        } else {
            0.0
        }
    }

    /// Synchronizes the cached incremental Markdown [`Document`] when the composer's rendered preview is active.
    fn sync_draft_doc(&mut self) {
        if !self.markdown_raw {
            self.draft_doc.set(self.state.draft());
        }
    }

    fn chat_items_above(&self) -> Vec<ChatItem> {
        if !self.shows_chat_above() || !self.shows_chat_scroll() {
            return Vec::new();
        }
        self.chat_items()
    }

    fn chat_items_below(&self) -> Vec<ChatItem> {
        if !self.shows_chat_below() || !self.shows_chat_scroll() {
            return Vec::new();
        }
        self.chat_items()
    }

    /// Whether the thinking row shows: a request is worked on and nothing has come back for it yet.
    fn shows_thinking(&self) -> bool {
        self.state.waits() && self.thread.awaits_reply()
    }

    /// The thinking row's dots: muted rose, each as strong as its place in the slow wave stands now
    /// ([`thinking::strength`]).
    fn thinking_dots(&self) -> Vec<ThinkingDot> {
        (0..thinking::DOTS)
            .map(|place| {
                let colour = Colour { alpha: thinking::strength(place, self.now_nanos), ..styles::THINKING_DOT };

                ThinkingDot { place, colour }
            })
            .collect()
    }

    /// The chevron of a tool group's header: down while its list shows, right while it is folded.
    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    fn fold_chevron(&self, open: bool) -> SvgSource {
        let chevron = if open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        };
        chevron.source()
    }

    fn chat_items(&self) -> Vec<ChatItem> {
        let reply = self.thread.reply().map(|msg| msg.id);
        self.thread.messages().iter().map(|msg| self.chat_item(msg, reply)).collect()
    }

    /// The view of `msg`, whose stamp swirls when it is `reply`, the bubble the agent's prose streams into, while
    /// Bloomery works.
    fn chat_item(&self, msg: &ChatMessage, reply: Option<u64>) -> ChatItem {
        let is_user = msg.role == ChatRole::User;
        let is_partner = msg.role == ChatRole::Partner;
        let swirling = is_partner && self.state.waits() && Some(msg.id) == reply;
        let (tools_open, tools_title, calls) = match &msg.role {
            ChatRole::Tools(group) => (group.is_expanded(), group.title(self.now_nanos), tool_call_items(group)),
            ChatRole::User | ChatRole::Partner | ChatRole::Note => (false, Str::empty(), Vec::new()),
        };
        ChatItem {
            id: msg.id,
            is_user,
            is_partner,
            swirling,
            blocks: msg.text.blocks(),
            text: msg.text.rope(),
            attachments: msg.attachments.clone(),
            has_attachments: !msg.attachments.is_empty(),
            time_ago: format_time_ago(msg.sent_wall_secs, self.wall_now_secs),
            exact_time: format_exact_utc(msg.sent_wall_secs),
            is_prose: is_user || is_partner,
            is_tools: matches!(msg.role, ChatRole::Tools(_)),
            is_note: msg.role == ChatRole::Note,
            tools_open,
            tools_title,
            calls,
        }
    }

    fn is_markdown_raw(&self) -> bool {
        self.markdown_raw
    }

    fn is_markdown_rendered(&self) -> bool {
        !self.markdown_raw
    }

    fn draft_blocks(&self) -> Blocks {
        self.draft_doc.blocks()
    }

    fn chat_is_rendered(&self) -> bool {
        !self.chat_markdown_raw
    }

    fn chat_is_raw(&self) -> bool {
        self.chat_markdown_raw
    }

    fn prose_style(&self) -> Prose {
        styles::bloom_prose(&self.palette)
    }

    /// The blossom's turn while Bloomery works on a request, at rest otherwise.
    fn bloom_angle(&self) -> f32 {
        marks::bloom_turn(self.sakura_swirl())
    }

    /// The stamens' turn: against the blossom's, so the two swirl apart and settle together.
    fn heart_angle(&self) -> f32 {
        -self.bloom_angle()
    }

    /// The blossom's turn in a partner's stamp, turning only beside the reply being waited for.
    fn msg_bloom_angle(&self, swirling: bool) -> f32 {
        marks::bloom_turn(self.msg_swirl(swirling))
    }

    /// The stamens' turn in a partner's stamp.
    fn msg_heart_angle(&self, swirling: bool) -> f32 {
        -self.msg_bloom_angle(swirling)
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    fn hero_seal(&self) -> SvgSource {
        marks::seal(true)
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    fn mini_seal(&self) -> SvgSource {
        marks::seal(false)
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    fn blossom(&self) -> SvgSource {
        marks::blossom()
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    fn stamens(&self) -> SvgSource {
        marks::stamens()
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    fn icon(&self, icon: Icon) -> SvgSource {
        icon.source()
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    fn empty_images(&self) -> Images {
        Images::default()
    }

    /// Live laid-out bounding boxes of every visible Desk control so Hold-`Alt` / `<>` Inspect can highlight and
    /// reference the bar itself (including the MD toggle, Send button, Hanko stamp, bubble, and Inspect button!).
    fn inspect_targets(&self) -> Vec<InspectTarget> {
        if !self.is_inspect() {
            return Vec::new();
        }
        let entries: &[(DeskNode, &str, &str, &str)] = &[
            (DeskNode::HeroStamp, "desk/hero_stamp", "Stack", "Centered Hanko blossom seal"),
            (DeskNode::ChatCol, "desk/chat", "Scroll", "Scrollable conversation column"),
            (DeskNode::ChatColBelow, "desk/chat", "Scroll", "Scrollable conversation column"),
            (DeskNode::ChatMdAbove, "desk/chat_md", "Button", "Toggle chat Markdown render / raw"),
            (DeskNode::ChatMdBelow, "desk/chat_md", "Button", "Toggle chat Markdown render / raw"),
            (DeskNode::ChatHideAbove, "desk/chat_hide", "Button", "Hide / show chat column"),
            (DeskNode::ChatHideBelow, "desk/chat_hide", "Button", "Hide / show chat column"),
            (DeskNode::Thinking, "desk/thinking", "Row", "Thinking indicator while the agent works"),
            (DeskNode::ThinkingBelow, "desk/thinking", "Row", "Thinking indicator while the agent works"),
            (DeskNode::Card, "desk/card", "Column", "Composer card"),
            (DeskNode::Grip, "desk/grip", "GripHandle", "Drag to snap bar on flex grid (double-click resets)"),
            (DeskNode::InputWell, "desk/input_well", "Row", "Text input well"),
            (DeskNode::Prompt, "desk/prompt", "TextInput", "Prompt input field"),
            (DeskNode::MdBtn, "desk/md_toggle", "Button", "Markdown edit / render toggle"),
            (DeskNode::PenTrigger, "desk/pen_btn", "Button", "Open paint drawer"),
            (DeskNode::PenBtn, "desk/pen_btn", "Button", "Freehand pen tool"),
            (DeskNode::ArrowBtn, "desk/arrow_btn", "Button", "Annotation arrow tool"),
            (DeskNode::BoxBtn, "desk/box_btn", "Button", "Outline box tool"),
            (DeskNode::PinBtn, "desk/pin_btn", "Button", "Spatial pin dropper"),
            (DeskNode::InspectBtn, "desk/inspect_btn", "Button", "X-ray UI / actor inspector"),
            (DeskNode::ClearBtn, "desk/clear_btn", "Button", "Clear paint & pins"),
            (DeskNode::SendBtn, "desk/send_btn", "Button", "Send prompt + attached markup"),
            (DeskNode::PillBtn, "desk/pill_btn", "Button", "Collapsed Hanko stamp pill"),
        ];
        let mut out = Vec::with_capacity(entries.len());
        for (node, id, kind, detail) in entries {
            if let Some(laid) = self.ui.laid(&node.path()) {
                let visible = laid.rect.intersection(laid.clip);
                if !visible.is_empty() {
                    out.push(InspectTarget {
                        rect: visible,
                        id: String::from(*id),
                        kind: String::from(*kind),
                        detail: String::from(*detail),
                    });
                }
            }
        }
        // Expose every visible chat bubble and partner Hanko emblem inside the active chat list!
        if self.shows_chat_scroll() {
            let list_path = if self.anchor.chat_below() {
                DeskNode::ChatColBelow.path()
            } else {
                DeskNode::ChatCol.path()
            };
            for msg in self.thread.messages() {
                let row_path = list_path.child(Segment::Item(ItemKey::new(msg.id)));
                if msg.role == ChatRole::Partner {
                    let stamp_path = row_path.child(Segment::Place(0));
                    if let Some(laid) = self.ui.laid(&stamp_path) {
                        let visible = laid.rect.intersection(laid.clip);
                        if !visible.is_empty() {
                            out.push(InspectTarget {
                                rect: visible,
                                id: format!("desk/msg_{}/stamp", msg.id),
                                kind: String::from("Stack"),
                                detail: format!("Partner emblem for message #{}", msg.id),
                            });
                        }
                    }
                }
                if let ChatRole::Tools(group) = &msg.role {
                    out.extend(self.tool_group_target(&row_path, msg.id, group));
                }
                let bubble_path = row_path.child(Segment::Place(1));
                if let Some(laid) = self.ui.laid(&bubble_path) {
                    let visible = laid.rect.intersection(laid.clip);
                    if !visible.is_empty() {
                        let (kind, role_label) = match &msg.role {
                            ChatRole::User => ("UserBubble", "User"),
                            ChatRole::Partner => ("PartnerBubble", "Partner"),
                            ChatRole::Tools(_) | ChatRole::Note => continue,
                        };
                        let preview: String = msg.text.source().chunks().flat_map(str::chars).take(28).collect();
                        let preview = preview.replace('\n', " ");
                        out.push(InspectTarget {
                            rect: visible,
                            id: format!("desk/msg_{}", msg.id),
                            kind: String::from(kind),
                            detail: format!("{role_label} #{}: {preview}", msg.id),
                        });
                    }
                }
            }
        }
        out
    }

    /// The inspect target of the tool group `group`, the message `id`, whose chat row is at `row_path`: its sheet, first
    /// in the row's third column, as `view.rs` lays it beside the stamp slot and the prose bubble, named
    /// `desk/tools_<id>` as a bubble is `desk/msg_<id>`, so it is inspected and pinned itself rather than the chat column
    /// around it. None while none of it shows.
    fn tool_group_target(&self, row_path: &KeyPath, id: u64, group: &ToolGroup) -> Option<InspectTarget> {
        let laid = self.ui.laid(&row_path.child(Segment::Place(2)).child(Segment::Place(0)))?;
        let visible = laid.rect.intersection(laid.clip);
        if visible.is_empty() {
            return None;
        }

        Some(InspectTarget {
            rect: visible,
            id: format!("desk/tools_{id}"),
            kind: String::from("ToolGroup"),
            detail: format!("Tool calls #{id}: {}", group.title(self.now_nanos)),
        })
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    fn brush_pixels(&self) -> Pixels {
        canvas::brush_disc()
    }

    fn undo_stroke(&mut self) {
        if self.preview.take().is_some() {
            return;
        }
        if let Some(last) = self.strokes.pop() {
            self.undone_strokes.push(last);
        }
    }

    fn redo_stroke(&mut self) {
        if let Some(stroke) = self.undone_strokes.pop() {
            self.strokes.push(stroke);
        }
    }

    fn focus_line(&mut self) {
        self.ui.focus(&DeskNode::Prompt.path());
    }

    /// Clears active markup strokes, pins, and drag preview once submitted or captured.
    pub(super) fn clear_submitted_markup(&mut self) {
        self.strokes.clear();
        self.pins.clear();
        self.undone_strokes.clear();
        self.preview = None;
    }

    /// Formats a concise attachment summary for strokes and pins traveling with a submitted request.
    fn format_attachments(&self) -> Str {
        format_attachment_badge(self.strokes.len(), self.pins.len(), 0)
    }
}

#[cfg(all(feature = "bundled", not(target_arch = "wasm32")))]
impl aethereal_ui::DefaultPin for Desk {
    const PIN: PinName = PinName::new("desk");
    const LAYER: aethereal_ui::PinLayer = aethereal_ui::PinLayer::Top;
    const WASM: &'static [u8] = include_bytes!(env!("AETHEREAL_BLOOMERY_WASM"));
}

impl Controls for Desk {
    const HOTKEYS: &'static [&'static str] = &["Escape", "AltLeft", "AltRight"];
    const FIRST: &'static [First] = &[First::Key("Escape"), First::Key("AltLeft"), First::Key("AltRight")];

    fn takes_every_key(&self) -> bool {
        self.tool.captures()
    }

    fn key(&mut self, _: &mut Turn<'_, Self>, key: Key) -> Result<(), Fault> {
        if key.code == "Escape" {
            self.preview = None;
            if self.tool.captures() {
                self.tool = ToolMode::None;
                self.focus_line();
            } else if self.state.visibility() == Visibility::Open {
                self.minimize();
            } else {
                self.restore();
            }
            return Ok(());
        }
        if key.held.command() {
            match key.code.as_str() {
                "KeyZ" if key.held.shift => self.redo_stroke(),
                "KeyZ" => self.undo_stroke(),
                "KeyY" => self.redo_stroke(),
                _ => {}
            }
        }

        Ok(())
    }
}

#[aethereal_ui::events]
impl Desk {
    fn typed(&mut self, text: String) {
        self.state.type_line(text);
        self.sync_draft_doc();
    }

    /// Submits the line along with any attached paint strokes and pins, clearing the canvas cleanly and showing the
    /// sent message and its attachment summary, with the thinking row beneath it until the agent answers.
    fn submitted(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let attachments = self.format_attachments();
        // Allow sending pure visual markup even if the text box is blank!
        if !self.state.has_draft() && self.has_markup() {
            self.state.type_line(String::from("(attached markup)"));
        }
        // The draft is the prompt's editing buffer: what was sent is copied out of it once, and shared from there.
        let sent_text = Str::copy_str(self.state.draft().trim());
        if self.state.submit() == Submission::Asked {
            let now_secs = turn.wall_time().secs();
            self.wall_now_secs = now_secs;
            self.draft_doc = Document::default();
            let user_id = self.thread.asked(sent_text.clone(), attachments.clone(), now_secs);
            let requested = DeskRequested {
                text: sent_text,
                strokes: self.strokes.clone(),
                pins: self.pins.clone(),
                media: Vec::new(),
            };
            self.chat_open = true;
            self.sent_attachments = attachments;
            self.tool = ToolMode::None;
            self.preview = None;
            turn.subscribe::<Tick>();
            self.submit_or_capture(user_id, requested, self.window, turn)?;
        }

        Ok(())
    }

    fn settle_focus(&mut self) {
        if self.tool.captures() || !self.markdown_raw {
            let _ = self.ui.clear_focus();
        } else {
            self.focus_line();
        }
    }

    fn open_paint(&mut self) {
        self.preview = None;
        self.tool = ToolMode::Pen;
        self.settle_focus();
    }

    fn select_pen(&mut self) {
        self.preview = None;
        self.tool = if self.tool == ToolMode::Pen {
            ToolMode::None
        } else {
            ToolMode::Pen
        };
        self.settle_focus();
    }

    fn select_arrow(&mut self) {
        self.preview = None;
        self.tool = if self.tool == ToolMode::Arrow {
            ToolMode::None
        } else {
            ToolMode::Arrow
        };
        self.settle_focus();
    }

    fn select_box(&mut self) {
        self.preview = None;
        self.tool = if self.tool == ToolMode::Box {
            ToolMode::None
        } else {
            ToolMode::Box
        };
        self.settle_focus();
    }

    fn toggle_pick(&mut self) {
        self.preview = None;
        self.tool = if self.tool == ToolMode::Pick {
            ToolMode::None
        } else {
            ToolMode::Pick
        };
        self.settle_focus();
    }

    fn toggle_inspect(&mut self) {
        self.preview = None;
        self.tool = if self.tool == ToolMode::Inspect {
            ToolMode::None
        } else {
            ToolMode::Inspect
        };
        self.settle_focus();
    }

    fn toggle_markdown(&mut self) {
        self.markdown_raw = !self.markdown_raw;
        self.sync_draft_doc();
        self.settle_focus();
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    fn link_clicked(&mut self, _: String) {}

    fn edit_markdown(&mut self) {
        self.markdown_raw = true;
        self.focus_line();
    }

    fn pick_ink_0(&mut self) {
        self.ink = 0;
        self.settle_focus();
    }

    fn pick_ink_1(&mut self) {
        self.ink = 1;
        self.settle_focus();
    }

    fn pick_ink_2(&mut self) {
        self.ink = 2;
        self.settle_focus();
    }

    fn pick_ink_3(&mut self) {
        self.ink = 3;
        self.settle_focus();
    }

    fn clear_markup(&mut self) {
        self.strokes.clear();
        self.undone_strokes.clear();
        self.preview = None;
        self.pins.clear();
        self.settle_focus();
    }

    fn toggle_chat_markdown(&mut self) {
        self.chat_markdown_raw = !self.chat_markdown_raw;
        self.settle_focus();
    }

    /// Opens or folds the tool group `id`, while its turn runs or after.
    fn toggle_tools(&mut self, id: u64) {
        self.thread.toggle_tools(id);
    }

    fn toggle_chat(&mut self) {
        self.chat_open = !self.chat_open;
        self.settle_focus();
    }

    /// Handles pointer events raised by `MarkupCanvas`: `"d/m/u:x,y"` for strokes, `"p:x,y"` for spatial pins, and
    /// `"i:x,y:target"` for X-ray element references!
    #[allow(
        clippy::too_many_lines,
        clippy::needless_pass_by_value,
        reason = "aethereal_ui::events passes owned String payload"
    )]
    fn on_canvas(&mut self, payload: String) {
        let Some((kind, rest)) = payload.split_once(':') else {
            return;
        };

        if kind == "g" || kind == "gp" {
            if rest == "reset" {
                self.anchor = DockAnchor::BottomCenter;
                self.drag_pos = None;
                self.drag_target = None;
                return;
            }
            if rest == "click" {
                self.restore();
                return;
            }
            let Some((phase, coords)) = rest.split_once(':') else {
                return;
            };
            let Some((xs, ys)) = coords.split_once(',') else {
                return;
            };
            let (Ok(x), Ok(y)) = (xs.parse::<f32>(), ys.parse::<f32>()) else {
                return;
            };
            let pt = Vec2::new(x, y);
            let size = self.ui.logical_size();
            let nearest = DockAnchor::nearest(pt, size.x, size.y);
            match phase {
                "d" | "m" => {
                    self.drag_pos = Some(pt);
                    self.drag_target = Some(nearest);
                }
                "u" => {
                    self.anchor = nearest;
                    self.drag_pos = None;
                    self.drag_target = None;
                    if kind == "g" && self.state.placement() == Placement::Centered {
                        self.state.restore();
                    }
                }
                _ => {}
            }
            return;
        }

        if kind == "i" {
            let Some((coords, target)) = rest.split_once(':') else {
                return;
            };
            let Some((xs, ys)) = coords.split_once(',') else {
                return;
            };
            let (Ok(x), Ok(y)) = (xs.parse::<f32>(), ys.parse::<f32>()) else {
                return;
            };
            let id = self.next_pin.max(1);
            self.next_pin = id.saturating_add(1);
            let label = text!(":{target}:");
            self.pins.push(PickPin { id, label: label.clone(), at: Vec2::new(x, y) });
            let mut next = String::from(self.state.draft());
            if !next.is_empty() && !next.ends_with(' ') && !next.ends_with('\n') {
                next.push(' ');
            }
            next.push_str(&label);
            next.push(' ');
            self.state.type_line(next);
            self.tool = ToolMode::None;
            self.markdown_raw = true;
            self.focus_line();
            return;
        }

        let Some((xs, ys)) = rest.split_once(',') else {
            return;
        };
        let (Ok(x), Ok(y)) = (xs.parse::<f32>(), ys.parse::<f32>()) else {
            return;
        };
        let pt = Vec2::new(x, y);

        match kind {
            "p" => {
                let id = self.next_pin.max(1);
                self.next_pin = id.saturating_add(1);
                let label = text!(":pin_{id}:");
                self.pins.push(PickPin { id, label: label.clone(), at: pt });
                let mut next = String::from(self.state.draft());
                if !next.is_empty() && !next.ends_with(' ') && !next.ends_with('\n') {
                    next.push(' ');
                }
                next.push_str(&label);
                next.push(' ');
                self.state.type_line(next);
                self.tool = ToolMode::None;
                self.markdown_raw = true;
                self.focus_line();
            }
            "d" => {
                self.preview = match self.tool {
                    ToolMode::Pen => Some(Stroke::Pen { ink: self.ink, points: vec![pt] }),
                    ToolMode::Arrow => Some(Stroke::Arrow { ink: self.ink, start: pt, end: pt }),
                    ToolMode::Box => Some(Stroke::Box { ink: self.ink, start: pt, end: pt }),
                    ToolMode::None | ToolMode::Pick | ToolMode::Inspect => None,
                };
            }
            "m" => match &mut self.preview {
                Some(Stroke::Pen { points, .. }) => points.push(pt),
                Some(Stroke::Arrow { end, .. } | Stroke::Box { end, .. }) => *end = pt,
                None => {}
            },
            "u" => {
                if let Some(mut done) = self.preview.take() {
                    match &mut done {
                        Stroke::Pen { points, .. } => points.push(pt),
                        Stroke::Arrow { end, .. } | Stroke::Box { end, .. } => *end = pt,
                    }
                    self.strokes.push(done);
                    self.undone_strokes.clear();
                }
            }
            _ => {}
        }
    }

    fn minimize(&mut self) {
        self.tool = ToolMode::None;
        self.preview = None;
        self.state.minimize();
    }

    fn restore(&mut self) {
        self.state.restore();
        self.focus_line();
    }
}

#[actor(parent = Anywhere, key = u64, depends(Journal, Reactors, AcpSessions, Tools), with(aethereal_ui::screen))]
impl Desk {
    fn begin(config: PinConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let window = match config.frame {
            Frame::Main(window) => Some(window),
            Frame::Texture(_) => None,
        };
        let target = Target::of::<Interface>(config.frame);
        let ui = Screen::begin(target, config.viewport, turn)?;
        let mut desk = Self {
            ui,
            palette: Palette::of(Theme::Bloom, Opacity::Solid),
            state: DeskState::default(),
            now_nanos: 0,
            wall_now_secs: turn.wall_time().secs(),
            tool: ToolMode::None,
            ink: 0,
            strokes: Vec::new(),
            undone_strokes: Vec::new(),
            preview: None,
            pins: Vec::new(),
            next_pin: 1,
            sent_attachments: Str::empty(),
            markdown_raw: true,
            thread: Thread::default(),
            draft_doc: Document::default(),
            chat_open: true,
            chat_markdown_raw: false,
            anchor: DockAnchor::BottomCenter,
            drag_pos: None,
            drag_target: None,
            window,
            link: DeskLink::default(),
        };
        desk.focus_line();
        Self::connect_mobius(turn)?;

        Ok(desk)
    }

    #[on]
    #[allow(clippy::unnecessary_wraps, reason = "handler returns Result")]
    fn tick(&mut self, tick: Tick, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.now_nanos = tick.elapsed_nanos;
        let secs = turn.wall_time().secs();
        if secs != 0 {
            self.wall_now_secs = secs;
        }

        Ok(())
    }

    #[tell]
    fn unpin(&mut self, _: Unpin, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }

    #[tell]
    fn journal_advanced(&mut self, _: Advanced, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        Self::on_journal_advanced(turn)
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "actor handler signature returns Result")]
    fn stream_event(&mut self, event: AcpStreamEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.on_stream_event(event, turn);

        Ok(())
    }

    #[answer]
    fn head_is(&mut self, (answered, _): (Answered<HeadIs>, DeskHead), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.on_head_is(&answered, turn)
    }

    #[answer]
    fn appended(
        &mut self,
        (answered, _): (Answered<Appended>, DeskAppend),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.on_appended(&answered, turn)
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "actor handler signature returns Result")]
    fn tools_sheets(&mut self, sheets: Sheets, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.on_tools_sheets(&sheets);

        Ok(())
    }

    #[answer]
    fn capture_called(
        &mut self,
        (answered, _): (Answered<Called>, DeskCaptureTool),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.on_capture_called(answered, turn)
    }

    #[answer]
    fn media_staged(
        &mut self,
        (answered, _): (Answered<Staged>, DeskStageMedia),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.on_media_staged(&answered, turn)
    }

    #[answer]
    fn view_queried(
        &mut self,
        (answered, querying): (Answered<ViewQueried>, DeskQuery),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.on_view_queried(answered, querying, turn)
    }
}

impl Upgrades for Desk {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }

    fn take_over(old: Portable<Self>) -> Result<Self, TakeOverError> {
        let Some(ui) = old.form.ui? else {
            return Err(TakeOverError::missing("ui"));
        };

        let state = old.form.state.ok().flatten().unwrap_or_default();
        let thread = old.form.thread.ok().flatten().unwrap_or_default();
        let draft_doc = old.form.draft_doc.ok().flatten().unwrap_or_else(|| Document::new(state.draft()));

        Ok(Self {
            ui,
            palette: Palette::of(Theme::Bloom, Opacity::Solid),
            state,
            now_nanos: old.form.now_nanos?.unwrap_or(0),
            wall_now_secs: old.form.wall_now_secs.ok().flatten().unwrap_or(0),
            tool: old.form.tool.ok().flatten().unwrap_or_default(),
            ink: old.form.ink.ok().flatten().unwrap_or(0),
            strokes: old.form.strokes.ok().flatten().unwrap_or_default(),
            undone_strokes: old.form.undone_strokes.ok().flatten().unwrap_or_default(),
            preview: None,
            pins: old.form.pins.ok().flatten().unwrap_or_default(),
            next_pin: old.form.next_pin.ok().flatten().unwrap_or(1),
            sent_attachments: old.form.sent_attachments.ok().flatten().unwrap_or_default(),
            markdown_raw: old.form.markdown_raw.ok().flatten().unwrap_or(true),
            thread,
            draft_doc,
            chat_open: old.form.chat_open.ok().flatten().unwrap_or(true),
            chat_markdown_raw: old.form.chat_markdown_raw.ok().flatten().unwrap_or(false),
            anchor: old.form.anchor.ok().flatten().unwrap_or_default(),
            drag_pos: None,
            drag_target: None,
            window: old.form.window.ok().flatten().flatten(),
            link: old.form.link.ok().flatten().unwrap_or_default(),
        })
    }
}
