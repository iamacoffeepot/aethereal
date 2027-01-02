//! Deployed typed `Inbox` Stage (`#[stage(label = "Inbox", input = HumanInbox, bundle = false)]`, Bloomery ADR-0006
//! §2.4).
//!
//! Renders `Human`'s full [`HumanInbox`] as a center Stage with filter tabs (`All`, `Pending`, `Resolved`),
//! entry cards showing sender badges, kind tags, concise notes, and fixed-position quiet hairline actions
//! (`Open`, `Done`, and `Code` for editing `human.rs`).

use crate::action::{
    InboxAction, InboxActionHearing, LoadInbox, OpenHumanCode, OpenInboxEntry, ResolveInboxEntry, SetStageTheme,
    SetStageUiScale, SubscribeInboxActions,
};
use crate::styles::{
    action_cluster, body_text, button_hover_bg, button_press_bg, card_body, card_title, chip_strip, diff_chunk_list,
    empty_card, filter_btn, filter_btn_text, flex_spacer, hairline_btn, hairline_btn_text, hairline_rule,
    inbox_toolbar, neutral_badge, neutral_badge_text, row_top, stage_root, stage_scroll, status_dot, surface_card,
    tone_pill, tone_pill_text,
};
use aethereal_actor::{
    Answered, Anywhere, Beginning, Ended, Fault, Portability, Speaks, Subscribers, Turn, Upgrades, actor, path,
};
use aethereal_bloomery_agent::{
    AgentId, ColonyBinding, ColonySnapshot, ColonyToolResult, DEFAULT_AGENT_KIND_NAME, DataLink, DataLinkPatch,
    GrantColony, HeadRef, HumanInbox, InboxEntry, InboxEntryId, InboxEntryKind, Patch, SubscribeColony,
    colony_agent_path, colony_supervisor, format_relative_path, is_human_actor_path,
};
use aethereal_bloomery_desk_ui::styles::{SabiTone, WorkbenchTheme};
use aethereal_bloomery_reactor::{
    AwaitView, Reactors, View, ViewAvailable, ViewUpdated, ViewWatched, WatchState, WatchTicket, Watched,
};
use aethereal_bloomery_stage::{OpenTarget, StageRect, ViewerTargetKind, patch_diff_blob_for_id, stage};
use aethereal_bloomery_views::{ReviewAnswer, ReviewQuery, ReviewSummary, ReviewView};
use aethereal_data::{ActorPath, Bound, Budget, Ephemeral, Kind, KindName, Plain, Str, from_bytes, text, unframe_kind};
use aethereal_files::{FileRead, Files, ReadFile};
use aethereal_render::pass::Interface;
use aethereal_ui::prelude::*;

/// Visibility filter applied inside [`InboxStage`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.inbox_stage.filter")]
pub enum InboxFilter {
    /// Show pending and resolved items together.
    #[default]
    All,
    /// Show only unresolved items waiting on the human operator.
    Pending,
    /// Show only already-resolved items.
    Resolved,
}

#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "bloomery.inbox_stage.read_ctx")]
/// Ask context for in-flight [`Files`] reads of framed [`HumanInbox`] blobs.
pub struct InboxReadCtx {
    generation: u64,
}

/// Ask context for `Watched<ReviewView>` subscriptions owned by [`InboxStage`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.inbox_stage.review_watch")]
pub struct InboxReviewWatch(WatchTicket);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.inbox_stage.await_review")]
pub struct InboxAwaitReview;

#[derive(Debug, Clone, Default, Plain)]
#[kind(name = "bloomery.inbox_stage.rect_slot")]
enum InboxRectSlot {
    #[default]
    Unset,
    Set(StageRect),
}

#[derive(Debug, Clone)]
struct AttachmentChipView {
    id: u64,
    label: Str,
}

#[derive(Debug, Clone)]
struct InboxEntryView {
    id: u64,
    entry_id: InboxEntryId,
    kind_label: Str,
    kind_tone: SabiTone,
    sender_label: Str,
    title: Str,
    body: Str,
    has_body: bool,
    unread: bool,
    resolved: bool,
    has_attachments: bool,
    attachments: Vec<AttachmentChipView>,
}

