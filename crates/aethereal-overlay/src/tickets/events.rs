//! UI event handlers for [`TicketBar`].

use super::present::parse_csv_tags;
use super::{BarTab, DrawTool, SIZES, SWATCHES, Stroke, TicketBar, TicketsFilter};
use aethereal_actor::{Fault, Turn};
use aethereal_link::{TicketAction, TicketContext, TicketStatus};
use aethereal_math::Vec2;
use core::mem;

#[aethereal_ui::events]
impl TicketBar {
    pub(super) fn expand(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.expanded = true;
        self.request_recent_logs(turn)
    }

    pub(super) fn collapse(&mut self) {
        self.expanded = false;
        self.lightbox_open = false;
    }

    pub(super) fn show_tab(&mut self, tab: BarTab) {
        self.tab = tab;
        if tab != BarTab::Tickets {
            self.lightbox_open = false;
        }
        self.toast.clear();
    }

    pub(super) fn show_logs(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.tab = BarTab::Logs;
        self.lightbox_open = false;
        self.toast.clear();
        self.request_recent_logs(turn)
    }

    pub(super) fn refresh_logs(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.request_recent_logs(turn)
    }

    pub(super) fn set_filter(&mut self, filter: TicketsFilter) {
        self.filter = filter;
    }

    pub(super) fn clear_filter_tag(&mut self) {
        self.filter_tag.clear();
    }

    pub(super) fn select_filter_tag(&mut self, idx: u8) {
        let Some(tag) = self.filter_tag_chips().into_iter().nth(usize::from(idx)).map(|c| c.label) else {
            return;
        };
        if self.filter_tag.eq_ignore_ascii_case(&tag) {
            self.filter_tag.clear();
        } else {
            self.filter_tag = tag;
        }
    }

    pub(super) fn step_scale(&mut self, delta: f32) {
        let next = (((self.ui.ui_scale() + delta) * 4.0).round() / 4.0).clamp(1.0, 2.0);
        self.ui.set_ui_scale(next);
    }

    pub(super) fn toggle_wide(&mut self) {
        self.wide = !self.wide;
    }

    pub(super) fn toggle_dock_top(&mut self) {
        self.dock_top = !self.dock_top;
    }

    pub(super) fn resize_tray(&mut self, by: f32) {
        let delta = if self.dock_top {
            by
        } else {
            -by
        };
        self.tray_list_height = (self.tray_list_height + delta).clamp(120.0, 720.0);
    }

    pub(super) fn resize_preview(&mut self, by: f32) {
        let delta = if self.dock_top {
            by
        } else {
            -by
        };
        self.preview_height = (self.preview_height + delta).clamp(220.0, 820.0);
    }

    pub(super) fn open_lightbox(&mut self) {
        if self.has_selected_picture() {
            self.lightbox_open = true;
        }
    }

    pub(super) fn close_lightbox(&mut self) {
        self.lightbox_open = false;
    }

    pub(super) fn snap_ui(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.start_freeze(turn, true);
        Ok(())
    }

    pub(super) fn toggle_pause(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.paused || self.has_frozen_frame() {
            self.clear_frozen_frame();
            self.tool = DrawTool::Navigate;
            self.toast = String::from("Unfroze live view · back to Nav mode");
            return Ok(());
        }
        self.start_freeze(turn, false);
        Ok(())
    }

    pub(super) fn toggle_paint_strip(&mut self) {
        self.paint_open = !self.paint_open;
        if self.paint_open && self.tool == DrawTool::Navigate {
            self.tool = DrawTool::Brush;
        } else if !self.paint_open && self.strokes.is_empty() && !self.paused {
            self.tool = DrawTool::Navigate;
        }
    }

    pub(super) fn toggle_include_screenshot(&mut self) {
        self.include_screenshot = !self.include_screenshot;
    }

    pub(super) fn clear_attached_logs(&mut self) {
        self.attached_logs.clear();
    }

