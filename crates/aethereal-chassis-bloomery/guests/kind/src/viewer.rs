//! Universal read-only `KindViewer` stage actor (`#[stage(label = "Kind", input = AnyEnvelope, probe_pin)]`).

use crate::model::{CodeLine, EnvelopeDocument, TreeRow, format_json_lines, project_rows, tokenize_rust_lines};
use crate::styles::{
    body_pane, chevron_slot, chevron_text, code_gutter, code_line_row, code_scroll, code_text, col_field, col_type,
    col_value, color_swatch, divider_rule, empty_card, empty_detail, empty_title, empty_wrap, field_name_text,
    filter_input, filter_well, flex_spacer, footer_bar, footer_hint, footer_meta, hairline_button,
    hairline_button_text, header_bar, header_bytes, header_kind_pill, header_kind_text, header_left, header_path,
    header_right, indent_spacer, row_hairline, subbar, subbar_actions, subbar_meta, subbar_meta_fixed,
    table_header_col_field, table_header_col_type, table_header_col_value, table_header_label, table_header_row,
    tree_item_shell, tree_row_button, tree_row_leaf, tree_scroll, type_pill, type_pill_text, value_text, viewer_root,
};
use aethereal_actor::{Answered, Anywhere, Beginning, Fault, Portability, Reply, Turn, Upgrades, actor, path};
use aethereal_bloomery_stage::{
    AnyEnvelope, OpenReason, OpenTarget, PinContext, ProbePin, ProbePinReply, StageRect, ViewerTargetKind, stage,
};
use aethereal_data::{Bound, Ephemeral, FilePath, Plain, Str, text};
use aethereal_files::{FileRead, Files, Mount, ReadFile};
use aethereal_lattice::controls::{SegmentItem, SegmentItems, SegmentedControl};
use aethereal_lattice::palette::{Opacity, Palette, Theme};
use aethereal_render::pass::Interface;
use aethereal_ui::prelude::*;
use aethereal_ui::widgets::{Flow, Rich};
use std::collections::BTreeSet;

/// Ask context correlating an in-flight `Files::ReadFile` with the latest [`OpenTarget`] generation.
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "bloomery.kind_viewer.read_ctx")]
pub struct KindReadCtx {
    generation: u64,
}

/// Active read-only view tab inside [`KindViewer`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.kind_viewer.view_mode")]
pub enum ViewMode {
    /// Aligned 3-column `[FIELD | TYPE | VALUE]` interactive tree (default).
    #[default]
    Tree,
    /// Generated Rust `struct` / `enum` definitions from embedded `SchemaNodes`.
    Code,
    /// Canonical pretty-printed ADR-0007 JSON projection.
    Json,
}

impl ViewMode {
    const TREE_ID: u32 = 0;
    const CODE_ID: u32 = 1;
    const JSON_ID: u32 = 2;

    const fn segment_id(self) -> u32 {
        match self {
            Self::Tree => Self::TREE_ID,
            Self::Code => Self::CODE_ID,
            Self::Json => Self::JSON_ID,
        }
    }

    const fn from_segment_id(id: u32) -> Self {
        match id {
            Self::CODE_ID => Self::Code,
            Self::JSON_ID => Self::Json,
            _ => Self::Tree,
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Tree => "Tree",
            Self::Code => "Code",
            Self::Json => "JSON",
        }
    }

    const fn footer_hint(self) -> &'static str {
        match self {
            Self::Tree => "Click any container row to expand or collapse",
            Self::Code => "Rust types generated from embedded SchemaNodes",
            Self::Json => "Read-only canonical ADR-0007 JSON",
        }
    }
}

/// Currently opened file mount and path target.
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

/// Loaded document phase kept inside [`ViewerRuntime`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum DocumentPhase {
    #[default]
    Empty,
    Loading,
    Ready(Box<EnvelopeDocument>),
    Failed(Str),
}

