//! Standalone collapsible **Ticket Bar** (`TicketBar`) pinned on `CorkBoard` at `PinLayer::Top` above
//! [`Overlay`](crate::Overlay): work intake and tracking right inside the live engine. File text, console-error, or
//! paint-annotated tickets; capture 1:1 native-resolution snapshots (`capture_frame`); pull live console errors and
//! warnings (`read_recent`) to attach or turn into `[Bug]` tickets in one click; sync live with `aethereal-hub` via
//! [`TicketsRelay`](crate::TicketsRelay); and inspect magnified previews with retroactive editing and comments.

mod canvas;
mod events;
mod present;
mod styles;
mod view;

pub use canvas::{DrawTool, FitPicture, PaintCanvas, SIZES, SWATCH_NAMES, SWATCHES, Stroke};

use crate::colour::{Ink, Palette, Surface, Theme};
use crate::relay::{SubscribeTickets, TicketsRelay, TicketsRelaying, TicketsRelays};
use aethereal_actor::{
    Answered, Anywhere, Beginning, Fault, Level, Portability, Portable, ProtocolRef, Speaks, TakeOverError, Tick, Turn,
    Upgrade, Upgrades, actor, path,
};
use aethereal_data::{
    ActorPath, Bound, Boundary, Budget, Decode, DecodeError, Encode, EncodeError, Kind, PathSegment, Plain, Reader,
    Schema, Shape, Writer, from_json, to_json,
};
use aethereal_link::{TicketAction, TicketContext, TicketEvent, TicketRow};
use aethereal_render::pass::Interface;
use aethereal_render::text::Colour;
use aethereal_tools::{CallTool, Called, Caller, Output, Sheets, ToolSheet, Tools};
use aethereal_ui::pixels::Pixels;
use aethereal_ui::{Controls, Key, PinConfig, Screen, Target, Unpin};
use core::mem;
use core::time::Duration;
use std::collections::BTreeMap;

/// Global hotkey that expands or collapses the Ticket Bar.
const TOGGLE_KEY: &str = "F9";

/// Global hotkey that snapshots the current screen (including Ticket Bar UI) straight into Paint mode.
const SNAP_UI_KEY: &str = "F10";

/// Deadline for local engine tool calls (`capture_frame`, `read_recent`, `list_screens`, `upgrades`, `describe_scene`).
const TOOL_DEADLINE: Duration = Duration::from_secs(15);

/// Maximum memory budget for encoding/decoding JSON tool inputs and outputs.
const JSON_BUDGET: usize = 512 * 1024;

/// Maximum decoded PNG previews kept in guest memory at once.
const MAX_CACHED_PREVIEWS: usize = 12;

/// Maximum recent `Warn`/`Error` log entries surfaced in the `Logs` tab and attached to saved tickets.
const MAX_RECENT_LOGS: usize = 25;

/// Default label suggestion chips merged after labels already present on existing tickets.
const DEFAULT_LABELS: [&str; 7] = ["Bug", "Overlay", "UI", "Layout", "Tickets", "Feature", "Perf"];

/// Maximum number of label suggestion chips displayed in the composer.
const MAX_LABEL_CHIPS: usize = 8;

/// Which tab is active inside the expanded Ticket Bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.overlay.ticket_bar_tab")]
pub enum BarTab {
    New,
    Tickets,
    Logs,
}

/// Filter on the `Tickets` tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.overlay.ticket_filter")]
pub enum TicketsFilter {
    Open,
    Replied,
    All,
}

/// Whether `TicketBar` is attached to [`TicketsRelay`].
#[derive(Debug, Bound)]
enum RelayLink {
    Unlinked,
    Linked(ProtocolRef<TicketsRelaying>),
}

/// Context kept for each engine tool call issued by [`TicketBar`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.overlay.ticket_tool_call")]
pub enum TicketCall {
    CaptureFrame { capture_id: u64 },
    CaptureFreeze { capture_id: u64 },
    ContextScreens { capture_id: u64, output: Output },
    ContextUpgrades { capture_id: u64, output: Output },
    ContextScene { capture_id: u64, output: Output },
    ContextLogs { capture_id: u64, output: Output },
    RefreshLogs { output: Output },
}