    pub(super) fn attach_log(&mut self, idx: u16) {
        let Some(entry) = self.recent_logs.get(usize::from(idx)) else {
            return;
        };
        let line = entry.formatted();
        if let Some(pos) = self.attached_logs.iter().position(|existing| existing == &line) {
            self.attached_logs.remove(pos);
        } else {
            self.attached_logs.push(line);
        }
    }

    pub(super) fn ticket_from_log(&mut self, idx: u16) {
        let Some(entry) = self.recent_logs.get(usize::from(idx)).cloned() else {
            return;
        };
        let line = entry.formatted();
        if !self.attached_logs.contains(&line) {
            self.attached_logs.push(line);
        }
        let mut current = parse_csv_tags(&self.labels);
        if !current.iter().any(|existing| existing.eq_ignore_ascii_case("bug")) {
            current.insert(0, String::from("Bug"));
            self.labels = current.join(", ");
        }
        if self.body.trim().is_empty() {
            self.body = format!("Console error in {}: {}", entry.actor, entry.text);
        }
        self.include_screenshot = false;
        self.tab = BarTab::New;
        self.toast = format!("Drafted [Bug] ticket from {} — edit or click Create Ticket", entry.actor);
    }

    pub(super) fn pick_colour(&mut self, idx: u8) {
        self.colour = idx;
        if self.tool == DrawTool::Navigate {
            self.tool = DrawTool::Brush;
        }
    }

    pub(super) fn pick_size(&mut self, idx: u8) {
        self.size_idx = idx;
    }

    pub(super) fn pick_tool(&mut self, tool: DrawTool) {
        self.tool = tool;
        if tool == DrawTool::Navigate {
            self.toast = String::from("Nav mode · clicks pass through to overlay & scene");
        }
    }

    pub(super) fn undo(&mut self) {
        self.undo_stroke();
    }

    pub(super) fn redo(&mut self) {
        self.redo_stroke();
    }

    pub(super) fn clear(&mut self) {
        self.strokes.clear();
        self.redo_stack.clear();
        self.preview = None;
    }

    pub(super) fn remember_tag(&mut self, tag: &str) {
        if !self.saved_tags.iter().any(|existing| existing.eq_ignore_ascii_case(tag)) {
            self.saved_tags.insert(0, tag.to_owned());
        }
    }

    pub(super) fn toggle_tag_input(&mut self) {
        self.tag_input_open = !self.tag_input_open;
        if !self.tag_input_open {
            self.tag_draft.clear();
        }
    }

    pub(super) fn toggle_edit_tag_input(&mut self) {
        self.edit_tag_input_open = !self.edit_tag_input_open;
        if !self.edit_tag_input_open {
            self.edit_tag_draft.clear();
        }
    }

    pub(super) fn forget_custom_tag(&mut self, idx: u8) {
        let Some(label) = self.unselected_label_chips().into_iter().nth(usize::from(idx)).map(|c| c.label) else {
            return;
        };
        self.saved_tags.retain(|existing| !existing.eq_ignore_ascii_case(&label));
    }

    pub(super) fn edit_tag_draft(&mut self, text: String) {
        self.tag_draft = text;
    }

    pub(super) fn submit_draft_tag(&mut self, _: String) {
        self.add_draft_tag();
    }

    pub(super) fn add_draft_tag(&mut self) {
        let raw = mem::take(&mut self.tag_draft);
        let added = parse_csv_tags(&raw);
        self.tag_input_open = false;
        if added.is_empty() {
            return;
        }
        let mut current = parse_csv_tags(&self.labels);
        for tag in added {
            self.remember_tag(&tag);
            if !current.iter().any(|existing| existing.eq_ignore_ascii_case(&tag)) {
                current.push(tag);
            }
        }
        self.labels = current.join(", ");
    }

    pub(super) fn remove_draft_tag(&mut self, idx: u8) {
        let mut current = parse_csv_tags(&self.labels);
        if usize::from(idx) < current.len() {
            current.remove(usize::from(idx));
            self.labels = current.join(", ");
        }
    }