/// Runtime non-wire viewer state held inside [`Ephemeral`].
#[derive(Debug, Default)]
pub struct ViewerRuntime {
    document: DocumentPhase,
    filter_query: String,
    collapsed: BTreeSet<u64>,
    all_collapse_keys: Vec<u64>,
    rows: Vec<TreeRow>,
    code_lines: Vec<CodeLine>,
    json_lines: Vec<CodeLine>,
}

impl ViewerRuntime {
    fn rebuild_rows(&mut self) {
        match &self.document {
            DocumentPhase::Ready(doc) => {
                let projection = project_rows(doc, &self.collapsed, &self.filter_query);
                self.rows = projection.rows;
                self.all_collapse_keys = projection.all_collapse_keys;
            }
            _ => {
                self.rows.clear();
                self.all_collapse_keys.clear();
            }
        }
    }

    fn rebuild_code_and_json_lines(&mut self, palette: &Palette) {
        match &self.document {
            DocumentPhase::Ready(doc) => {
                self.code_lines = tokenize_rust_lines(doc.rust_code.as_str(), palette);
                self.json_lines = format_json_lines(doc.pretty_json.as_str(), palette);
            }
            _ => {
                self.code_lines.clear();
                self.json_lines.clear();
            }
        }
    }
}

/// Universal read-only File Viewer stage for any ADR-0063 [`Envelope`](aethereal_data::Envelope) file.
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
    mode: ViewMode,
    target: OpenFileTarget,
    viewport_rect: ViewportRect,
    viewer: Ephemeral<ViewerRuntime>,
}