/// In-flight capture sequence for saving a ticket or freezing a frame.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.overlay.ticket_capture_stage")]
enum CaptureStage {
    Idle,
    Hiding {
        capture_id: u64,
        ticks_left: u8,
        labels: Vec<String>,
        body: String,
        context: TicketContext,
        include_screenshot: bool,
    },
    Capturing {
        capture_id: u64,
        labels: Vec<String>,
        body: String,
        context: TicketContext,
    },
    HidingFreeze {
        capture_id: u64,
        ticks_left: u8,
        keep_chrome: bool,
    },
    CapturingFreeze {
        capture_id: u64,
        keep_chrome: bool,
    },
}

/// One parsed `Warn` or `Error` entry from `read_recent`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.overlay.ticket_log_entry")]
pub struct LogEntry {
    pub is_error: bool,
    pub actor: String,
    pub text: String,
}

impl LogEntry {
    /// Formatted single-line representation stored in `TicketContext.recent_logs`.
    #[must_use]
    pub fn formatted(&self) -> String {
        let level = if self.is_error {
            "ERROR"
        } else {
            "WARN"
        };
        format!("[{level}] {}: {}", self.actor, self.text)
    }
}

/// Ephemeral decoded screenshot cache dropped on upgrade/serialization and refetched lazily from the hub.
#[derive(Default)]
struct PreviewCache(BTreeMap<u64, Pixels>);

impl Schema for PreviewCache {
    const SHAPE: Shape = Shape::Tuple { elements: &[] };
}

impl<B: Boundary> Encode<B> for PreviewCache {
    fn encode(&self, _: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        Ok(())
    }
}

impl<B: Boundary> Decode<B> for PreviewCache {
    fn decode(_: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        Ok(Self::default())
    }
}

/// Ephemeral frozen frame snapshot rendered behind [`PaintCanvas`], dropped on upgrade/serialization.
#[derive(Default)]
struct FrozenFrame(Option<Pixels>);

impl Schema for FrozenFrame {
    const SHAPE: Shape = Shape::Tuple { elements: &[] };
}

impl<B: Boundary> Encode<B> for FrozenFrame {
    fn encode(&self, _: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        Ok(())
    }
}

impl<B: Boundary> Decode<B> for FrozenFrame {
    fn decode(_: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        Ok(Self::default())
    }
}

/// Standalone collapsible bottom **Ticket Bar** for work intake, console-error capture, visual annotation, and
/// hub-synced ticket tracking.
#[derive(Bound, Portability)]
#[kind(name = "aether.overlay.ticket_bar")]
#[allow(clippy::struct_excessive_bools, reason = "independent UI toggle flags on TicketBar")]
pub struct TicketBar {
    pub(super) ui: Screen,
    relay: RelayLink,
    sheets: Option<Sheets>,
    pub(super) palette: Palette,
    pub(super) expanded: bool,
    pub(super) tab: BarTab,
    pub(super) filter: TicketsFilter,
    pub(super) filter_tag: String,
    pub(super) paint_open: bool,
    pub(super) tag_input_open: bool,
    pub(super) edit_tag_input_open: bool,
    pub(super) paused: bool,
    pub(super) include_screenshot: bool,
    pub(super) lightbox_open: bool,
    pub(super) wide: bool,
    pub(super) dock_top: bool,
    pub(super) ui_scale: f32,
    pub(super) tray_list_height: f32,
    pub(super) preview_height: f32,
    pub(super) colour: u8,
    pub(super) size_idx: u8,
    pub(super) tool: DrawTool,
    pub(super) strokes: Vec<Stroke>,
    pub(super) redo_stack: Vec<Stroke>,
    pub(super) preview: Option<Stroke>,
    pub(super) labels: String,
    pub(super) tag_draft: String,
    pub(super) saved_tags: Vec<String>,
    pub(super) body: String,
    pub(super) color_notes: Vec<String>,
    pub(super) attached_logs: Vec<String>,
    pub(super) recent_logs: Vec<LogEntry>,
    pub(super) tickets: Vec<TicketRow>,
    pub(super) selected_id: Option<u64>,
    pub(super) edit_labels: String,
    pub(super) edit_tag_draft: String,
    pub(super) edit_body: String,
    pub(super) reply_draft: String,
    capture: CaptureStage,
    next_capture_id: u64,
    pub(super) toast: String,
    previews: PreviewCache,
    frozen_frame: FrozenFrame,
}

#[cfg(all(feature = "bundled", not(target_arch = "wasm32")))]
impl aethereal_ui::DefaultPin for TicketBar {
    const PIN: aethereal_ui::PinName = aethereal_ui::PinName::new("tickets");
    const LAYER: aethereal_ui::PinLayer = aethereal_ui::PinLayer::Top;
    const WASM: &'static [u8] = include_bytes!(env!("AETHEREAL_OVERLAY_WASM"));
}

