//! Universal schema-driven `KindViewer` stage actor (`#[stage(label = "Kind", input = AnyEnvelope, probe_pin)]`).

use crate::model::{EditorRow, EnvelopeDocument, RowTarget, project_rows};
use crate::styles::{
    alert_strip, body_scroll, compact_axis_text, compact_cell_well, compact_cells_row, disclosure_button,
    disclosure_glyph, divider_rule, empty_card, empty_detail, empty_title, enum_readonly_pill, field_input,
    field_label, field_label_col, flex_spacer, hairline_button, hairline_button_text, header_actions, header_bar,
    header_identity, header_meta, header_meta_row, header_path, header_title, header_title_row, inline_error_text,
    input_well, json_editor_input, json_editor_well, json_panel, json_toolbar, leaf_row, row_action_button,
    row_wrapper, rows_list, section_label, section_row, status_badge, status_badge_text, type_badge_text, viewer_root,
};
use aethereal_actor::{Answered, Anywhere, Beginning, Fault, Portability, Reply, Turn, Upgrades, actor, path};
use aethereal_bloomery_stage::{
    AnyEnvelope, OpenReason, OpenTarget, PinContext, ProbePin, ProbePinReply, StageRect, ViewerTargetKind, stage,
};
use aethereal_data::{Bound, Ephemeral, FilePath, Kind, Plain, Str, text};
use aethereal_files::{
    Assets, Cache, Code, FileRead, FileWritten, Files, Mount, MountCapabilities, ReadFile, Save, WriteFile, Writes,
};
use aethereal_lattice::controls::{
    AlertTone, Checkbox, Chosen, Dropdown, InlineAlert, SegmentItem, SegmentItems, SegmentedControl,
};
use aethereal_lattice::palette::{Ink, Opacity, Palette, Theme};
use aethereal_render::pass::Interface;
use aethereal_ui::prelude::*;
use std::collections::BTreeSet;

/// Ask context correlating an in-flight `Files::ReadFile` with the latest [`OpenTarget`] generation.
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "bloomery.kind_viewer.read_ctx")]
pub struct KindReadCtx {
    generation: u64,
}

/// Ask context correlating an in-flight `Files::WriteFile` with the latest save request.
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "bloomery.kind_viewer.write_ctx")]
pub struct KindWriteCtx {
    generation: u64,
    byte_count: u64,
}

/// Active viewing/editing mode inside [`KindViewer`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.kind_viewer.editor_mode")]
pub enum EditorMode {
    /// Interactive schema-driven field tree (default).
    #[default]
    Schema,
    /// Raw canonical ADR-0007 JSON text escape hatch for copy/paste.
    Json,
}

impl EditorMode {
    const SCHEMA_ID: u32 = 0;
    const JSON_ID: u32 = 1;

    const fn segment_id(self) -> u32 {
        match self {
            Self::Schema => Self::SCHEMA_ID,
            Self::Json => Self::JSON_ID,
        }
    }

    const fn from_segment_id(id: u32) -> Self {
        match id {
            Self::JSON_ID => Self::Json,
            _ => Self::Schema,
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Schema => "Schema",
            Self::Json => "JSON",
        }
    }
}

/// Whether the opened target's mount is known to be read-only or writable.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.kind_viewer.mount_access")]
pub enum MountAccess {
    #[default]
    Writable,
    ReadOnly,
}

/// Lifecycle of an in-flight save operation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.kind_viewer.save_phase")]
pub enum SavePhase {
    #[default]
    Idle,
    Saving {
        generation: u64,
    },
}

/// Currently opened file mount & path target.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.kind_viewer.open_file_target")]
pub enum OpenFileTarget {
    #[default]
    Unbound,
    Bound {
        mount: Mount,
        path: FilePath,
    },
}

/// Stored center-pane viewport bounds handed in by `ViewerBridge`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Plain)]
#[kind(name = "bloomery.kind_viewer.viewport_rect")]
pub enum ViewportRect {
    #[default]
    Unset,
    Bounds(StageRect),
}

/// Loaded document phase kept inside [`EditorRuntime`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum DocumentPhase {
    #[default]
    Empty,
    Loading,
    Ready(Box<EnvelopeDocument>),
    Failed(Str),
}

/// Banner alert state surfaced above the editor body.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum NoticeState {
    #[default]
    Hidden,
    Visible {
        tone: AlertTone,
        title: Str,
        detail: Str,
    },
}

/// Runtime non-wire editor state held inside [`Ephemeral`].
#[derive(Debug, Default)]
pub struct EditorRuntime {
    pub document: DocumentPhase,
    pub collapsed: BTreeSet<u64>,
    pub rows: Vec<EditorRow>,
    pub targets: Vec<RowTarget>,
    pub json_draft: String,
    pub json_dirty: bool,
    pub pending_save_bytes: Vec<u8>,
    pub notice: NoticeState,
}