aethereal_ui::view! { KindViewer, ui,
    Column { style: viewer_root(&self.palette),
        Row { style: header_bar(&self.palette),
            Row { style: header_left,
                Text { style: header_path(&self.palette), "{self.header_path_label()}" }
                Row { show: self.has_document(), style: header_kind_pill(&self.palette),
                    Text { style: header_kind_text(&self.palette), "{self.header_kind_label()}" }
                }
                Text { show: self.has_document(), style: header_bytes(&self.palette), "{self.header_size_label()}" }
            }
            Row { style: header_right,
                SegmentedControl {
                    name: mode_segment,
                    palette: self.palette,
                    options: self.mode_items(),
                    selected: self.mode.segment_id(),
                    disabled: false,
                    choose => self.on_select_mode(),
                }
            }
        }
        Column { style: divider_rule(&self.palette) }
        Row { show: self.show_tree(), style: subbar(&self.palette),
            Row { style: filter_well(&self.palette),
                TextInput { ..,
                    name: filter_input,
                    style: filter_input(&self.palette),
                    text: self.viewer.filter_query.clone(),
                    placeholder: Str::from_static("Filter fields, types, or values..."),
                    most_lines: 1,
                    enter: Enter::Submits,
                    read_only: false,
                    change => self.on_filter_change(),
                }
            }
            Column { style: flex_spacer }
            Row { style: subbar_actions,
                Text { style: subbar_meta_fixed(&self.palette), "{self.row_count_label()}" }
                Button {
                    name: expand_all_btn,
                    disabled: !self.can_expand_all(),
                    style: hairline_button(&self.palette, !self.can_expand_all()),
                    click => self.on_expand_all(),
                    Text { style: hairline_button_text(&self.palette, !self.can_expand_all()), "Expand All" }
                }
                Button {
                    name: collapse_all_btn,
                    disabled: !self.can_collapse_all(),
                    style: hairline_button(&self.palette, !self.can_collapse_all()),
                    click => self.on_collapse_all(),
                    Text { style: hairline_button_text(&self.palette, !self.can_collapse_all()), "Collapse" }
                }
            }
        }
        Column { show: self.show_tree(), style: divider_rule(&self.palette) }
        Row { show: self.show_tree(), style: table_header_row(&self.palette),
            Row { style: table_header_col_field,
                Text { style: table_header_label(&self.palette), "FIELD" }
            }
            Row { style: table_header_col_type,
                Text { style: table_header_label(&self.palette), "TYPE" }
            }
            Row { style: table_header_col_value,
                Text { style: table_header_label(&self.palette), "VALUE" }
            }
        }
        Column { show: self.show_tree(), style: divider_rule(&self.palette) }
        Row { show: self.show_code(), style: subbar(&self.palette),
            Text { style: subbar_meta(&self.palette), "{self.code_subbar_label()}" }
            Column { style: flex_spacer }
            Text { style: subbar_meta_fixed(&self.palette), "{self.schema_nodes_label()}" }
        }
        Column { show: self.show_code(), style: divider_rule(&self.palette) }
        Row { show: self.show_json(), style: subbar(&self.palette),
            Text { style: subbar_meta(&self.palette), "{self.json_subbar_label()}" }
            Column { style: flex_spacer }
            Text { style: subbar_meta_fixed(&self.palette), "{self.json_lines_label()}" }
        }
        Column { show: self.show_json(), style: divider_rule(&self.palette) }
        Column { style: body_pane(&self.palette),
            Column { show: self.is_empty(), style: empty_wrap,
                Column { style: empty_card(&self.palette),
                    Text { style: empty_title(&self.palette), "No Envelope loaded" }
                    Text {
                        style: empty_detail(&self.palette),
                        "Open any self-describing ADR-0063 Envelope file to inspect its schema-typed fields, Rust types, and canonical JSON."
                    }
                }
            }
            Column { show: self.is_loading(), style: empty_wrap,
                Column { style: empty_card(&self.palette),
                    Text { style: empty_title(&self.palette), "Loading Envelope..." }
                    Text { style: empty_detail(&self.palette), "{self.header_path_label()}" }
                }
            }
            Column { show: self.is_failed(), style: empty_wrap,
                Column { style: empty_card(&self.palette),
                    Text { style: empty_title(&self.palette), "Cannot inspect Envelope" }
                    Text { style: empty_detail(&self.palette), "{self.failed_detail()}" }
                }
            }
            Column { show: self.show_tree_empty_filter(), style: empty_wrap,
                Column { style: empty_card(&self.palette),
                    Text { style: empty_title(&self.palette), "No matching fields" }
                    Text {
                        style: empty_detail(&self.palette),
                        "Clear or adjust the filter query to show fields in this Envelope."
                    }
                }
            }
            Scroll { ..,
                name: tree_scroll,
                show: self.show_tree_rows(),
                style: tree_scroll(&self.palette),
                selects: Selects::Texts,
                items: self.viewer.rows.clone() as row key row.key,
                Column { style: tree_item_shell,
                    Button {
                        show: row.is_expandable(),
                        style: tree_row_button(&self.palette),
                        click => self.on_toggle_collapse(row.id),
                        Row { style: col_field,
                            Column { show: row.is_indented(), style: indent_spacer(row.depth) }
                            Row { style: chevron_slot,
                                Text { style: chevron_text(&self.palette), "{row.chevron_glyph()}" }
                            }
                            Text { style: field_name_text(&self.palette), text: row.name.clone() }
                        }
                        Row { style: col_type,
                            Row { style: type_pill(&self.palette, row.type_category),
                                Text { style: type_pill_text(&self.palette, row.type_category), text: row.type_badge.clone() }
                            }
                        }
                        Row { style: col_value,
                            Column { show: row.has_swatch(), style: color_swatch(&self.palette, row.swatch_colour()) }
                            Text { style: value_text(&self.palette, row.value_muted), text: row.value.clone() }
                        }
                    }
                    Row { show: !row.is_expandable(), style: tree_row_leaf,
                        Row { style: col_field,
                            Column { show: row.is_indented(), style: indent_spacer(row.depth) }
                            Row { style: chevron_slot }
                            Text { style: field_name_text(&self.palette), text: row.name.clone() }
                        }
                        Row { style: col_type,
                            Row { style: type_pill(&self.palette, row.type_category),
                                Text { style: type_pill_text(&self.palette, row.type_category), text: row.type_badge.clone() }
                            }
                        }
                        Row { style: col_value,
                            Column { show: row.has_swatch(), style: color_swatch(&self.palette, row.swatch_colour()) }
                            Text { style: value_text(&self.palette, row.value_muted), text: row.value.clone() }
                        }
                    }
                    Column { style: row_hairline(&self.palette) }
                }
            }
            Scroll { ..,
                name: code_scroll,
                show: self.show_code(),
                style: code_scroll(&self.palette),
                selects: Selects::Texts,
                items: self.viewer.code_lines.clone() as line key line.number,
                Row { style: code_line_row,
                    Text { style: code_gutter(&self.palette), text: line.gutter }
                    Rich { .., style: code_text(&self.palette), runs: line.runs, flow: Flow::BreakWord }
                }
            }
            Scroll { ..,
                name: json_scroll,
                show: self.show_json(),
                style: code_scroll(&self.palette),
                selects: Selects::Texts,
                items: self.viewer.json_lines.clone() as line key line.number,
                Row { style: code_line_row,
                    Text { style: code_gutter(&self.palette), text: line.gutter }
                    Rich { .., style: code_text(&self.palette), runs: line.runs, flow: Flow::BreakWord }
                }
            }
        }
        Column { show: self.has_document(), style: divider_rule(&self.palette) }
        Row { show: self.has_document(), style: footer_bar(&self.palette),
            Text { style: footer_meta(&self.palette), "{self.footer_identity_label()}" }
            Column { style: flex_spacer }
            Text { style: footer_hint(&self.palette), "{self.mode.footer_hint()}" }
        }
    }
}