#[actor(parent = Anywhere, key = u64, with(aethereal_ui::screen), depends(Tools))]
impl TicketBar {
    fn begin(config: PinConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let target = Target::of::<Interface>(config.frame);
        let ui = Screen::begin(target, config.viewport, turn)?;
        turn.to(path::<Tools>(())).send(&aethereal_tools::Subscribe)?;
        let relay_path = ActorPath::from_root(&PathSegment::new(TicketsRelay::NAME, &()));
        if let Some(relay) = turn.resolve(&relay_path).and_then(|found| turn.cast::<(SubscribeTickets,)>(found)) {
            turn.to(relay).send(&SubscribeTickets)?;
        }

        Ok(Self {
            ui,
            relay: RelayLink::Unlinked,
            sheets: None,
            palette: Palette::new(Theme::default()),
            expanded: false,
            tab: BarTab::New,
            filter: TicketsFilter::Open,
            filter_tag: String::new(),
            paint_open: false,
            tag_input_open: false,
            edit_tag_input_open: false,
            paused: false,
            include_screenshot: true,
            lightbox_open: false,
            wide: false,
            dock_top: false,
            ui_scale: 1.25,
            tray_list_height: 240.0,
            preview_height: 360.0,
            colour: 0,
            size_idx: 1,
            tool: DrawTool::Navigate,
            strokes: Vec::new(),
            redo_stack: Vec::new(),
            preview: None,
            labels: String::new(),
            tag_draft: String::new(),
            saved_tags: Vec::new(),
            body: String::new(),
            color_notes: vec![String::new(); SWATCHES.len()],
            attached_logs: Vec::new(),
            recent_logs: Vec::new(),
            tickets: Vec::new(),
            selected_id: None,
            edit_labels: String::new(),
            edit_tag_draft: String::new(),
            edit_body: String::new(),
            reply_draft: String::new(),
            capture: CaptureStage::Idle,
            next_capture_id: 1,
            toast: String::from("File a ticket, attach console logs, or open Paint / F10 Snap UI to annotate"),
            previews: PreviewCache::default(),
            frozen_frame: FrozenFrame::default(),
        })
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "handler returns Result")]
    #[allow(clippy::unused_self, reason = "handler takes &mut self")]
    fn unpin(&mut self, _: Unpin, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }

    #[tell]
    fn sheets(&mut self, sheets: Sheets, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.sheets = Some(sheets);
        self.request_recent_logs(turn)?;

        Ok(())
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "handler returns Result")]
    fn relays(&mut self, _: TicketsRelays, turn: &mut Turn<'_, Self, Speaks<TicketsRelaying>>) -> Result<(), Fault> {
        self.relay = RelayLink::Linked(*turn.from());

        Ok(())
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "handler returns Result")]
    fn ticket_event(&mut self, event: TicketEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match event {
            TicketEvent::Listed { tickets } => {
                self.tickets = tickets;
                if let Some(sel) = self.selected_id
                    && !self.tickets.iter().any(|t| t.id == sel)
                {
                    self.selected_id = None;
                    self.lightbox_open = false;
                }
            }
            TicketEvent::Saved { ticket } => {
                let tag = if ticket.labels.is_empty() {
                    String::from("untagged")
                } else {
                    ticket.labels.join(", ")
                };
                self.toast = format!("Created ticket #{} [{tag}]", ticket.id);
                if let Some(pending) = self.previews.0.remove(&0) {
                    self.cache_preview(ticket.id, pending);
                }
            }
            TicketEvent::Image { id, png } => {
                if let Ok(pixels) = Pixels::decode(turn.read(&png)) {
                    self.cache_preview(id, pixels);
                }
            }
            TicketEvent::Declined { reason } => {
                self.toast = format!("Ticket error: {reason}");
            }
        }

        Ok(())
    }

    #[on]
    fn tick(&mut self, _: Tick, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match &mut self.capture {
            CaptureStage::Hiding { capture_id, ticks_left, labels, body, context, include_screenshot } => {
                if *ticks_left > 0 {
                    *ticks_left -= 1;
                    return Ok(());
                }
                let id = *capture_id;
                let labels = mem::take(labels);
                let body = mem::take(body);
                let context = mem::take(context);
                let with_shot = *include_screenshot;
                turn.unsubscribe::<Tick>();
                self.capture = CaptureStage::Capturing { capture_id: id, labels, body, context };
                if !with_shot
                    || !self.call_json_tool(
                        turn,
                        "capture_frame",
                        r#"{"window":"0","longest":3840}"#,
                        &TicketCall::CaptureFrame { capture_id: id },
                    )?
                {
                    self.finish_capture_without_image(turn)?;
                }
            }
            CaptureStage::HidingFreeze { capture_id, ticks_left, keep_chrome } => {
                if *ticks_left > 0 {
                    *ticks_left -= 1;
                    return Ok(());
                }
                let id = *capture_id;
                let keep = *keep_chrome;
                turn.unsubscribe::<Tick>();
                self.capture = CaptureStage::CapturingFreeze { capture_id: id, keep_chrome: keep };
                if !self.call_json_tool(
                    turn,
                    "capture_frame",
                    r#"{"window":"0","longest":8192}"#,
                    &TicketCall::CaptureFreeze { capture_id: id },
                )? {
                    self.capture = CaptureStage::Idle;
                    self.toast = String::from("capture_frame unavailable for Freeze");
                }
            }
            CaptureStage::Idle | CaptureStage::Capturing { .. } | CaptureStage::CapturingFreeze { .. } => {
                turn.unsubscribe::<Tick>();
            }
        }

        Ok(())
    }

    #[answer]
    fn tool_answered(
        &mut self,
        (answered, call): (Answered<Called>, TicketCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match call {
            TicketCall::CaptureFreeze { capture_id } => {
                let stage = mem::replace(&mut self.capture, CaptureStage::Idle);
                if matches!(stage, CaptureStage::CapturingFreeze { capture_id: expected, .. } if expected == capture_id)
                {
                    if let Answered::Yes(Called::Image { png, .. }) = answered
                        && let Ok(pixels) = Pixels::decode(turn.read(&png))
                    {
                        self.frozen_frame.0 = Some(pixels);
                        self.paused = true;
                        self.expanded = true;
                        self.tab = BarTab::New;
                        self.paint_open = true;
                        self.lightbox_open = false;
                        if self.tool == DrawTool::Navigate {
                            self.tool = DrawTool::Brush;
                        }
                        self.toast =
                            String::from("Snapshot frozen — annotate freely, click Create (auto-unfreezes) or Esc");
                    } else {
                        self.toast = String::from("Could not capture snapshot to freeze");
                    }
                }
            }
            TicketCall::ContextScreens { capture_id, output } => {
                if let Some(json) = decode_tool_json(&answered, &output, turn) {
                    self.set_capture_context(capture_id, |ctx| ctx.screens_json = json);
                }
            }
            TicketCall::ContextUpgrades { capture_id, output } => {
                if let Some(json) = decode_tool_json(&answered, &output, turn) {
                    self.set_capture_context(capture_id, |ctx| ctx.upgrades_json = json);
                }
            }
            TicketCall::ContextScene { capture_id, output } => {
                if let Some(json) = decode_tool_json(&answered, &output, turn) {
                    self.set_capture_context(capture_id, |ctx| ctx.scene_json = json);
                }
            }
            TicketCall::ContextLogs { capture_id, output } => {
                if let Some(json) = decode_tool_json(&answered, &output, turn) {
                    let parsed = parse_recent_logs(&json);
                    self.recent_logs.clone_from(&parsed);
                    self.set_capture_context(capture_id, |ctx| {
                        for entry in &parsed {
                            let line = entry.formatted();
                            if !ctx.recent_logs.contains(&line) && ctx.recent_logs.len() < MAX_RECENT_LOGS {
                                ctx.recent_logs.push(line);
                            }
                        }
                    });
                }
            }
            TicketCall::RefreshLogs { output } => {
                if let Some(json) = decode_tool_json(&answered, &output, turn) {
                    self.recent_logs = parse_recent_logs(&json);
                }
            }
            TicketCall::CaptureFrame { capture_id } => {
                let stage = mem::replace(&mut self.capture, CaptureStage::Idle);
                let CaptureStage::Capturing { capture_id: expected, labels, body, context } = stage else {
                    return Ok(());
                };
                if expected != capture_id {
                    return Ok(());
                }
                match answered {
                    Answered::Yes(Called::Image { png, .. }) => {
                        let (width, height) = Pixels::decode(turn.read(&png)).map_or((0, 0), |pixels| {
                            let (w, h) = pixels.size();
                            self.cache_preview(0, pixels);
                            (w, h)
                        });
                        self.send_action(
                            turn,
                            &TicketAction::Save { labels, ticket: body, png: Some(png), width, height, context },
                        )?;
                        self.reset_compose_neutral("Creating ticket on hub...");
                    }
                    other => {
                        turn.log(Level::Warn, format_args!("capture_frame failed during ticket save: {other:?}"));
                        self.send_action(
                            turn,
                            &TicketAction::Save { labels, ticket: body, png: None, width: 0, height: 0, context },
                        )?;
                        self.reset_compose_neutral("Created text ticket (capture_frame unavailable)");
                    }
                }
            }
        }

        Ok(())
    }
}