/// Deployed typed Stage for `Human`'s full [`HumanInbox`] (`bloomery.human_inbox`) (Bloomery ADR-0006 §2.4).
#[derive(Bound, Portability, Upgrades)]
#[kind(name = "bloomery.inbox_stage")]
pub struct InboxStage {
    #[upgrade(required)]
    ui: Screen,
    action_listeners: Subscribers<InboxActionHearing>,
    theme: WorkbenchTheme,
    last_dark_theme: WorkbenchTheme,
    inbox: HumanInbox,
    colony_binding: ColonyBinding,
    filter: InboxFilter,
    load_error: Str,
    active: bool,
    generation: u64,
    rect: InboxRectSlot,
    review_watch: Ephemeral<Watched<ReviewView>>,
    review_entries: Ephemeral<Vec<InboxEntry>>,
    colony_inbox: Ephemeral<HumanInbox>,
}

aethereal_ui::view! { InboxStage, ui,
    Column { style: stage_root(self.theme),
        Row {
            name: inbox_toolbar,
            style: inbox_toolbar(self.theme),
            Row { style: action_cluster,
                Button {
                    name: inbox_filter_all,
                    style: filter_btn(self.theme, self.filter == InboxFilter::All) {
                        hover_background: button_hover_bg(self.theme, false),
                        press_background: button_press_bg(self.theme, false),
                    },
                    click => self.select_all(),
                    Text { style: filter_btn_text(self.theme, self.filter == InboxFilter::All), "All" }
                }
                Button {
                    name: inbox_filter_pending,
                    style: filter_btn(self.theme, self.filter == InboxFilter::Pending) {
                        hover_background: button_hover_bg(self.theme, false),
                        press_background: button_press_bg(self.theme, false),
                    },
                    click => self.select_pending(),
                    Text { style: filter_btn_text(self.theme, self.filter == InboxFilter::Pending), "Pending" }
                }
                Button {
                    name: inbox_filter_resolved,
                    style: filter_btn(self.theme, self.filter == InboxFilter::Resolved) {
                        hover_background: button_hover_bg(self.theme, false),
                        press_background: button_press_bg(self.theme, false),
                    },
                    click => self.select_resolved(),
                    Text { style: filter_btn_text(self.theme, self.filter == InboxFilter::Resolved), "Resolved" }
                }
            }
            Column { style: flex_spacer }
            Button {
                name: inbox_code_btn,
                style: hairline_btn(self.theme, false) {
                    hover_background: button_hover_bg(self.theme, false),
                    press_background: button_press_bg(self.theme, false),
                },
                click => self.open_human_code(),
                Text { style: hairline_btn_text(self.theme, false), "Code" }
            }
        }
        Column { style: hairline_rule(self.theme) }
        Scroll { ..,
            name: inbox_entries_scroll,
            style: stage_scroll(self.theme),
            Column { show: !self.load_error.is_empty(), style: empty_card(self.theme),
                Text { style: card_title(self.theme), "Could not open inbox" }
                Text { style: body_text(self.theme), "{self.load_error}" }
            }
            Column { show: !self.has_visible_entries() && self.load_error.is_empty(), style: empty_card(self.theme),
                Text { style: card_title(self.theme), "{self.empty_title_text()}" }
                Text { style: body_text(self.theme), "Incoming patches, agent questions, and review alerts appear here." }
            }
            Column { show: self.has_visible_entries(), style: diff_chunk_list,
                items: self.visible_entry_views() as entry key entry.id,
                Column { style: surface_card(self.theme),
                    Column { style: card_body,
                        Row { style: row_top,
                            Column { show: entry.unread, style: status_dot(self.theme, SabiTone::Warn) }
                            Column { style: tone_pill(self.theme, entry.kind_tone),
                                Text { style: tone_pill_text(self.theme, entry.kind_tone), text: entry.kind_label }
                            }
                            Column { style: neutral_badge(self.theme),
                                Text { style: neutral_badge_text(self.theme), text: entry.sender_label }
                            }
                            Column { show: entry.resolved, style: tone_pill(self.theme, SabiTone::Clean),
                                Text { style: tone_pill_text(self.theme, SabiTone::Clean), "Resolved" }
                            }
                            Column { style: flex_spacer }
                            Row { style: action_cluster,
                                Button {
                                    style: hairline_btn(self.theme, false) {
                                        hover_background: button_hover_bg(self.theme, false),
                                        press_background: button_press_bg(self.theme, false),
                                    },
                                    click => self.open_entry(entry.entry_id),
                                    Text { style: hairline_btn_text(self.theme, false), "Open" }
                                }
                                Button {
                                    disabled: entry.resolved,
                                    style: hairline_btn(self.theme, entry.resolved) {
                                        hover_background: button_hover_bg(self.theme, entry.resolved),
                                        press_background: button_press_bg(self.theme, entry.resolved),
                                    },
                                    click => self.resolve_entry(entry.entry_id),
                                    Text { style: hairline_btn_text(self.theme, entry.resolved), "Done" }
                                }
                            }
                        }
                        Text { style: card_title(self.theme), text: entry.title }
                        Text { show: entry.has_body, style: body_text(self.theme), text: entry.body }
                        Row { show: entry.has_attachments, style: chip_strip,
                            items: entry.attachments as chip key chip.id,
                            Column { style: neutral_badge(self.theme),
                                Text { style: neutral_badge_text(self.theme), text: chip.label }
                            }
                        }
                    }
                }
            }
        }
    }
}