impl EditorRuntime {
    fn rebuild_rows(&mut self) {
        if let DocumentPhase::Ready(doc) = &self.document {
            let (rows, targets) = project_rows(doc, &self.collapsed);
            self.rows = rows;
            self.targets = targets;
        } else {
            self.rows.clear();
            self.targets.clear();
        }
    }

    fn sync_json_from_document(&mut self) {
        if let DocumentPhase::Ready(doc) = &self.document {
            match doc.to_pretty_json() {
                Ok(pretty) => {
                    self.json_draft = pretty;
                    self.json_dirty = false;
                }
                Err(_) => {
                    if let Ok(compact) = doc.to_json_text() {
                        self.json_draft = compact;
                        self.json_dirty = false;
                    }
                }
            }
        }
    }
}

/// Universal schema-driven File Viewer & Editor stage for any ADR-0063 [`Envelope`](aethereal_data::Envelope) file.
#[derive(Bound, Portability, Upgrades)]
#[kind(name = "bloomery.kind.viewer")]
pub struct KindViewer {
    #[upgrade(required)]
    ui: Screen,
    #[upgrade(required)]
    palette: Palette,
    active: bool,
    dark: bool,
    generation: u64,
    mode: EditorMode,
    access: MountAccess,
    save_phase: SavePhase,
    target: OpenFileTarget,
    viewport_rect: ViewportRect,
    editor: Ephemeral<EditorRuntime>,
}