impl Controls for KindViewer {}

#[aethereal_ui::events]
impl KindViewer {
    fn on_select_mode(&mut self, segment_id: u32) {
        self.mode = ViewMode::from_segment_id(segment_id);
    }

    fn on_filter_change(&mut self, value: String) {
        self.viewer.filter_query = value;
        self.viewer.rebuild_rows();
    }

    fn on_toggle_collapse(&mut self, row_id: u64) {
        let Some(key) = self.viewer.rows.get(row_id as usize).and_then(TreeRow::collapse_key) else {
            return;
        };
        if !self.viewer.collapsed.remove(&key) {
            self.viewer.collapsed.insert(key);
        }
        self.viewer.rebuild_rows();
    }

    fn on_expand_all(&mut self) {
        if self.viewer.collapsed.is_empty() {
            return;
        }
        self.viewer.collapsed.clear();
        self.viewer.rebuild_rows();
    }

    fn on_collapse_all(&mut self) {
        let keys = self.viewer.all_collapse_keys.clone();
        if keys.is_empty() {
            return;
        }
        self.viewer.collapsed.extend(keys);
        self.viewer.rebuild_rows();
    }
}

impl KindViewer {
    /// Returns the embedded UI [`Screen`] for headless layout inspection tests.
    #[must_use]
    pub const fn screen(&self) -> &Screen {
        &self.ui
    }

    /// Returns the active [`ViewMode`].
    #[must_use]
    pub const fn view_mode(&self) -> ViewMode {
        self.mode
    }

    /// Returns the current filter query text.
    #[must_use]
    pub fn filter_query(&self) -> &str {
        self.viewer.filter_query.as_str()
    }

    /// Returns the number of currently collapsed container paths.
    #[must_use]
    pub fn collapsed_count(&self) -> usize {
        self.viewer.collapsed.len()
    }

    /// Applies an explicit [`Theme`] palette (used for 4-theme layout verification across `Theme::ALL`).
    pub fn set_theme(&mut self, theme: Theme) {
        self.palette = Palette::of(theme, Opacity::Solid);
        self.dark = theme != Theme::Bloom;
        self.viewer.rebuild_code_and_json_lines(&self.palette);
    }