    pub(super) fn add_chip_tag(&mut self, idx: u8) {
        let Some(label) = self.unselected_label_chips().into_iter().nth(usize::from(idx)).map(|c| c.label) else {
            return;
        };
        let mut current = parse_csv_tags(&self.labels);
        if !current.iter().any(|existing| existing.eq_ignore_ascii_case(&label)) {
            current.push(label);
            self.labels = current.join(", ");
        }
    }

    pub(super) fn on_edit_tag_draft(&mut self, text: String) {
        self.edit_tag_draft = text;
    }

    pub(super) fn submit_edit_tag(&mut self, _: String) {
        self.add_edit_tag();
    }

    pub(super) fn add_edit_tag(&mut self) {
        let raw = mem::take(&mut self.edit_tag_draft);
        let added = parse_csv_tags(&raw);
        self.edit_tag_input_open = false;
        if added.is_empty() {
            return;
        }
        let mut current = parse_csv_tags(&self.edit_labels);
        for tag in added {
            self.remember_tag(&tag);
            if !current.iter().any(|existing| existing.eq_ignore_ascii_case(&tag)) {
                current.push(tag);
            }
        }
        self.edit_labels = current.join(", ");
    }

    pub(super) fn remove_edit_tag(&mut self, idx: u8) {
        let mut current = parse_csv_tags(&self.edit_labels);
        if usize::from(idx) < current.len() {
            current.remove(usize::from(idx));
            self.edit_labels = current.join(", ");
        }
    }

    pub(super) fn edit_body(&mut self, text: String) {
        self.body = text;
        self.toast.clear();
    }

    pub(super) fn edit_color_note(&mut self, idx: u8, text: String) {
        let i = usize::from(idx);
        if i >= self.color_notes.len() {
            self.color_notes.resize(SWATCHES.len(), String::new());
        }
        if let Some(slot) = self.color_notes.get_mut(i) {
            *slot = text;
        }
    }

    pub(super) fn create_ticket_text(&mut self, turn: &mut Turn<'_, Self>, _: String) -> Result<(), Fault> {
        self.create_ticket(turn)
    }

    pub(super) fn create_ticket(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.is_capture_idle() {
            return Ok(());
        }
        // Flush any unsubmitted inline tag before saving.
        self.add_draft_tag();
        let vp = self.ui.viewport();
        let scale = vp.scale.max(0.001);
        let logical_width = vp.size.x / scale;
        let logical_height = vp.size.y / scale;
        let markup = self.strokes.iter().filter_map(|s| s.to_markup(logical_width, logical_height)).collect();
        let context = TicketContext {
            logical_width,
            logical_height,
            scale: vp.scale,
            paused: self.paused,
            engine_nanos: turn.now().nanos(),
            markup,
            screens_json: String::new(),
            upgrades_json: String::new(),
            recent_logs: self.attached_logs.clone(),
            scene_json: String::new(),
        };
        let labels = parse_csv_tags(&self.labels);
        let body = self.composed_ticket_body();
        let include_screenshot = self.include_screenshot || !self.strokes.is_empty() || self.has_frozen_frame();

        self.begin_save_capture(turn, labels, body, context, include_screenshot)
    }

    pub(super) fn select_ticket(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        let Some(row) = self.tickets.iter().find(|t| t.id == id).cloned() else {
            return Ok(());
        };
        self.selected_id = Some(id);
        self.lightbox_open = false;
        self.edit_tag_input_open = false;
        self.toast.clear();
        self.edit_labels = row.labels.join(", ");
        self.edit_tag_draft.clear();
        self.edit_body = row.ticket;
        self.reply_draft.clear();
        if row.image_bytes > 0 && !self.has_cached_preview(id) {
            self.send_action(turn, &TicketAction::ReadImage { id })?;
        }

        Ok(())
    }

    pub(super) fn close_preview(&mut self) {
        self.selected_id = None;
        self.lightbox_open = false;
    }