aethereal_ui::view! { KindViewer, ui,
    Column { style: viewer_root(&self.palette),
        Row { style: header_bar(&self.palette),
            Column { style: header_identity,
                Row { style: header_title_row,
                    Text { style: header_title(&self.palette), "{self.header_kind_title()}" }
                    Row { style: status_badge(&self.palette, self.status_ink()),
                        Text { style: status_badge_text(&self.palette, self.status_ink()), "{self.status_label()}" }
                    }
                }
                Row { style: header_meta_row,
                    Text { style: header_path(&self.palette), "{self.header_path_label()}" }
                    Text { show: self.has_document(), style: header_meta(&self.palette), "{self.header_size_label()}" }
                }
            }
            Row { style: header_actions,
                SegmentedControl {
                    name: mode_segment,
                    palette: self.palette,
                    options: self.mode_items(),
                    selected: self.mode.segment_id(),
                    disabled: false,
                    choose => self.on_select_mode(),
                }
                Button {
                    name: revert_btn,
                    disabled: !self.can_revert(),
                    style: hairline_button(&self.palette, !self.can_revert()),
                    click => self.on_revert(),
                    Text { style: hairline_button_text(&self.palette, !self.can_revert()), "Revert" }
                }
                Button {
                    name: save_btn,
                    disabled: !self.can_save(),
                    style: hairline_button(&self.palette, !self.can_save()),
                    click => self.on_save(),
                    Text { style: hairline_button_text(&self.palette, !self.can_save()), "{self.save_button_label()}" }
                }
            }
        }
        Column { style: divider_rule(&self.palette) }
        Column { show: self.has_notice(), style: alert_strip,
            InlineAlert {
                palette: self.palette,
                tone: self.notice_tone(),
                title: self.notice_title(),
                detail: self.notice_detail(),
                dismissible: true,
                dismiss => self.on_dismiss_notice(),
            }
        }
        Scroll { ..,
            name: body_scroll,
            style: body_scroll(&self.palette),
            Column { show: self.is_empty(), style: empty_card(&self.palette),
                Text { style: empty_title(&self.palette), "No Envelope loaded" }
                Text {
                    style: empty_detail(&self.palette),
                    "Open any self-describing ADR-0063 Envelope file to inspect and edit its schema-typed fields."
                }
            }
            Column { show: self.is_loading(), style: empty_card(&self.palette),
                Text { style: empty_title(&self.palette), "Loading Envelope..." }
                Text { style: empty_detail(&self.palette), "{self.header_path_label()}" }
            }
            Column { show: self.is_failed(), style: empty_card(&self.palette),
                Text { style: empty_title(&self.palette), "Cannot inspect Envelope" }
                Text { style: empty_detail(&self.palette), "{self.failed_detail()}" }
            }
            Column { show: self.show_schema_tree(), style: rows_list,
                items: self.editor.rows.clone() as row key row.key,
                Column { style: row_wrapper(row.depth),
                    Row { show: row.is_section(), style: section_row(&self.palette),
                        Button { style: disclosure_button(&self.palette), click => self.on_toggle_collapse(row.id),
                            Text { style: disclosure_glyph(&self.palette), "{row.disclosure_glyph()}" }
                            Text { style: section_label(&self.palette), text: row.label.clone() }
                        }
                        Text { style: type_badge_text(&self.palette), text: row.type_badge.clone() }
                        Text { show: !row.summary.is_empty(), style: header_meta(&self.palette), text: row.summary.clone() }
                        Column { style: flex_spacer }
                        Button {
                            show: row.can_add,
                            disabled: self.is_read_only(),
                            style: row_action_button(&self.palette, self.is_read_only()),
                            click => self.on_add_item(row.id),
                            Text { style: hairline_button_text(&self.palette, self.is_read_only()), "+ Add" }
                        }
                        Button {
                            show: row.can_remove,
                            disabled: self.is_read_only(),
                            style: row_action_button(&self.palette, self.is_read_only()),
                            click => self.on_remove_item(row.id),
                            Text { style: hairline_button_text(&self.palette, self.is_read_only()), "Remove" }
                        }
                    }
                    Row { show: row.is_bool(), style: leaf_row(&self.palette),
                        Column { style: field_label_col,
                            Text { style: field_label(&self.palette), text: row.label.clone() }
                            Text { style: type_badge_text(&self.palette), text: row.type_badge.clone() }
                        }
                        Checkbox {
                            palette: self.palette,
                            checked: row.bool_value,
                            label: Str::from_static(row.bool_label()),
                            disabled: self.is_read_only(),
                            toggle => self.on_toggle_bool(row.id),
                        }
                        Column { style: flex_spacer }
                        Button {
                            show: row.can_remove,
                            disabled: self.is_read_only(),
                            style: row_action_button(&self.palette, self.is_read_only()),
                            click => self.on_remove_item(row.id),
                            Text { style: hairline_button_text(&self.palette, self.is_read_only()), "Remove" }
                        }
                    }
                    Row { show: row.is_optional(), style: leaf_row(&self.palette),
                        Column { style: field_label_col,
                            Text { style: field_label(&self.palette), text: row.label.clone() }
                            Text { style: type_badge_text(&self.palette), text: row.type_badge.clone() }
                        }
                        Checkbox {
                            palette: self.palette,
                            checked: row.bool_value,
                            label: Str::from_static(row.option_label()),
                            disabled: self.is_read_only(),
                            toggle => self.on_toggle_option(row.id),
                        }
                        Column { style: flex_spacer }
                        Button {
                            show: row.can_remove,
                            disabled: self.is_read_only(),
                            style: row_action_button(&self.palette, self.is_read_only()),
                            click => self.on_remove_item(row.id),
                            Text { style: hairline_button_text(&self.palette, self.is_read_only()), "Remove" }
                        }
                    }
                    Row { show: row.is_enum(), style: leaf_row(&self.palette),
                        Column { style: field_label_col,
                            Text { style: field_label(&self.palette), text: row.label.clone() }
                            Text { style: type_badge_text(&self.palette), text: row.type_badge.clone() }
                        }
                        Row { show: !self.is_read_only(),
                            Dropdown {
                                palette: self.palette,
                                options: row.variant_options.clone(),
                                chosen: row.chosen_variant,
                                choose => self.on_choose_variant(row.id),
                            }
                        }
                        Row { show: self.is_read_only(), style: enum_readonly_pill(&self.palette),
                            Text {
                                style: hairline_button_text(&self.palette, true),
                                "{row.variant_options.label(row.chosen_variant)}"
                            }
                        }
                        Column { style: flex_spacer }
                        Button {
                            show: row.can_remove,
                            disabled: self.is_read_only(),
                            style: row_action_button(&self.palette, self.is_read_only()),
                            click => self.on_remove_item(row.id),
                            Text { style: hairline_button_text(&self.palette, self.is_read_only()), "Remove" }
                        }
                    }
                    Row { show: row.is_text(), style: leaf_row(&self.palette),
                        Column { style: field_label_col,
                            Text { style: field_label(&self.palette), text: row.label.clone() }
                            Text { style: type_badge_text(&self.palette), text: row.type_badge.clone() }
                        }
                        Row { style: input_well(&self.palette, row.invalid, self.is_read_only()),
                            TextInput { ..,
                                style: field_input(&self.palette, self.is_read_only()),
                                text: row.text_value.clone(),
                                placeholder: row.placeholder.clone(),
                                most_lines: 1,
                                enter: Enter::Submits,
                                read_only: self.is_read_only(),
                                change => self.on_text_change(row.id),
                            }
                        }
                        Button {
                            show: row.can_remove,
                            disabled: self.is_read_only(),
                            style: row_action_button(&self.palette, self.is_read_only()),
                            click => self.on_remove_item(row.id),
                            Text { style: hairline_button_text(&self.palette, self.is_read_only()), "Remove" }
                        }
                    }
                    Row { show: row.is_compact_vector(), style: leaf_row(&self.palette),
                        Column { style: field_label_col,
                            Text { style: field_label(&self.palette), text: row.label.clone() }
                            Text { style: type_badge_text(&self.palette), text: row.type_badge.clone() }
                        }
                        Row { style: compact_cells_row,
                            items: row.compact_cells as cell key cell.index,
                            Row { style: compact_cell_well(&self.palette, cell.invalid, self.is_read_only()),
                                Text { style: compact_axis_text(&self.palette), text: cell.label }
                                TextInput { ..,
                                    style: field_input(&self.palette, self.is_read_only()),
                                    text: cell.value,
                                    most_lines: 1,
                                    enter: Enter::Submits,
                                    read_only: self.is_read_only(),
                                    change => self.on_compact_change(row.id, cell.index),
                                }
                            }
                        }
                        Button {
                            show: row.can_remove,
                            disabled: self.is_read_only(),
                            style: row_action_button(&self.palette, self.is_read_only()),
                            click => self.on_remove_item(row.id),
                            Text { style: hairline_button_text(&self.palette, self.is_read_only()), "Remove" }
                        }
                    }
                    Text {
                        show: !row.error_message.is_empty(),
                        style: inline_error_text(&self.palette),
                        text: row.error_message,
                    }
                }
            }
            Column { show: self.show_raw_json(), style: json_panel(&self.palette),
                Row { style: json_toolbar,
                    Text { style: section_label(&self.palette), "Canonical ADR-0007 JSON" }
                    Column { style: flex_spacer }
                    Button {
                        name: apply_json_btn,
                        disabled: !self.can_apply_json(),
                        style: row_action_button(&self.palette, !self.can_apply_json()),
                        click => self.on_apply_json(),
                        Text { style: hairline_button_text(&self.palette, !self.can_apply_json()), "Apply to Schema" }
                    }
                }
                Row { style: json_editor_well(&self.palette, self.is_read_only()),
                    TextInput { ..,
                        name: json_input,
                        style: json_editor_input(&self.palette, self.is_read_only()),
                        text: self.editor.json_draft.clone(),
                        most_lines: 48,
                        enter: Enter::Breaks,
                        read_only: self.is_read_only(),
                        change => self.on_json_draft_change(),
                    }
                }
            }
        }
    }
}