impl Upgrades for TicketBar {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }

    fn take_over(old: Portable<Self>) -> Result<Self, TakeOverError> {
        let Some(ui) = old.form.ui? else {
            return Err(TakeOverError::missing("ui"));
        };
        let mut color_notes = old.form.color_notes?.unwrap_or_default();
        color_notes.resize(SWATCHES.len(), String::new());

        Ok(Self {
            ui,
            relay: old.form.relay?.unwrap_or(RelayLink::Unlinked),
            sheets: old.form.sheets?.unwrap_or(None),
            palette: old.form.palette?.unwrap_or_default(),
            expanded: old.form.expanded?.unwrap_or(false),
            tab: old.form.tab?.unwrap_or(BarTab::New),
            filter: old.form.filter.ok().flatten().unwrap_or(TicketsFilter::Open),
            filter_tag: old.form.filter_tag?.unwrap_or_default(),
            paint_open: old.form.paint_open?.unwrap_or(false),
            tag_input_open: old.form.tag_input_open?.unwrap_or(false),
            edit_tag_input_open: old.form.edit_tag_input_open?.unwrap_or(false),
            paused: false,
            include_screenshot: old.form.include_screenshot?.unwrap_or(true),
            lightbox_open: false,
            wide: old.form.wide?.unwrap_or(false),
            dock_top: old.form.dock_top?.unwrap_or(false),
            ui_scale: old.form.ui_scale?.unwrap_or(1.25).clamp(1.0, 2.0),
            tray_list_height: old.form.tray_list_height?.unwrap_or(240.0).clamp(120.0, 720.0),
            preview_height: old.form.preview_height?.unwrap_or(360.0).clamp(220.0, 820.0),
            colour: old.form.colour?.unwrap_or(0),
            size_idx: old.form.size_idx?.unwrap_or(1),
            tool: old.form.tool?.unwrap_or(DrawTool::Navigate),
            strokes: old.form.strokes?.unwrap_or_default(),
            redo_stack: old.form.redo_stack?.unwrap_or_default(),
            preview: old.form.preview?.unwrap_or(None),
            labels: old.form.labels?.unwrap_or_default(),
            tag_draft: old.form.tag_draft?.unwrap_or_default(),
            saved_tags: old.form.saved_tags?.unwrap_or_default(),
            body: old.form.body?.unwrap_or_default(),
            color_notes,
            attached_logs: old.form.attached_logs?.unwrap_or_default(),
            recent_logs: old.form.recent_logs?.unwrap_or_default(),
            tickets: old.form.tickets?.unwrap_or_default(),
            selected_id: old.form.selected_id?.unwrap_or(None),
            edit_labels: old.form.edit_labels?.unwrap_or_default(),
            edit_tag_draft: old.form.edit_tag_draft?.unwrap_or_default(),
            edit_body: old.form.edit_body?.unwrap_or_default(),
            reply_draft: old.form.reply_draft?.unwrap_or_default(),
            capture: CaptureStage::Idle,
            next_capture_id: old.form.next_capture_id?.unwrap_or(1),
            toast: old.form.toast?.unwrap_or_default(),
            previews: PreviewCache::default(),
            frozen_frame: FrozenFrame::default(),
        })
    }
}