    /// Loads `bytes` directly into the viewer state (used by `on_file_read` and headless layout tests).
    pub fn load_envelope_bytes(&mut self, path_label: FilePath, mount: Mount, bytes: &[u8]) {
        self.target = OpenFileTarget::Bound { mount, path: path_label };
        match EnvelopeDocument::from_envelope_bytes(bytes) {
            Ok(doc) => {
                self.viewer.document = DocumentPhase::Ready(Box::new(doc));
                self.viewer.rebuild_rows();
                self.viewer.rebuild_code_and_json_lines(&self.palette);
            }
            Err(detail) => {
                self.viewer.document = DocumentPhase::Failed(detail);
                self.viewer.rows.clear();
                self.viewer.all_collapse_keys.clear();
                self.viewer.code_lines.clear();
                self.viewer.json_lines.clear();
            }
        }
    }

    /// Returns a read-only reference to the loaded [`EnvelopeDocument`], if ready.
    #[must_use]
    pub fn document(&self) -> Option<&EnvelopeDocument> {
        match &self.viewer.document {
            DocumentPhase::Ready(doc) => Some(doc.as_ref()),
            _ => None,
        }
    }

    fn mode_items(&self) -> SegmentItems {
        SegmentItems::from_iter([
            SegmentItem::new(ViewMode::TREE_ID, Str::from_static("Tree")),
            SegmentItem::new(ViewMode::CODE_ID, Str::from_static("Code")),
            SegmentItem::new(ViewMode::JSON_ID, Str::from_static("JSON")),
        ])
    }

    fn is_empty(&self) -> bool {
        matches!(self.viewer.document, DocumentPhase::Empty)
    }

    fn is_loading(&self) -> bool {
        matches!(self.viewer.document, DocumentPhase::Loading)
    }

    fn is_failed(&self) -> bool {
        matches!(self.viewer.document, DocumentPhase::Failed(_))
    }

    fn has_document(&self) -> bool {
        matches!(self.viewer.document, DocumentPhase::Ready(_))
    }

    fn show_tree(&self) -> bool {
        self.has_document() && matches!(self.mode, ViewMode::Tree)
    }

    fn show_tree_rows(&self) -> bool {
        self.show_tree() && !self.viewer.rows.is_empty()
    }

    fn show_tree_empty_filter(&self) -> bool {
        self.show_tree() && self.viewer.rows.is_empty()
    }

    fn show_code(&self) -> bool {
        self.has_document() && matches!(self.mode, ViewMode::Code)
    }

    fn show_json(&self) -> bool {
        self.has_document() && matches!(self.mode, ViewMode::Json)
    }

    fn can_expand_all(&self) -> bool {
        !self.viewer.collapsed.is_empty()
    }

    fn can_collapse_all(&self) -> bool {
        !self.viewer.all_collapse_keys.is_empty()
            && self.viewer.all_collapse_keys.iter().any(|key| !self.viewer.collapsed.contains(key))
    }

    fn header_path_label(&self) -> Str {
        match &self.target {
            OpenFileTarget::Unbound => Str::from_static("Kind Viewer"),
            OpenFileTarget::Bound { path, .. } => Str::copy_str(path.as_str()),
        }
    }

    fn header_kind_label(&self) -> Str {
        match &self.viewer.document {
            DocumentPhase::Ready(doc) => doc.root_name.clone(),
            _ => Str::empty(),
        }
    }

    fn header_size_label(&self) -> Str {
        match &self.viewer.document {
            DocumentPhase::Ready(doc) => text!("{} B", doc.byte_len()),
            _ => Str::empty(),
        }
    }

    fn row_count_label(&self) -> Str {
        let count = self.viewer.rows.len();
        if count == 1 {
            Str::from_static("1 row")
        } else {
            text!("{count} rows")
        }
    }