impl Controls for KindViewer {}

#[aethereal_ui::events]
impl KindViewer {
    fn on_select_mode(&mut self, segment_id: u32) {
        let next = EditorMode::from_segment_id(segment_id);
        if next == self.mode {
            return;
        }
        match next {
            EditorMode::Json => {
                self.editor.sync_json_from_document();
                self.mode = EditorMode::Json;
            }
            EditorMode::Schema => {
                if self.editor.json_dirty {
                    if !self.try_apply_json_draft() {
                        return;
                    }
                }
                self.mode = EditorMode::Schema;
            }
        }
    }

    fn on_dismiss_notice(&mut self) {
        self.editor.notice = NoticeState::Hidden;
    }

    fn on_toggle_collapse(&mut self, row_id: u64) {
        let Some(target) = self.editor.targets.get(row_id as usize) else {
            return;
        };
        let key = target.collapse_key;
        if !self.editor.collapsed.remove(&key) {
            self.editor.collapsed.insert(key);
        }

        self.editor.rebuild_rows();
    }

    fn on_toggle_bool(&mut self, row_id: u64) {
        if self.is_read_only() {
            return;
        }
        let Some(path) = self.editor.targets.get(row_id as usize).map(|t| t.path.clone()) else {
            return;
        };
        if let DocumentPhase::Ready(doc) = &mut self.editor.document {
            if doc.toggle_bool(&path) {
                self.editor.notice = NoticeState::Hidden;
                self.editor.rebuild_rows();
            }
        }
    }

    fn on_toggle_option(&mut self, row_id: u64) {
        if self.is_read_only() {
            return;
        }
        let Some(path) = self.editor.targets.get(row_id as usize).map(|t| t.path.clone()) else {
            return;
        };
        if let DocumentPhase::Ready(doc) = &mut self.editor.document {
            if doc.toggle_option(&path) {
                self.editor.notice = NoticeState::Hidden;
                self.editor.rebuild_rows();
            }
        }
    }

    fn on_choose_variant(&mut self, row_id: u64, chosen: Chosen) {
        if self.is_read_only() {
            return;
        }
        let Some(path) = self.editor.targets.get(row_id as usize).map(|t| t.path.clone()) else {
            return;
        };
        if let DocumentPhase::Ready(doc) = &mut self.editor.document {
            if doc.select_enum_variant(&path, chosen.0 as usize) {
                self.editor.notice = NoticeState::Hidden;
                self.editor.rebuild_rows();
            }
        }
    }

    fn on_text_change(&mut self, row_id: u64, value: String) {
        if self.is_read_only() {
            return;
        }
        let Some(is_map_key) = self.editor.rows.get(row_id as usize).map(EditorRow::is_map_key) else {
            return;
        };
        let target = self.editor.targets.get(row_id as usize).map(|t| (t.path.clone(), t.map_entry_index));
        let Some((path, map_idx)) = target else {
            return;
        };
        if let DocumentPhase::Ready(doc) = &mut self.editor.document {
            let changed = if is_map_key {
                doc.set_map_key(&path, map_idx, value)
            } else {
                doc.set_text(&path, value)
            };
            if changed {
                self.editor.notice = NoticeState::Hidden;
                self.editor.rebuild_rows();
            }
        }
    }

