//! UI event handlers for [`TicketBar`], and what it does with what each of its parts hands up.

use super::composer::ComposerOut;
use super::detail::{DetailCard, DetailOut};
use super::logs::LogsOut;
use super::paint::PaintOut;
use super::{BarTab, TicketBar};
use aethereal_actor::{Fault, Turn};
use aethereal_data::Str;
use aethereal_lattice::controls::LightboxAction;
use aethereal_lattice::controls::TagEditorOut;
use aethereal_link::{TicketAction, TicketContext, TicketStatus};

#[aethereal_ui::events]
impl TicketBar {
    pub(super) fn expand(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.prefs.expanded = true;
        self.request_recent_logs(turn)
    }

    pub fn on_lightbox(&mut self, action: LightboxAction) {
        self.lightbox.apply(action);
    }

    pub(super) fn collapse(&mut self) {
        self.prefs.expanded = false;
        self.lightbox.close();
    }

    pub(super) fn show_tab(&mut self, tab: BarTab) {
        self.prefs.tab = tab;
        if tab != BarTab::Tickets {
            self.lightbox.close();
        }
        self.toast.clear();
    }

    pub(super) fn show_logs(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.prefs.tab = BarTab::Logs;
        self.lightbox.close();
        self.toast.clear();
        self.request_recent_logs(turn)
    }

    pub(super) fn refresh_logs(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.request_recent_logs(turn)
    }

    pub(super) fn select_filter_tag(&mut self, idx: u8) {
        let Some(tag) = self.filter_tag_chips().into_iter().nth(usize::from(idx)).map(|c| c.label) else {
            return;
        };
        if self.filter_tag.eq_ignore_ascii_case(&tag) {
            self.filter_tag.clear();
        } else {
            self.filter_tag = String::from(tag.as_str());
        }
    }

    pub(super) fn step_scale(&mut self, delta: f32) {
        let next = (((self.ui.ui_scale() + delta) * 4.0).round() / 4.0).clamp(1.0, 2.0);
        self.ui.set_ui_scale(next);
    }

    pub(super) fn resize_tray(&mut self, by: f32) {
        self.prefs.resize_list(by);
    }

    pub(super) fn snap_ui(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.start_freeze(turn, true);
        Ok(())
    }

    pub(super) fn toggle_pause(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_frozen() {
            self.unfreeze();
            self.toast = String::from("Unfroze live view · back to Nav mode");
            return Ok(());
        }
        self.start_freeze(turn, false);
        Ok(())
    }

    #[allow(clippy::needless_pass_by_value, reason = "view! Text event handler passes String by value")]
    pub(super) fn on_draw(&mut self, cmd: String) {
        if self.paint.on_draw(&cmd) {
            self.toast.clear();
        }
    }

    pub(super) fn painted(&mut self, out: PaintOut) {
        match out {
            PaintOut::Navigating => self.toast = String::from("Nav mode · clicks pass through to overlay & scene"),
        }
    }

    pub(super) fn composed(&mut self, turn: &mut Turn<'_, Self>, out: ComposerOut) -> Result<(), Fault> {
        match out {
            ComposerOut::Create => return self.create_ticket(turn),
            ComposerOut::TogglePaint => self.paint.toggle_open(),
            ComposerOut::ShowLogs => return self.show_logs(turn),
            ComposerOut::Typed => self.toast.clear(),
            ComposerOut::Tags(tags) => self.tags_edited(tags),
        }

        Ok(())
    }

    pub(super) fn logged(&mut self, out: LogsOut) {
        match out {
            LogsOut::Attach(idx) => {
                if let Some(entry) = self.logs.entry(idx) {
                    self.composer.toggle_log(entry.formatted());
                }
            }
            LogsOut::CreateTicket(idx) => {
                let Some(entry) = self.logs.entry(idx).cloned() else {
                    return;
                };
                self.composer.draft_from(&entry);
                self.prefs.tab = BarTab::New;
                self.toast = format!("Drafted [Bug] ticket from {} — edit or click Create Ticket", entry.actor);
            }
        }
    }

    pub(super) fn select_ticket(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        let Some(row) = self.tickets.iter().find(|t| t.id == id).cloned() else {
            return Ok(());
        };
        self.detail = Some(DetailCard::open(id, &row.labels, &row.ticket));
        self.lightbox.close();
        self.toast.clear();
        if row.image_bytes > 0 && !self.has_cached_preview(id) {
            self.send_action(turn, &TicketAction::ReadImage { id })?;
        }

        Ok(())
    }