impl Controls for TicketBar {
    const HOTKEYS: &'static [&'static str] = &[TOGGLE_KEY, SNAP_UI_KEY];

    fn takes_every_key(&self) -> bool {
        self.lightbox_open || self.can_draw()
    }

    fn key(&mut self, turn: &mut Turn<'_, Self>, key: Key) -> Result<(), Fault> {
        if key.repeat {
            return Ok(());
        }
        match key.code.as_str() {
            TOGGLE_KEY => {
                self.expanded = !self.expanded;
                if self.expanded {
                    self.request_recent_logs(turn)?;
                } else {
                    self.lightbox_open = false;
                }
            }
            SNAP_UI_KEY => {
                self.start_freeze(turn, true);
            }
            "KeyZ" if key.held.command() => {
                if key.held.shift {
                    self.redo_stroke();
                } else {
                    self.undo_stroke();
                }
            }
            "KeyY" if key.held.command() => {
                self.redo_stroke();
            }
            "Escape" => {
                if self.lightbox_open {
                    self.lightbox_open = false;
                } else if self.paused || self.frozen_frame.0.is_some() {
                    self.frozen_frame.0 = None;
                    self.paused = false;
                    self.tool = DrawTool::Navigate;
                    self.toast = String::from("Unfroze view · back to Nav mode");
                } else if self.tool.paints() {
                    self.tool = DrawTool::Navigate;
                    self.toast = String::from("Switched to Nav mode (clicks pass through)");
                }
            }
            _ => {}
        }

        Ok(())
    }
}