    fn on_compact_change(&mut self, row_id: u64, component: u32, value: String) {
        if self.is_read_only() {
            return;
        }
        let Some(path) = self.editor.targets.get(row_id as usize).map(|t| t.path.clone()) else {
            return;
        };
        if let DocumentPhase::Ready(doc) = &mut self.editor.document {
            if doc.set_compact_component(&path, component as usize, value) {
                self.editor.notice = NoticeState::Hidden;
                self.editor.rebuild_rows();
            }
        }
    }

    fn on_add_item(&mut self, row_id: u64) {
        if self.is_read_only() {
            return;
        }
        let target = self.editor.targets.get(row_id as usize).map(|t| (t.path.clone(), t.collapse_key));
        let Some((path, collapse_key)) = target else {
            return;
        };
        if let DocumentPhase::Ready(doc) = &mut self.editor.document {
            if doc.push_item(&path) {
                self.editor.collapsed.remove(&collapse_key);
                self.editor.notice = NoticeState::Hidden;
                self.editor.rebuild_rows();
            }
        }
    }

    fn on_remove_item(&mut self, row_id: u64) {
        if self.is_read_only() {
            return;
        }
        let slot = self.editor.targets.get(row_id as usize).map(|t| t.removable.clone());
        let Some(crate::model::RemovableSlot::Removable { parent_path, index }) = slot else {
            return;
        };
        if let DocumentPhase::Ready(doc) = &mut self.editor.document {
            if doc.remove_item(&parent_path, index) {
                self.editor.notice = NoticeState::Hidden;
                self.editor.rebuild_rows();
            }
        }
    }

    fn on_json_draft_change(&mut self, value: String) {
        if self.is_read_only() {
            return;
        }
        self.editor.json_draft = value;
        self.editor.json_dirty = true;
    }

    fn on_apply_json(&mut self) {
        if self.is_read_only() {
            return;
        }
        let _ = self.try_apply_json_draft();
    }

    fn on_revert(&mut self) {
        if !self.can_revert() {
            return;
        }
        if let DocumentPhase::Ready(doc) = &mut self.editor.document {
            doc.revert();
            self.editor.notice = NoticeState::Hidden;
            self.editor.rebuild_rows();
            self.editor.sync_json_from_document();
        }
    }

    fn on_save(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.can_save() {
            return Ok(());
        }
        if self.mode == EditorMode::Json && self.editor.json_dirty && !self.try_apply_json_draft() {
            return Ok(());
        }
        let OpenFileTarget::Bound { mount, path: file_path } = self.target.clone() else {
            return Ok(());
        };
        let DocumentPhase::Ready(doc) = &self.editor.document else {
            return Ok(());
        };
        let encoded = match doc.reencode_envelope() {
            Ok(bytes) => bytes,
            Err(detail) => {
                self.editor.notice = NoticeState::Visible {
                    tone: AlertTone::Error,
                    title: Str::from_static("Cannot save Envelope"),
                    detail,
                };
                return Ok(());
            }
        };
        let byte_count = encoded.len() as u64;
        let Ok(blob) = turn.put(encoded.clone()) else {
            self.editor.notice = NoticeState::Visible {
                tone: AlertTone::Error,
                title: Str::from_static("Cannot save Envelope"),
                detail: Str::from_static("Encoded Envelope exceeded the actor blob budget."),
            };
            return Ok(());
        };
        self.editor.pending_save_bytes = encoded;
        self.save_phase = SavePhase::Saving { generation: self.generation };
        self.editor.notice = NoticeState::Hidden;
        let write = WriteFile { mount, path: file_path, bytes: blob, how: Writes::Whole };
        turn.to(path::<Files>(())).ask(&write, &KindWriteCtx { generation: self.generation, byte_count })?;

        Ok(())
    }
}

impl KindViewer {
    /// Returns the embedded UI [`Screen`] for headless layout inspection tests.
    #[must_use]
    pub const fn screen(&self) -> &Screen {
        &self.ui
    }

    /// Loads `bytes` directly into the viewer state (used by `on_file_read` and headless layout tests).
    pub fn load_envelope_bytes(&mut self, path_label: FilePath, mount: Mount, bytes: &[u8]) {
        self.access = initial_mount_access(&mount);
        self.target = OpenFileTarget::Bound { mount, path: path_label };
        self.save_phase = SavePhase::Idle;
        self.editor.pending_save_bytes.clear();
        self.editor.notice = NoticeState::Hidden;

        match EnvelopeDocument::from_envelope_bytes(bytes) {
            Ok(doc) => {
                self.editor.document = DocumentPhase::Ready(Box::new(doc));
                self.editor.rebuild_rows();
                self.editor.sync_json_from_document();
            }
            Err(detail) => {
                self.editor.document = DocumentPhase::Failed(detail);
                self.editor.rows.clear();
                self.editor.targets.clear();
                self.editor.json_draft.clear();
                self.editor.json_dirty = false;
            }
        }
    }

    /// Surfaces an inline notice alert (useful for error recovery and layout testing).
    pub fn set_notice(&mut self, tone: AlertTone, title: Str, detail: Str) {
        self.editor.notice = NoticeState::Visible { tone, title, detail };
    }