impl Controls for InboxStage {}

#[aethereal_ui::events]
impl InboxStage {
    fn select_all(&mut self) {
        self.filter = InboxFilter::All;
    }

    fn select_pending(&mut self) {
        self.filter = InboxFilter::Pending;
    }

    fn select_resolved(&mut self) {
        self.filter = InboxFilter::Resolved;
    }

    fn open_human_code(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.emit_action(&InboxAction::OpenHumanCode(OpenHumanCode), turn)
    }

    fn open_entry(&mut self, turn: &mut Turn<'_, Self>, entry_id: InboxEntryId) -> Result<(), Fault> {
        let Some(entry) = self.inbox.entry(entry_id).cloned() else {
            return Ok(());
        };
        let _ = self.inbox.mark_read(entry_id);
        let action = InboxAction::OpenEntry(OpenInboxEntry {
            entry_id: entry.id,
            kind: entry.kind,
            sender: entry.sender.clone(),
            primary_link: entry.attachments.into_iter().next(),
        });
        self.emit_action(&action, turn)?;
        stage::publish(self, turn)
    }

    fn resolve_entry(&mut self, turn: &mut Turn<'_, Self>, entry_id: InboxEntryId) -> Result<(), Fault> {
        let Some(entry) = self.inbox.entry(entry_id) else {
            return Ok(());
        };
        if entry.resolved {
            return Ok(());
        }
        let _ = self.inbox.resolve(entry_id);
        self.emit_action(&InboxAction::ResolveEntry(ResolveInboxEntry { entry_id }), turn)?;
        stage::publish(self, turn)
    }
}

impl InboxStage {
    /// Current screen state, exposed for headless `Screen::inspect` verification.
    #[must_use]
    pub const fn screen(&self) -> &Screen {
        &self.ui
    }

    /// Active visibility filter (`All`, `Pending`, or `Resolved`).
    #[must_use]
    pub const fn filter(&self) -> InboxFilter {
        self.filter
    }

    /// Active Bloomery workbench theme (`Sumi`, `Obsidian`, `Kuro`, or `Washi`).
    #[must_use]
    pub const fn theme(&self) -> WorkbenchTheme {
        self.theme
    }

    fn emit_action(&self, action: &InboxAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.action_listeners.references().is_empty() {
            turn.to(&self.action_listeners).send(action)?;
        }
        Ok(())
    }

    fn empty_title_text(&self) -> Str {
        match self.filter {
            InboxFilter::All => Str::from_static("Inbox is clear"),
            InboxFilter::Pending => Str::from_static("No pending items"),
            InboxFilter::Resolved => Str::from_static("No resolved items"),
        }
    }

    fn matches_filter(&self, entry: &InboxEntry) -> bool {
        match self.filter {
            InboxFilter::All => true,
            InboxFilter::Pending => !entry.resolved,
            InboxFilter::Resolved => entry.resolved,
        }
    }

    fn has_visible_entries(&self) -> bool {
        self.inbox.entries.iter().any(|entry| self.matches_filter(entry))
    }

    fn visible_entry_views(&self) -> Vec<InboxEntryView> {
        self.inbox
            .entries
            .iter()
            .filter(|entry| self.matches_filter(entry))
            .map(|entry| {
                let attachments: Vec<AttachmentChipView> = entry
                    .attachments
                    .iter()
                    .enumerate()
                    .map(|(index, link)| AttachmentChipView {
                        id: u64::try_from(index).unwrap_or(0).saturating_add(1),
                        label: if link.label.is_empty() {
                            Str::from_static("Attachment")
                        } else {
                            link.label.clone()
                        },
                    })
                    .collect();
                InboxEntryView {
                    id: entry.id.raw(),
                    entry_id: entry.id,
                    kind_label: Str::from_static(entry_kind_label(entry.kind)),
                    kind_tone: entry_kind_tone(entry.kind),
                    sender_label: sender_badge(&entry.sender),
                    title: if entry.title.is_empty() {
                        text!("{}", entry.id)
                    } else {
                        entry.title.clone()
                    },
                    body: entry.body.clone(),
                    has_body: !entry.body.is_empty(),
                    unread: !entry.read && !entry.resolved,
                    resolved: entry.resolved,
                    has_attachments: !attachments.is_empty(),
                    attachments,
                }
            })
            .collect()
    }
}