impl TicketBar {
    pub(super) fn reset_compose_neutral(&mut self, toast: &str) {
        self.body.clear();
        for entry in &mut self.color_notes {
            entry.clear();
        }
        self.attached_logs.clear();
        self.strokes.clear();
        self.redo_stack.clear();
        self.preview = None;
        self.frozen_frame.0 = None;
        self.paused = false;
        self.paint_open = false;
        self.tool = DrawTool::Navigate;
        self.toast = String::from(toast);
    }

    pub(super) fn undo_stroke(&mut self) {
        if let Some(stroke) = self.strokes.pop() {
            self.redo_stack.push(stroke);
        }
    }

    pub(super) fn redo_stroke(&mut self) {
        if let Some(stroke) = self.redo_stack.pop() {
            self.strokes.push(stroke);
        }
    }

    pub(super) fn start_freeze(&mut self, turn: &mut Turn<'_, Self>, keep_chrome: bool) {
        if !matches!(self.capture, CaptureStage::Idle) {
            return;
        }
        let capture_id = self.next_capture_id;
        self.next_capture_id += 1;
        let ticks_left = if keep_chrome {
            0
        } else {
            2
        };
        self.capture = CaptureStage::HidingFreeze { capture_id, ticks_left, keep_chrome };
        turn.subscribe::<Tick>();
    }

    pub(super) fn request_recent_logs(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.fire_context_tool(turn, "read_recent", |output| TicketCall::RefreshLogs { output })
    }

    pub(super) fn send_action(&mut self, turn: &mut Turn<'_, Self>, action: &TicketAction) -> Result<(), Fault> {
        let RelayLink::Linked(relay) = self.relay else {
            self.toast = String::from("Not linked to a hub — tickets require a linked engine");
            return Ok(());
        };
        turn.to(relay).send(action)?;

        Ok(())
    }

    fn find_sheet(&self, name: &str) -> Option<(u64, &ToolSheet)> {
        let sheets = self.sheets.as_ref()?;
        let sheet = sheets.tools.iter().find(|tool| tool.name == name)?;

        Some((sheets.revision, sheet))
    }

    fn call_json_tool(
        &self,
        turn: &mut Turn<'_, Self>,
        tool: &str,
        json: &str,
        tag: &TicketCall,
    ) -> Result<bool, Fault> {
        let Some((revision, sheet)) = self.find_sheet(tool) else {
            return Ok(false);
        };
        let Ok(encoded) = from_json(&sheet.input, json, &mut Budget::new(JSON_BUDGET)) else {
            return Ok(false);
        };
        let Ok(input) = turn.put(encoded) else {
            return Ok(false);
        };
        let due = turn.now() + TOOL_DEADLINE;
        turn.to(path::<Tools>(()))
            .within(due)
            .ask(&CallTool { tool: String::from(tool), revision, input, caller: Caller::Owner }, tag)?;

        Ok(true)
    }

    pub(super) fn fire_context_tool(
        &self,
        turn: &mut Turn<'_, Self>,
        tool: &str,
        make_tag: impl FnOnce(Output) -> TicketCall,
    ) -> Result<(), Fault> {
        let Some((revision, sheet)) = self.find_sheet(tool) else {
            return Ok(());
        };
        let output = sheet.output.clone();
        let Ok(encoded) = from_json(&sheet.input, "{}", &mut Budget::new(JSON_BUDGET)) else {
            return Ok(());
        };
        let Ok(input) = turn.put(encoded) else {
            return Ok(());
        };
        let due = turn.now() + TOOL_DEADLINE;
        turn.to(path::<Tools>(()))
            .within(due)
            .ask(&CallTool { tool: String::from(tool), revision, input, caller: Caller::Owner }, &make_tag(output))?;

        Ok(())
    }