    /// Returns a read-only reference to the loaded [`EnvelopeDocument`], if ready.
    #[must_use]
    pub fn document(&self) -> Option<&EnvelopeDocument> {
        match &self.editor.document {
            DocumentPhase::Ready(doc) => Some(doc.as_ref()),
            _ => None,
        }
    }

    /// Returns a mutable reference to the loaded [`EnvelopeDocument`], if ready, and rebuilds rows afterward via
    /// [`Self::refresh_projection`].
    pub fn document_mut(&mut self) -> Option<&mut EnvelopeDocument> {
        match &mut self.editor.document {
            DocumentPhase::Ready(doc) => Some(doc.as_mut()),
            _ => None,
        }
    }

    /// Rebuilds the flattened row list and JSON draft after external programmatic edits.
    pub fn refresh_projection(&mut self) {
        self.editor.rebuild_rows();
        self.editor.sync_json_from_document();
    }

    fn try_apply_json_draft(&mut self) -> bool {
        let draft = self.editor.json_draft.clone();
        if let DocumentPhase::Ready(doc) = &mut self.editor.document {
            match doc.apply_json_text(&draft) {
                Ok(()) => {
                    self.editor.json_dirty = false;
                    self.editor.notice = NoticeState::Hidden;
                    self.editor.rebuild_rows();
                    self.editor.sync_json_from_document();
                    return true;
                }
                Err(detail) => {
                    self.editor.notice = NoticeState::Visible {
                        tone: AlertTone::Error,
                        title: Str::from_static("Invalid JSON for schema"),
                        detail,
                    };
                    return false;
                }
            }
        }

        false
    }

    fn mode_items(&self) -> SegmentItems {
        SegmentItems::from_iter([
            SegmentItem::new(EditorMode::SCHEMA_ID, Str::from_static("Schema")),
            SegmentItem::new(EditorMode::JSON_ID, Str::from_static("JSON")),
        ])
    }

    const fn is_read_only(&self) -> bool {
        matches!(self.access, MountAccess::ReadOnly)
    }

    const fn is_saving(&self) -> bool {
        matches!(self.save_phase, SavePhase::Saving { .. })
    }

    fn is_empty(&self) -> bool {
        matches!(self.editor.document, DocumentPhase::Empty)
    }

    fn is_loading(&self) -> bool {
        matches!(self.editor.document, DocumentPhase::Loading)
    }

    fn is_failed(&self) -> bool {
        matches!(self.editor.document, DocumentPhase::Failed(_))
    }

    fn has_document(&self) -> bool {
        matches!(self.editor.document, DocumentPhase::Ready(_))
    }

    fn show_schema_tree(&self) -> bool {
        self.has_document() && matches!(self.mode, EditorMode::Schema)
    }

    fn show_raw_json(&self) -> bool {
        self.has_document() && matches!(self.mode, EditorMode::Json)
    }

    fn is_dirty(&self) -> bool {
        match &self.editor.document {
            DocumentPhase::Ready(doc) => doc.is_dirty() || self.editor.json_dirty,
            _ => false,
        }
    }

    fn has_validation_errors(&self) -> bool {
        match &self.editor.document {
            DocumentPhase::Ready(doc) => doc.has_validation_errors(),
            _ => false,
        }
    }

    fn can_revert(&self) -> bool {
        self.has_document() && self.is_dirty() && !self.is_saving()
    }

    fn can_save(&self) -> bool {
        self.has_document()
            && self.is_dirty()
            && !self.is_read_only()
            && !self.is_saving()
            && !self.has_validation_errors()
    }

    fn can_apply_json(&self) -> bool {
        self.has_document() && !self.is_read_only() && self.editor.json_dirty
    }