    pub(super) fn on_edit_body(&mut self, text: String) {
        self.edit_body = text;
    }

    pub(super) fn on_edit_reply(&mut self, text: String) {
        self.reply_draft = text;
    }

    pub(super) fn submit_update_text(&mut self, turn: &mut Turn<'_, Self>, _: String) -> Result<(), Fault> {
        self.apply_update(turn)
    }

    pub(super) fn apply_update(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(row) = self.selected_ticket().cloned() else {
            return Ok(());
        };
        self.add_edit_tag();
        let labels = parse_csv_tags(&self.edit_labels);
        self.send_action(
            turn,
            &TicketAction::Update { id: row.id, labels, ticket: self.edit_body.clone(), status: row.status },
        )?;
        self.toast = format!("Updated ticket #{}", row.id);

        Ok(())
    }

    pub(super) fn toggle_selected_resolved(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(row) = self.selected_ticket().cloned() else {
            return Ok(());
        };
        self.add_edit_tag();
        let status = match row.status {
            TicketStatus::Resolved => TicketStatus::Open,
            TicketStatus::Open | TicketStatus::InProgress => TicketStatus::Resolved,
        };
        let labels = parse_csv_tags(&self.edit_labels);
        self.send_action(turn, &TicketAction::Update { id: row.id, labels, ticket: self.edit_body.clone(), status })?;

        Ok(())
    }

    pub(super) fn delete_selected(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(id) = self.selected_id.take() else {
            return Ok(());
        };
        self.lightbox_open = false;
        self.remove_cached_preview(id);
        self.send_action(turn, &TicketAction::Delete { id })?;

        Ok(())
    }

    pub(super) fn send_reply_text(&mut self, turn: &mut Turn<'_, Self>, _: String) -> Result<(), Fault> {
        self.send_reply(turn)
    }

    pub(super) fn send_reply(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(id) = self.selected_id else {
            return Ok(());
        };
        let body = mem::take(&mut self.reply_draft);
        if body.trim().is_empty() {
            return Ok(());
        }
        self.send_action(turn, &TicketAction::Comment { id, body })?;

        Ok(())
    }

    #[allow(clippy::needless_pass_by_value, reason = "view! Text event handler passes String by value")]
    pub(super) fn on_draw(&mut self, cmd: String) {
        let Some((kind, coords)) = cmd.split_once(':') else {
            return;
        };
        let Some((xs, ys)) = coords.split_once(',') else {
            return;
        };
        let (Ok(x), Ok(y)) = (xs.parse::<f32>(), ys.parse::<f32>()) else {
            return;
        };
        let pt = Vec2::new(x, y);
        let width = SIZES[usize::from(self.size_idx).min(SIZES.len() - 1)];
        match kind {
            "d" => {
                self.toast.clear();
                self.preview = match self.tool {
                    DrawTool::Brush => Some(Stroke::Freehand { colour: self.colour, width, points: vec![pt] }),
                    DrawTool::Box => Some(Stroke::Rect { colour: self.colour, width, start: pt, end: pt }),
                    DrawTool::Arrow => Some(Stroke::Arrow { colour: self.colour, width, start: pt, end: pt }),
                    DrawTool::Navigate => None,
                };
            }
            "m" => {
                if let Some(stroke) = &mut self.preview {
                    match stroke {
                        Stroke::Freehand { points, .. } => points.push(pt),
                        Stroke::Rect { end, .. } | Stroke::Arrow { end, .. } => *end = pt,
                    }
                }
            }
            "u" => {
                if let Some(mut stroke) = self.preview.take() {
                    match &mut stroke {
                        Stroke::Freehand { points, .. } => points.push(pt),
                        Stroke::Rect { end, .. } | Stroke::Arrow { end, .. } => *end = pt,
                    }
                    self.strokes.push(stroke);
                    self.redo_stack.clear();
                }
            }
            _ => {}
        }
    }
}