    fn set_capture_context(&mut self, capture_id: u64, update: impl FnOnce(&mut TicketContext)) {
        match &mut self.capture {
            CaptureStage::Hiding { capture_id: id, context, .. }
            | CaptureStage::Capturing { capture_id: id, context, .. }
                if *id == capture_id =>
            {
                update(context);
            }
            CaptureStage::Idle
            | CaptureStage::Hiding { .. }
            | CaptureStage::Capturing { .. }
            | CaptureStage::HidingFreeze { .. }
            | CaptureStage::CapturingFreeze { .. } => {}
        }
    }

    fn finish_capture_without_image(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let stage = mem::replace(&mut self.capture, CaptureStage::Idle);
        let CaptureStage::Capturing { labels, body, context, .. } = stage else {
            return Ok(());
        };
        self.send_action(turn, &TicketAction::Save { labels, ticket: body, png: None, width: 0, height: 0, context })?;
        self.reset_compose_neutral("Created ticket on hub");

        Ok(())
    }

    fn cache_preview(&mut self, id: u64, pixels: Pixels) {
        if self.previews.0.len() >= MAX_CACHED_PREVIEWS
            && let Some(&oldest) = self.previews.0.keys().next()
        {
            self.previews.0.remove(&oldest);
        }
        self.previews.0.insert(id, pixels);
    }

    pub(super) fn selected_ticket(&self) -> Option<&TicketRow> {
        let id = self.selected_id?;

        self.tickets.iter().find(|t| t.id == id)
    }

    pub(super) fn active_color_indices(&self) -> Vec<u8> {
        let mut found = Vec::new();
        for stroke in &self.strokes {
            let idx = stroke.colour_idx();
            if usize::from(idx) < SWATCHES.len() && !found.contains(&idx) {
                found.push(idx);
            }
        }

        found
    }

    pub(super) fn composed_ticket_body(&self) -> String {
        let active = self.active_color_indices();
        let mut lines = Vec::new();
        let main = self.body.trim();
        if !main.is_empty() {
            lines.push(main.to_owned());
        }
        if active.len() >= 2 {
            for idx in active {
                if let Some(text) = self.color_notes.get(usize::from(idx)) {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        lines.push(format!("[{}] {trimmed}", SWATCH_NAMES[usize::from(idx)]));
                    }
                }
            }
        }

        lines.join("\n")
    }

    pub(super) fn begin_save_capture(
        &mut self,
        turn: &mut Turn<'_, Self>,
        labels: Vec<String>,
        body: String,
        context: TicketContext,
        include_screenshot: bool,
    ) -> Result<(), Fault> {
        if !matches!(self.capture, CaptureStage::Idle) {
            return Ok(());
        }
        let capture_id = self.next_capture_id;
        self.next_capture_id += 1;

        self.capture = CaptureStage::Hiding {
            capture_id,
            ticks_left: if include_screenshot {
                2
            } else {
                1
            },
            labels,
            body,
            context,
            include_screenshot,
        };
        turn.subscribe::<Tick>();

        self.fire_context_tool(turn, "list_screens", |output| TicketCall::ContextScreens { capture_id, output })?;
        self.fire_context_tool(turn, "upgrades", |output| TicketCall::ContextUpgrades { capture_id, output })?;
        self.fire_context_tool(turn, "describe_scene", |output| TicketCall::ContextScene { capture_id, output })?;
        self.fire_context_tool(turn, "read_recent", |output| TicketCall::ContextLogs { capture_id, output })?;

        Ok(())
    }

    pub(super) fn shows_chrome(&self) -> bool {
        match self.capture {
            CaptureStage::Idle => true,
            CaptureStage::HidingFreeze { keep_chrome, .. } | CaptureStage::CapturingFreeze { keep_chrome, .. } => {
                keep_chrome
            }
            CaptureStage::Hiding { include_screenshot, .. } => !include_screenshot,
            CaptureStage::Capturing { .. } => false,
        }
    }

    pub(super) fn is_capture_idle(&self) -> bool {
        matches!(self.capture, CaptureStage::Idle)
    }

    pub(super) fn has_frozen_frame(&self) -> bool {
        self.frozen_frame.0.is_some()
    }

    pub(super) fn frozen_picture(&self) -> Pixels {
        self.frozen_frame.0.clone().unwrap_or_else(|| Pixels::new(1, 1, vec![0, 0, 0, 0]).expect("1x1 fallback pixel"))
    }

    pub(super) fn clear_frozen_frame(&mut self) {
        self.frozen_frame.0 = None;
        self.paused = false;
    }

    pub(super) fn has_cached_preview(&self, id: u64) -> bool {
        self.previews.0.contains_key(&id)
    }

    pub(super) fn cached_preview(&self, id: u64) -> Option<Pixels> {
        self.previews.0.get(&id).cloned()
    }

    pub(super) fn remove_cached_preview(&mut self, id: u64) {
        self.previews.0.remove(&id);
    }

    pub(super) fn surface(&self, surface: Surface) -> Colour {
        self.palette.surface(surface)
    }

    pub(super) fn ink(&self, ink: Ink) -> Colour {
        self.palette.ink(ink)
    }

    pub(super) fn faded(&self, ink: Ink, alpha: f32) -> Colour {
        let c = self.palette.ink(ink);
        Colour { alpha: c.alpha * alpha, ..c }
    }
}