const fn entry_kind_label(kind: InboxEntryKind) -> &'static str {
    match kind {
        InboxEntryKind::Patch => "Patch",
        InboxEntryKind::Message => "Message",
        InboxEntryKind::CompileError => "Compile Error",
        InboxEntryKind::CircuitBreaker => "Circuit Breaker",
        InboxEntryKind::Artifact(_) => "Artifact",
    }
}

const fn entry_kind_tone(kind: InboxEntryKind) -> SabiTone {
    match kind {
        InboxEntryKind::Patch => SabiTone::Clean,
        InboxEntryKind::Message => SabiTone::Warn,
        InboxEntryKind::CompileError | InboxEntryKind::CircuitBreaker => SabiTone::Danger,
        InboxEntryKind::Artifact(_) => SabiTone::Muted,
    }
}

fn sender_badge(sender: &ActorPath) -> Str {
    if is_human_actor_path(sender) {
        return Str::from_static("Human");
    }
    let supervisor = colony_supervisor(sender);
    format_relative_path(&supervisor, sender)
}

#[aethereal_bloomery_stage::stage(label = "Inbox", input = HumanInbox, bundle = false)]
#[actor(parent = Anywhere, key = u64, with(aethereal_ui::screen), depends(Files, Reactors))]
impl InboxStage {
    fn begin(config: PinConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let ui = Screen::begin(Target::of::<Interface>(config.frame), config.viewport, turn)?;
        let mut review_watch = Watched::<ReviewView>::default();
        let _ = review_watch.watch(ReviewQuery::Summary, turn, InboxReviewWatch);
        let stage_actor = Self {
            ui,
            action_listeners: Subscribers::new(),
            theme: WorkbenchTheme::Sumi,
            last_dark_theme: WorkbenchTheme::Sumi,
            inbox: HumanInbox::new(),
            colony_binding: ColonyBinding::Unbound,
            filter: InboxFilter::All,
            load_error: Str::empty(),
            active: true,
            generation: 0,
            rect: InboxRectSlot::Unset,
            review_watch: Ephemeral::new(review_watch),
            review_entries: Ephemeral::default(),
            colony_inbox: Ephemeral::default(),
        };
        stage::begin(&stage_actor, turn)?;
        stage::begin_viewer(config.name, turn)?;
        Ok(stage_actor)
    }

    /// Subscribes a listener actor to typed [`InboxAction`] events emitted by entry and header buttons.
    #[tell]
    fn subscribe_actions(
        &mut self,
        _: SubscribeInboxActions,
        turn: &mut Turn<'_, Self, Speaks<InboxActionHearing>>,
    ) -> Result<(), Fault> {
        let _ = self.action_listeners.subscribe(turn, *turn.from());
        Ok(())
    }

    #[ended]
    fn on_listener_ended(&mut self, ended: Ended) {
        let _ = self.action_listeners.ended(&ended);
    }

    /// Loads a snapshot of `Human`'s [`HumanInbox`] into this stage.
    #[tell]
    fn load_inbox(&mut self, load: LoadInbox, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.inbox = load.inbox;
        self.load_error = Str::empty();
        stage::publish(self, turn)
    }

