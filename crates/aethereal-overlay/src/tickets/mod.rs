//! Standalone collapsible **Ticket Bar** (`TicketBar`) pinned on `CorkBoard` at `PinLayer::Top` above
//! [`Overlay`](crate::Overlay): work intake and tracking right inside the live engine. File text, console-error, or
//! paint-annotated tickets; capture 1:1 native-resolution snapshots (`capture_frame`); pull live console errors and
//! warnings (`read_recent`) to attach or turn into `[Bug]` tickets in one click; sync live with `aethereal-hub` via
//! [`TicketsRelay`](crate::TicketsRelay); and inspect magnified previews with retroactive editing and comments.

mod canvas;
mod composer;
mod detail;
mod events;
mod logs;
mod paint;
mod prefs;
mod present;
mod styles;
mod view;

pub use canvas::{DrawTool, PaintCanvas, SIZES, SWATCH_NAMES, SWATCHES, Stroke};
pub use prefs::{BarPrefs, BarTab};

use composer::Composer;
use detail::DetailCard;
use logs::{LogEntry, LogsTab, MAX_RECENT_LOGS, warnings_and_errors};
use paint::Paint;

use crate::colour::{Ink, Palette, Surface, Theme};
use crate::relay::{SubscribeTickets, TicketsRelay, TicketsRelaying, TicketsRelays};
use crate::widgets::{Lightbox, TagSuggestion};
use aethereal_actor::{
    Answered, Anywhere, Beginning, Fault, Level, Portability, Portable, ProtocolRef, Speaks, TakeOverError, Tick, Turn,
    Upgrade, Upgrades, actor, path,
};
use aethereal_data::{ActorPath, Bound, Budget, Ephemeral, Kind, PathSegment, Plain, from_bytes, from_json, to_json};
use aethereal_link::{TicketAction, TicketContext, TicketEvent, TicketRow};
use aethereal_render::pass::Interface;
use aethereal_render::text::Colour;
use aethereal_tools::{CallTool, Called, Caller, Output, RecentLog, Sheets, ToolSheet, Tools};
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

/// Maximum memory budget for reading a tool's input from JSON and its answer back, as JSON or decoded.
const TOOL_BYTES: usize = 512 * 1024;

/// Maximum decoded PNG previews kept in guest memory at once.
const MAX_CACHED_PREVIEWS: usize = 12;

/// Default label suggestion chips merged after labels already present on existing tickets.
const DEFAULT_LABELS: [&str; 7] = ["Bug", "Overlay", "UI", "Layout", "Tickets", "Feature", "Perf"];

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
    ContextLogs { capture_id: u64 },
    RefreshLogs,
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

/// Standalone collapsible bottom **Ticket Bar** for work intake, console-error capture, visual annotation, and
/// hub-synced ticket tracking.
#[derive(Bound, Portability)]
#[kind(name = "aether.overlay.ticket_bar")]
pub struct TicketBar {
    pub(super) ui: Screen,
    relay: RelayLink,
    sheets: Option<Sheets>,
    pub(super) palette: Palette,
    pub(super) prefs: BarPrefs,
    pub(super) paint: Paint,
    pub(super) composer: Composer,
    pub(super) logs: LogsTab,
    pub(super) tickets: Vec<TicketRow>,
    pub(super) filter: TicketsFilter,
    pub(super) filter_tag: String,
    pub(super) saved_tags: Vec<String>,
    /// The ticket selected, shown and edited, while one is.
    pub(super) detail: Option<DetailCard>,
    pub(super) lightbox: Lightbox,
    capture: CaptureStage,
    next_capture_id: u64,
    pub(super) toast: String,
    /// Decoded screenshots, dropped on a move and fetched again from the hub when next shown.
    previews: Ephemeral<BTreeMap<u64, Pixels>>,
    /// The frozen frame drawn behind [`PaintCanvas`], dropped on a move.
    frozen_frame: Ephemeral<Option<Pixels>>,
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
        let mut ui = Screen::begin(target, config.viewport, turn)?;
        ui.set_ui_scale(1.25);
        turn.to(path::<Tools>(())).send(&aethereal_tools::Subscribe)?;
        let relay_path = ActorPath::from_root(&PathSegment::new(TicketsRelay::NAME, &()));
        if let Some(relay) = turn.resolve(&relay_path).and_then(|found| turn.cast::<(SubscribeTickets,)>(found)) {
            turn.to(relay).send(&SubscribeTickets)?;
        }