fn decode_tool_json(answered: &Answered<Called>, output: &Output, turn: &Turn<'_, TicketBar>) -> Option<String> {
    let Answered::Yes(Called::Output(bytes)) = answered else {
        return None;
    };
    let Output::Value(schema) = output else {
        return None;
    };

    to_json(schema, turn.read(bytes), &mut Budget::new(JSON_BUDGET)).ok()
}

/// Extracts `Warn` and `Error` entries from `read_recent`'s JSON output, newest first, bounded to [`MAX_RECENT_LOGS`].
fn parse_recent_logs(json: &str) -> Vec<LogEntry> {
    let mut entries = Vec::new();
    let mut cursor = 0usize;
    while let Some(rel) = json[cursor..].find("\"actor\":\"") {
        let start = cursor + rel;
        let Some((actor, after_actor)) = parse_json_str(json, start + "\"actor\":".len()) else {
            break;
        };
        let next_entry = json[after_actor..].find("\"actor\":\"").map_or(json.len(), |n| after_actor + n);
        let chunk = &json[after_actor..next_entry];
        let is_error = chunk.contains("\"level\":\"Error\"");
        let is_warn = chunk.contains("\"level\":\"Warn\"");
        if (is_error || is_warn)
            && let Some(text_rel) = chunk.find("\"text\":\"")
            && let Some((text, _)) = parse_json_str(chunk, text_rel + "\"text\":".len())
        {
            let short_actor = actor.rsplit('/').next().unwrap_or(&actor).to_owned();
            entries.push(LogEntry { is_error, actor: short_actor, text });
        }
        cursor = next_entry;
    }
    entries.reverse();
    entries.truncate(MAX_RECENT_LOGS);

    entries
}

/// Decodes a JSON string starting at the opening `"` at `json[at..]`.
fn parse_json_str(json: &str, at: usize) -> Option<(String, usize)> {
    let bytes = json.as_bytes();
    if *bytes.get(at)? != b'"' {
        return None;
    }
    let mut out = String::new();
    let mut i = at + 1;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' {
            return Some((out, i + 1));
        }
        if b == b'\\' {
            i += 1;
            let esc = *bytes.get(i)?;
            match esc {
                b'"' => out.push('"'),
                b'\\' => out.push('\\'),
                b'n' => out.push('\n'),
                b'r' => out.push('\r'),
                b't' => out.push('\t'),
                other => out.push(char::from(other)),
            }
            i += 1;
        } else {
            let ch = json[i..].chars().next()?;
            out.push(ch);
            i += ch.len_utf8();
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::parse_recent_logs;

    #[test]
    fn parses_error_and_warn_entries_newest_first() {
        let sample = r#"{"entries":[{"actor":"a/b/info:0","level":"Info","entry":{"Line":{"level":"Info","text":"ignored"}}},{"actor":"a/b/cork:1","level":"Warn","entry":{"Line":{"level":"Warn","text":"warn one"}}},{"actor":"a/b/overlay:0","level":"Error","entry":{"Line":{"level":"Error","text":"err \"two\""}}}]}"#;
        let parsed = parse_recent_logs(sample);
        assert_eq!(parsed.len(), 2);
        assert!(parsed[0].is_error);
        assert_eq!(parsed[0].actor, "overlay:0");
        assert_eq!(parsed[0].text, "err \"two\"");
        assert!(!parsed[1].is_error);
        assert_eq!(parsed[1].actor, "cork:1");
        assert_eq!(parsed[1].text, "warn one");
    }
}