    const fn save_button_label(&self) -> &'static str {
        if self.is_saving() {
            "Saving..."
        } else {
            "Save"
        }
    }

    fn header_kind_title(&self) -> Str {
        match &self.editor.document {
            DocumentPhase::Ready(doc) => text!("{} · #{}", doc.root_name, doc.kind_key_hex()),
            DocumentPhase::Loading => Str::from_static("Envelope"),
            DocumentPhase::Empty | DocumentPhase::Failed(_) => Str::from_static("Kind Viewer"),
        }
    }

    fn header_path_label(&self) -> Str {
        match &self.target {
            OpenFileTarget::Unbound => Str::from_static("No file selected"),
            OpenFileTarget::Bound { path, .. } => Str::copy_str(path.as_str()),
        }
    }

    fn header_size_label(&self) -> Str {
        match &self.editor.document {
            DocumentPhase::Ready(doc) => text!("{} bytes", doc.byte_len()),
            _ => Str::empty(),
        }
    }

    fn status_label(&self) -> Str {
        if self.is_saving() {
            return Str::from_static("Saving");
        }
        if self.is_read_only() {
            return Str::from_static("Read-only");
        }
        match &self.editor.document {
            DocumentPhase::Ready(doc) => {
                let errors = doc.validation_error_count();
                if errors > 0 {
                    if errors == 1 {
                        Str::from_static("1 error")
                    } else {
                        text!("{errors} errors")
                    }
                } else if self.is_dirty() {
                    Str::from_static("Modified")
                } else {
                    Str::from_static("Clean")
                }
            }
            DocumentPhase::Loading => Str::from_static("Loading"),
            DocumentPhase::Failed(_) => Str::from_static("Error"),
            DocumentPhase::Empty => Str::from_static("Idle"),
        }
    }

    fn status_ink(&self) -> Ink {
        if self.is_read_only() {
            return Ink::Dim;
        }
        match &self.editor.document {
            DocumentPhase::Ready(doc) => {
                if doc.has_validation_errors() {
                    Ink::Error
                } else if self.is_dirty() {
                    Ink::Warn
                } else {
                    Ink::Lichen
                }
            }
            DocumentPhase::Failed(_) => Ink::Error,
            DocumentPhase::Loading | DocumentPhase::Empty => Ink::Dim,
        }
    }

    fn has_notice(&self) -> bool {
        matches!(self.editor.notice, NoticeState::Visible { .. })
    }

    fn notice_tone(&self) -> AlertTone {
        match &self.editor.notice {
            NoticeState::Visible { tone, .. } => *tone,
            NoticeState::Hidden => AlertTone::Info,
        }
    }

    fn notice_title(&self) -> Str {
        match &self.editor.notice {
            NoticeState::Visible { title, .. } => title.clone(),
            NoticeState::Hidden => Str::empty(),
        }
    }

    fn notice_detail(&self) -> Str {
        match &self.editor.notice {
            NoticeState::Visible { detail, .. } => detail.clone(),
            NoticeState::Hidden => Str::empty(),
        }
    }

    fn failed_detail(&self) -> Str {
        match &self.editor.document {
            DocumentPhase::Failed(detail) => detail.clone(),
            _ => Str::empty(),
        }
    }
}

fn studio_palette(dark: bool) -> Palette {
    let theme = if dark {
        Theme::Lichen
    } else {
        Theme::Bloom
    };
    Palette::of(theme, Opacity::Solid)
}

fn initial_mount_access(mount: &Mount) -> MountAccess {
    let is_builtin =
        matches!(mount.kind(), k if k == Assets::KEY || k == Code::KEY || k == Save::KEY || k == Cache::KEY);
    if is_builtin && !MountCapabilities::of(mount).writable {
        MountAccess::ReadOnly
    } else {
        MountAccess::Writable
    }
}

#[aethereal_bloomery_stage::stage(label = "Kind", input = AnyEnvelope, probe_pin)]
#[actor(
    parent = Anywhere,
    key = u64,
    with(aethereal_ui::screen),
    depends(Files)
)]
impl KindViewer {
    fn begin(config: PinConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let ui = Screen::begin(Target::of::<Interface>(config.frame), config.viewport, turn)?;
        let viewer = Self {
            ui,
            palette: studio_palette(true),
            active: true,
            dark: true,
            generation: 0,
            mode: EditorMode::Schema,
            access: MountAccess::Writable,
            save_phase: SavePhase::Idle,
            target: OpenFileTarget::Unbound,
            viewport_rect: ViewportRect::Unset,
            editor: Ephemeral::new(EditorRuntime::default()),
        };
        stage::begin_viewer(config.name, turn)?;
        Ok(viewer)
    }

    #[stage]
    fn summary(&self) -> Str {
        match &self.editor.document {
            DocumentPhase::Ready(doc) => text!("{} · {} bytes", doc.root_name, doc.byte_len()),
            DocumentPhase::Loading => Str::from_static("Loading Envelope"),
            DocumentPhase::Failed(_) => Str::from_static("Envelope error"),
            DocumentPhase::Empty => Str::from_static("Kind"),
        }
    }

    #[stage]
    fn active(&self) -> bool {
        self.active
    }

    #[stage]
    fn on_theme(&mut self, dark: bool) {
        self.dark = dark;
        self.palette = studio_palette(dark);
    }

    #[stage]
    fn on_rect(&mut self, rect: Option<StageRect>) {
        self.viewport_rect = match rect {
            Some(bounds) => ViewportRect::Bounds(bounds),
            None => ViewportRect::Unset,
        };
    }

    #[stage]
    fn on_viewer_active(&mut self, active: bool, _turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.active = active;
        Ok(())
    }