        let mut bar = Self {
            ui,
            relay: RelayLink::Unlinked,
            sheets: None,
            palette: Palette::new(Theme::default()),
            prefs: BarPrefs::default(),
            paint: Paint::default(),
            composer: Composer::default(),
            logs: LogsTab::default(),
            tickets: Vec::new(),
            filter: TicketsFilter::Open,
            filter_tag: String::new(),
            saved_tags: Vec::new(),
            detail: None,
            lightbox: Lightbox::default(),
            capture: CaptureStage::Idle,
            next_capture_id: 1,
            toast: String::from("File a ticket, attach console logs, or open Paint / F10 Snap UI to annotate"),
            previews: Ephemeral::default(),
            frozen_frame: Ephemeral::default(),
        };
        bar.refresh_tag_suggestions();

        Ok(bar)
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
                if self.selected_ticket().is_none() {
                    self.close_detail();
                }
                self.refresh_tag_suggestions();
            }
            TicketEvent::Saved { ticket } => {
                let tag = if ticket.labels.is_empty() {
                    String::from("untagged")
                } else {
                    ticket.labels.join(", ")
                };
                self.toast = format!("Created ticket #{} [{tag}]", ticket.id);
                if let Some(pending) = self.previews.remove(&0) {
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
                        *self.frozen_frame = Some(pixels);
                        self.paint.freeze();
                        self.prefs.expanded = true;
                        self.prefs.tab = BarTab::New;
                        self.lightbox.close();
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
            TicketCall::ContextLogs { capture_id } => {
                if let Some(parsed) = decode_recent_logs(&answered, turn) {
                    self.logs.set_entries(parsed.clone());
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
            TicketCall::RefreshLogs => {
                if let Some(parsed) = decode_recent_logs(&answered, turn) {
                    self.logs.set_entries(parsed);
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
        let form = old.form;
        let Some(ui) = form.ui? else {
            return Err(TakeOverError::missing("ui"));
        };
        // A part carried from a version that laid it out otherwise starts afresh rather than failing the move.
        let mut paint: Paint = form.paint.ok().flatten().unwrap_or_default();
        paint.thaw();

        let mut bar = Self {
            ui,
            relay: form.relay?.unwrap_or(RelayLink::Unlinked),
            sheets: form.sheets?.unwrap_or(None),
            palette: form.palette?.unwrap_or_default(),
            prefs: form.prefs.ok().flatten().unwrap_or_default().clamped(),
            paint,
            composer: form.composer.ok().flatten().unwrap_or_default(),
            logs: form.logs.ok().flatten().unwrap_or_default(),
            tickets: form.tickets?.unwrap_or_default(),
            filter: form.filter.ok().flatten().unwrap_or(TicketsFilter::Open),
            filter_tag: form.filter_tag?.unwrap_or_default(),
            saved_tags: form.saved_tags?.unwrap_or_default(),
            detail: form.detail.ok().flatten().flatten().map(DetailCard::settled),
            lightbox: Lightbox::default(),
            capture: CaptureStage::Idle,
            next_capture_id: form.next_capture_id?.unwrap_or(1),
            toast: form.toast?.unwrap_or_default(),
            previews: Ephemeral::default(),
            frozen_frame: Ephemeral::default(),
        };
        bar.refresh_tag_suggestions();

        Ok(bar)
    }
}

impl Controls for TicketBar {
    const HOTKEYS: &'static [&'static str] = &[TOGGLE_KEY, SNAP_UI_KEY];

    fn takes_every_key(&self) -> bool {
        self.lightbox.is_open() || self.can_draw()
    }

    fn key(&mut self, turn: &mut Turn<'_, Self>, key: Key) -> Result<(), Fault> {
        if key.repeat {
            return Ok(());
        }
        match key.code.as_str() {
            TOGGLE_KEY => {
                self.prefs.expanded = !self.prefs.expanded;
                if self.prefs.expanded {
                    self.request_recent_logs(turn)?;
                } else {
                    self.lightbox.close();
                }
            }
            SNAP_UI_KEY => {
                self.start_freeze(turn, true);
            }
            "KeyZ" if key.held.command() => {
                if key.held.shift {
                    self.paint.redo();
                } else {
                    self.paint.undo();
                }
            }
            "KeyY" if key.held.command() => {
                self.paint.redo();
            }
            "Escape" => {
                if self.lightbox.is_open() {
                    self.lightbox.close();
                } else if self.is_frozen() {
                    self.unfreeze();
                    self.toast = String::from("Unfroze view · back to Nav mode");
                } else if self.paint.put_down() {
                    self.toast = String::from("Switched to Nav mode (clicks pass through)");
                }
            }
            _ => {}
        }

        Ok(())
    }
}

impl TicketBar {
    /// Offers the composer's tag editor the tags the owner saved, then those on tickets, then the defaults, each once.
    pub(super) fn refresh_tag_suggestions(&mut self) {
        let saved = self.saved_tags.iter().map(|tag| {
            let custom = !DEFAULT_LABELS.iter().any(|default| default.eq_ignore_ascii_case(tag));
            TagSuggestion { label: tag.clone(), custom }
        });
        let ticketed = self
            .tickets
            .iter()
            .flat_map(|row| &row.labels)
            .map(|tag| TagSuggestion { label: tag.clone(), custom: false });
        let defaults = DEFAULT_LABELS.iter().map(|&tag| TagSuggestion { label: String::from(tag), custom: false });
        self.composer.set_suggestions(saved.chain(ticketed).chain(defaults));
    }

    /// Remembers each of `tags` among the saved tags, newest first, and offers it.
    pub(super) fn remember_tags(&mut self, tags: &[String]) {
        for tag in tags {
            if !self.saved_tags.iter().any(|existing| existing.eq_ignore_ascii_case(tag)) {
                self.saved_tags.insert(0, tag.clone());
            }
        }
        self.refresh_tag_suggestions();
    }

    /// Starts a new ticket afresh, as one is filed, and says `toast`.
    pub(super) fn reset_compose_neutral(&mut self, toast: &str) {
        self.composer.reset();
        self.paint.reset();
        *self.frozen_frame = None;
        self.toast = String::from(toast);
    }

    /// Closes the selected ticket's card, dropping its edits, and its magnified screenshot.
    pub(super) fn close_detail(&mut self) {
        self.detail = None;
        self.lightbox.close();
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
        self.fire_context_tool(turn, "read_recent", |_| TicketCall::RefreshLogs)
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
        let Ok(encoded) = from_json(&sheet.input, json, &mut Budget::new(TOOL_BYTES)) else {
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
        let Ok(encoded) = from_json(&sheet.input, "{}", &mut Budget::new(TOOL_BYTES)) else {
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
        if self.previews.len() >= MAX_CACHED_PREVIEWS
            && let Some(&oldest) = self.previews.keys().next()
        {
            self.previews.remove(&oldest);
        }
        self.previews.insert(id, pixels);
    }

    /// The ticket selected, if one is.
    pub(super) fn selected_id(&self) -> Option<u64> {
        self.detail.as_ref().map(DetailCard::id)
    }

    /// The row of the ticket selected, if one is and it is listed.
    pub(super) fn selected_ticket(&self) -> Option<&TicketRow> {
        let id = self.selected_id()?;

        self.tickets.iter().find(|t| t.id == id)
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
        self.fire_context_tool(turn, "read_recent", |_| TicketCall::ContextLogs { capture_id })?;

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
        self.frozen_frame.is_some()
    }

    pub(super) fn frozen_picture(&self) -> Pixels {
        self.frozen_frame.clone().unwrap_or_else(|| Pixels::new(1, 1, vec![0, 0, 0, 0]).expect("1x1 fallback pixel"))
    }

    /// Whether the owner paints over a frozen frame.
    pub(super) fn is_frozen(&self) -> bool {
        self.paint.is_paused() || self.has_frozen_frame()
    }

    /// Lets go of the frozen frame and puts the paint tool down.
    pub(super) fn unfreeze(&mut self) {
        *self.frozen_frame = None;
        self.paint.unfreeze();
    }

    pub(super) fn has_cached_preview(&self, id: u64) -> bool {
        self.previews.contains_key(&id)
    }

    pub(super) fn cached_preview(&self, id: u64) -> Option<Pixels> {
        self.previews.get(&id).cloned()
    }

    pub(super) fn remove_cached_preview(&mut self, id: u64) {
        self.previews.remove(&id);
    }

    pub(super) fn surface(&self, surface: Surface) -> Colour {
        self.palette.surface(surface)
    }

    pub(super) fn ink(&self, ink: Ink) -> Colour {
        self.palette.ink(ink)
    }
}

fn decode_tool_json(answered: &Answered<Called>, output: &Output, turn: &Turn<'_, TicketBar>) -> Option<String> {
    let Answered::Yes(Called::Output(bytes)) = answered else {
        return None;
    };
    let Output::Value(schema) = output else {
        return None;
    };

    to_json(schema, turn.read(bytes), &mut Budget::new(TOOL_BYTES)).ok()
}

/// Decodes `read_recent`'s answer into its `Warn` and `Error` entries, or nothing when the call did not answer one.
fn decode_recent_logs(answered: &Answered<Called>, turn: &Turn<'_, TicketBar>) -> Option<Vec<LogEntry>> {
    let Answered::Yes(Called::Output(bytes)) = answered else {
        return None;
    };
    let recent = from_bytes::<RecentLog>(turn.read(bytes), &mut Budget::new(TOOL_BYTES)).ok()?;

    Some(warnings_and_errors(&recent))
}