    fn code_subbar_label(&self) -> Str {
        match &self.viewer.document {
            DocumentPhase::Ready(doc) => text!("Rust schema · {} · key {}", doc.root_name, doc.kind_key_hex()),
            _ => Str::empty(),
        }
    }

    fn schema_nodes_label(&self) -> Str {
        match &self.viewer.document {
            DocumentPhase::Ready(doc) => text!("{} SchemaNodes", doc.schema_node_count()),
            _ => Str::empty(),
        }
    }

    fn json_subbar_label(&self) -> Str {
        match &self.viewer.document {
            DocumentPhase::Ready(doc) => text!("Canonical ADR-0007 JSON · {}", doc.root_name),
            _ => Str::empty(),
        }
    }

    fn json_lines_label(&self) -> Str {
        let lines = self.viewer.json_lines.len();
        let bytes = match &self.viewer.document {
            DocumentPhase::Ready(doc) => doc.byte_len(),
            _ => 0,
        };
        if lines == 1 {
            text!("1 line · {bytes} B")
        } else {
            text!("{lines} lines · {bytes} B")
        }
    }

    fn footer_identity_label(&self) -> Str {
        match &self.viewer.document {
            DocumentPhase::Ready(doc) => {
                text!("{} · key {} · {} SchemaNodes", doc.root_name, doc.kind_key_hex(), doc.schema_node_count())
            }
            _ => Str::empty(),
        }
    }

    fn failed_detail(&self) -> Str {
        match &self.viewer.document {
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
            mode: ViewMode::Tree,
            target: OpenFileTarget::Unbound,
            viewport_rect: ViewportRect::Unset,
            viewer: Ephemeral::new(ViewerRuntime::default()),
        };
        stage::begin_viewer(config.name, turn)?;
        Ok(viewer)
    }

    #[stage]
    fn summary(&self) -> Str {
        match &self.viewer.document {
            DocumentPhase::Ready(doc) => text!("{} · {} B", doc.root_name, doc.byte_len()),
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
        self.viewer.rebuild_code_and_json_lines(&self.palette);
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
    fn on_set_theme(&mut self, theme: Theme) -> Result<(), Fault> {
        self.set_theme(theme);
        Ok(())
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
        let preserve_view_state = open.reason == OpenReason::BranchUpdated;
        self.generation = self.generation.saturating_add(1);
        self.target = OpenFileTarget::Bound { mount: open.mount.clone(), path: open.path.clone() };
        if !preserve_view_state {
            self.viewer.collapsed.clear();
            self.viewer.filter_query.clear();
        }

        if open.kind != ViewerTargetKind::File {
            self.viewer.document = DocumentPhase::Failed(Str::from_static("Kind viewer expects an Envelope file."));
            self.viewer.rows.clear();
            self.viewer.all_collapse_keys.clear();
            self.viewer.code_lines.clear();
            self.viewer.json_lines.clear();
            return Ok(());
        }

        if !preserve_view_state {
            self.viewer.document = DocumentPhase::Loading;
            self.viewer.rows.clear();
            self.viewer.all_collapse_keys.clear();
            self.viewer.code_lines.clear();
            self.viewer.json_lines.clear();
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

        let summary = match &self.viewer.document {
            DocumentPhase::Ready(doc) => {
                fields.push((Str::from_static("kind"), doc.root_name.clone()));
                fields.push((Str::from_static("kind_key"), doc.kind_key_hex()));
                fields.push((Str::from_static("schema_nodes"), text!("{}", doc.schema_node_count())));
                fields.push((Str::from_static("bytes"), text!("{}", doc.byte_len())));
                text!("{} · {} B", doc.root_name, doc.byte_len())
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
            self.viewer.document = DocumentPhase::Failed(Str::from_static("Envelope file could not be read."));
            return Ok(());
        };
        let raw = turn.read(&bytes).to_vec();
        let OpenFileTarget::Bound { mount, path } = self.target.clone() else {
            return Ok(());
        };
        self.load_envelope_bytes(path, mount, &raw);

        Ok(())
    }
}