    pub(super) fn detailed(&mut self, turn: &mut Turn<'_, Self>, out: DetailOut) -> Result<(), Fault> {
        match out {
            DetailOut::Resize(by) => self.prefs.resize_preview(by),
            DetailOut::Magnify => {
                if let Some(pixels) = self.selected_id().and_then(|id| self.cached_preview(id)) {
                    self.lightbox.open_single(self.selected_header(), pixels);
                }
            }
            DetailOut::Close => self.close_detail(),
            DetailOut::Save => return self.update_selected(turn, Edit::Save),
            DetailOut::ToggleResolved => return self.update_selected(turn, Edit::ToggleResolved),
            DetailOut::Delete => return self.delete_selected(turn),
            DetailOut::Reply => return self.send_reply(turn),
            DetailOut::Tags(tags) => self.tags_edited(tags),
        }

        Ok(())
    }
}

/// How a save from the ticket's card changes its status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edit {
    /// Keeps it.
    Save,
    /// Resolves an open ticket, and reopens a resolved one.
    ToggleResolved,
}

impl TicketBar {
    /// Remembers the tags the owner typed into either tag editor, and forgets one the owner forgot.
    fn tags_edited(&mut self, out: TagEditorOut) {
        match out {
            TagEditorOut::Added(tags) => self.remember_tags(&tags),
            TagEditorOut::Forgot(tag) => {
                self.saved_tags.retain(|saved| !saved.eq_ignore_ascii_case(&tag));
                self.refresh_tag_suggestions();
            }
        }
    }

    fn create_ticket(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.is_capture_idle() {
            return Ok(());
        }
        // Flush any unsubmitted inline tag before saving.
        let typed = self.composer.commit_tags();
        self.remember_tags(&typed);
        let vp = self.ui.viewport();
        let scale = vp.scale.max(0.001);
        let logical_width = vp.size.x / scale;
        let logical_height = vp.size.y / scale;
        let context = TicketContext {
            logical_width,
            logical_height,
            scale: vp.scale,
            paused: self.paint.is_paused(),
            engine_nanos: turn.now().nanos(),
            markup: self.paint.markup(logical_width, logical_height),
            screens_json: Str::empty(),
            upgrades_json: Str::empty(),
            recent_logs: self.composer.attached_logs().iter().map(|line| Str::copy_str(line)).collect(),
            scene_json: Str::empty(),
        };
        let labels = self.composer.labels().iter().map(|label| Str::copy_str(label)).collect();
        let body = self.composer.body(&self.paint.noted_colours());
        let include_screenshot = self.composer.include_screenshot() || self.forces_screenshot();

        self.begin_save_capture(turn, labels, body, context, include_screenshot)
    }

    /// Saves the selected ticket's tags and text, and its status as `edit` changes it.
    fn update_selected(&mut self, turn: &mut Turn<'_, Self>, edit: Edit) -> Result<(), Fault> {
        let Some(row) = self.selected_ticket().cloned() else {
            return Ok(());
        };
        let Some(detail) = &mut self.detail else {
            return Ok(());
        };
        let typed = detail.commit_tags();
        let (labels, ticket) = (detail.labels(), detail.body());
        self.remember_tags(&typed);
        let status = match (edit, row.status) {
            (Edit::Save, status) => status,
            (Edit::ToggleResolved, TicketStatus::Resolved) => TicketStatus::Open,
            (Edit::ToggleResolved, TicketStatus::Open | TicketStatus::InProgress) => TicketStatus::Resolved,
        };
        self.send_action(turn, &TicketAction::Update { id: row.id, labels, ticket, status })?;
        if edit == Edit::Save {
            self.toast = format!("Updated ticket #{}", row.id);
        }

        Ok(())
    }

    fn delete_selected(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(id) = self.selected_id() else {
            return Ok(());
        };
        self.close_detail();
        self.remove_cached_preview(id);
        self.send_action(turn, &TicketAction::Delete { id })
    }

    fn send_reply(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(detail) = &mut self.detail else {
            return Ok(());
        };
        let id = detail.id();
        let body = detail.take_reply();
        if body.trim().is_empty() {
            return Ok(());
        }

        self.send_action(turn, &TicketAction::Comment { id, body: Str::from_owned(body) })
    }
}