    #[stage]
    fn on_open(&mut self, open: OpenTarget, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if open.reason == OpenReason::BranchUpdated && self.is_dirty() {
            self.editor.notice = NoticeState::Visible {
                tone: AlertTone::Warn,
                title: Str::from_static("File updated on branch"),
                detail: Str::from_static(
                    "This file changed on the branch while you have unsaved edits. Save to overwrite or Revert to discard local edits.",
                ),
            };
            return Ok(());
        }

        let preserve_collapsed = open.reason == OpenReason::BranchUpdated;
        self.generation = self.generation.saturating_add(1);
        self.access = initial_mount_access(&open.mount);
        self.save_phase = SavePhase::Idle;
        self.target = OpenFileTarget::Bound { mount: open.mount.clone(), path: open.path.clone() };
        self.editor.notice = NoticeState::Hidden;
        self.editor.pending_save_bytes.clear();
        if !preserve_collapsed {
            self.editor.collapsed.clear();
        }

        if open.kind != ViewerTargetKind::File {
            self.editor.document = DocumentPhase::Failed(Str::from_static("Kind viewer expects an Envelope file."));
            self.editor.rows.clear();
            self.editor.targets.clear();
            return Ok(());
        }

        if !preserve_collapsed {
            self.editor.document = DocumentPhase::Loading;
            self.editor.rows.clear();
            self.editor.targets.clear();
        }
        let read = ReadFile { mount: open.mount, path: open.path };
        turn.to(path::<Files>(())).ask(&read, &KindReadCtx { generation: self.generation })?;

        Ok(())
    }

    #[stage]
    fn on_probe_pin(&mut self, _probe: ProbePin, _turn: &mut Turn<'_, Self>) -> Result<Reply<ProbePinReply>, Fault> {
        let mut fields = Vec::new();
        if let OpenFileTarget::Bound { path, .. } = &self.target {
            fields.push((Str::from_static("file_path"), Str::copy_str(path.as_str())));
        }
        fields.push((Str::from_static("mode"), Str::from_static(self.mode.label())));
        fields.push((
            Str::from_static("dirty"),
            Str::from_static(if self.is_dirty() {
                "true"
            } else {
                "false"
            }),
        ));

        let summary = match &self.editor.document {
            DocumentPhase::Ready(doc) => {
                fields.push((Str::from_static("kind"), doc.root_name.clone()));
                fields.push((Str::from_static("kind_key"), doc.kind_key_hex()));
                fields.push((Str::from_static("bytes"), text!("{}", doc.byte_len())));
                text!("{} · {} bytes", doc.root_name, doc.byte_len())
            }
            DocumentPhase::Loading => Str::from_static("Kind · loading"),
            DocumentPhase::Failed(detail) => {
                fields.push((Str::from_static("error"), detail.clone()));
                Str::from_static("Kind · error")
            }
            DocumentPhase::Empty => Str::from_static("Kind · empty"),
        };
        Ok(Reply::Now(ProbePinReply { context: Some(PinContext { summary, fields }) }))
    }

    #[answer]
    fn on_file_read(
        &mut self,
        (answered, ctx): (Answered<FileRead>, KindReadCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx.generation != self.generation {
            return Ok(());
        }
        let Answered::Yes(FileRead::Read { bytes }) = answered else {
            self.editor.document = DocumentPhase::Failed(Str::from_static("Envelope file could not be read."));
            return Ok(());
        };
        let raw = turn.read(&bytes).to_vec();
        let OpenFileTarget::Bound { mount, path } = self.target.clone() else {
            return Ok(());
        };
        self.load_envelope_bytes(path, mount, &raw);

        Ok(())
    }

    #[answer]
    fn on_file_written(
        &mut self,
        (answered, ctx): (Answered<FileWritten>, KindWriteCtx),
        _turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let SavePhase::Saving { generation } = self.save_phase else {
            return Ok(());
        };
        if ctx.generation != generation {
            return Ok(());
        }

        self.save_phase = SavePhase::Idle;
        let saved_bytes = core::mem::take(&mut self.editor.pending_save_bytes);

        match answered {
            Answered::Yes(FileWritten::Written) => {
                if let DocumentPhase::Ready(doc) = &mut self.editor.document {
                    doc.mark_saved(saved_bytes);
                }
                self.editor.json_dirty = false;
                self.editor.notice = NoticeState::Visible {
                    tone: AlertTone::Success,
                    title: Str::from_static("Saved Envelope"),
                    detail: text!("Wrote {} canonical bytes.", ctx.byte_count),
                };
            }
            Answered::Yes(FileWritten::ReadOnly) => {
                self.access = MountAccess::ReadOnly;
                self.editor.notice = NoticeState::Visible {
                    tone: AlertTone::Warn,
                    title: Str::from_static("Read-only mount"),
                    detail: Str::from_static(
                        "This branch or mount is read-only. Switch to a writable branch (branch/<name>) to save edits.",
                    ),
                };
            }
            Answered::Yes(FileWritten::Unavailable) => {
                self.editor.notice = NoticeState::Visible {
                    tone: AlertTone::Error,
                    title: Str::from_static("Save unavailable"),
                    detail: Str::from_static("The target file mount is currently unavailable for writing."),
                };
            }
            Answered::Yes(FileWritten::Failed) | Answered::No(_) => {
                self.editor.notice = NoticeState::Visible {
                    tone: AlertTone::Error,
                    title: Str::from_static("Save failed"),
                    detail: Str::from_static("The host could not write the updated Envelope bytes."),
                };
            }
        }

        Ok(())
    }
}