    #[tell]
    fn on_review_updated(&mut self, updated: ViewUpdated, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.review_watch.on_updated(&updated, turn) {
            return self.apply_review_watch(turn);
        }
        Ok(())
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
    fn on_colony_tool_result(&mut self, _: ColonyToolResult) -> Result<(), Fault> {
        Ok(())
    }

    #[answer]
    fn on_review_watched(
        &mut self,
        (answered, InboxReviewWatch(ticket)): (Answered<ViewWatched>, InboxReviewWatch),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.review_watch.on_watched(ticket, answered, turn)? {
            if matches!(self.review_watch.state(), WatchState::NotDeployed | WatchState::Faulted) {
                let _ = turn.to(path::<Reactors>(())).ask(&AwaitView { view: ReviewView::NAME }, &InboxAwaitReview);
                return Ok(());
            }
            return self.apply_review_watch(turn);
        }
        Ok(())
    }

    #[answer]
    fn on_review_available(
        &mut self,
        (answered, _): (Answered<ViewAvailable>, InboxAwaitReview),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if matches!(answered, Answered::Yes(ViewAvailable::Ready)) {
            let _ = self.review_watch.watch(ReviewQuery::Summary, turn, InboxReviewWatch);
        }
        Ok(())
    }

    #[tell]
    fn grant_colony(&mut self, granted: GrantColony, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.colony_binding = ColonyBinding::Bound(granted.colony);
        turn.to(granted.colony).send(&SubscribeColony)?;
        Ok(())
    }

    #[tell]
    fn on_colony_snapshot(&mut self, snapshot: ColonySnapshot, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        *self.colony_inbox = snapshot.inbox;
        self.rebuild_merged_inbox(turn)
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
    fn on_inbox_file_read(
        &mut self,
        (answered, ctx): (Answered<FileRead>, InboxReadCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx.generation != self.generation {
            return Ok(());
        }
        match answered {
            Answered::Yes(FileRead::Read { bytes }) => {
                let raw = turn.read(&bytes);
                match unframe_kind::<HumanInbox>(raw) {
                    Ok(payload) => match from_bytes::<HumanInbox>(payload, &mut Budget::new(1 << 20)) {
                        Ok(inbox) => {
                            self.inbox = inbox;
                            self.load_error = Str::empty();
                            stage::publish(self, turn)?;
                        }
                        Err(err) => {
                            self.load_error = text!("Invalid HumanInbox payload: {err:?}");
                        }
                    },
                    Err(err) => {
                        self.load_error = text!("Invalid HumanInbox frame: {err:?}");
                    }
                }
            }
            Answered::Yes(FileRead::Missing | FileRead::Unavailable | FileRead::Failed) => {
                self.load_error = Str::from_static("Failed to read HumanInbox file.");
            }
            Answered::No(why) => {
                self.load_error = text!("Files did not answer HumanInbox read: {why:?}");
            }
        }
        Ok(())
    }

    #[stage]
    fn title(&self) -> Str {
        Str::from_static("Inbox")
    }

    #[stage]
    fn summary(&self) -> Str {
        text!("{} pending", self.inbox.pending_count())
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
            Some(value) => InboxRectSlot::Set(value),
            None => InboxRectSlot::Unset,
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
            self.load_error = Str::from_static("Inbox stage expects a framed HumanInbox file.");
            return Ok(());
        }
        let read = ReadFile { mount: open.mount, path: open.path };
        turn.to(path::<Files>(())).ask(&read, &InboxReadCtx { generation: self.generation })?;
        Ok(())
    }
}

impl InboxStage {
    fn apply_review_watch(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let WatchState::Ready { value: ReviewAnswer::Summary(summary), .. } = self.review_watch.state() else {
            return Ok(());
        };
        *self.review_entries = inbox_entries_from_review_summary(summary);
        self.rebuild_merged_inbox(turn)
    }

    fn rebuild_merged_inbox(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut entries = self.colony_inbox.entries.clone();
        for entry in self.review_entries.iter() {
            let already_present = entry.attachments.first().is_some_and(|link| {
                entries.iter().any(|existing| existing.attachments.iter().any(|att| att.blob == link.blob))
            });
            if !already_present {
                entries.push(entry.clone());
            }
        }
        self.inbox = HumanInbox { entries };
        self.load_error = Str::empty();
        stage::publish(self, turn)
    }
}

fn inbox_entries_from_review_summary(summary: &ReviewSummary) -> Vec<InboxEntry> {
    summary
        .patches
        .iter()
        .enumerate()
        .map(|(index, patch)| {
            let sender_agent = match &patch.branch {
                HeadRef::DeskAgent(agent) => *agent,
                _ => AgentId::new(1),
            };
            let sender = colony_agent_path(
                &ActorPath::new("bloomery.colony.runtime"),
                KindName::new(DEFAULT_AGENT_KIND_NAME),
                u64::from(sender_agent.raw()),
            );
            let body = if patch.summary.is_empty() {
                patch.files_touched.clone()
            } else {
                patch.summary.clone()
            };
            InboxEntry {
                id: InboxEntryId::new((index as u64).saturating_add(1)),
                sender,
                kind: InboxEntryKind::Patch,
                title: patch.title.clone(),
                body,
                attachments: vec![DataLink {
                    kind_key: <Patch as Kind>::KEY,
                    blob: patch_diff_blob_for_id(patch.id),
                    label: text!("Patch #{}", patch.id),
                    patch: DataLinkPatch::None,
                }],
                created_at_millis: 0,
                read: false,
                resolved: false,
            }
        })
        .collect()
}
