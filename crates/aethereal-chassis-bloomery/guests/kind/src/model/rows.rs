//! Flat UI row projection turning an [`EnvelopeDocument`] tree into virtualized, keyed [`EditorRow`] items.

use super::codec::{integer_name, type_label};
use super::{EnumPayload, EnvelopeDocument, NodePath, OptionalValue, PathStep, StructLayoutKind, ValueNode};
use aethereal_data::{Float, SchemaNode, SchemaNodes, Str, text};
use aethereal_lattice::controls::Options;
use std::collections::BTreeSet;

/// One inline numeric cell rendered inside a compact vector/tuple row (`Vec2`, `Vec3`, `Vec4`, `[f32; 3]`, `[u8; 4]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactCell {
    pub index: u32,
    pub label: Str,
    pub value: String,
    pub invalid: bool,
}

/// Interactive control layout for one projected row in [`KindViewer`](crate::KindViewer).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    Section,
    Bool,
    Text,
    Enum,
    Optional,
    CompactVector,
    MapKey,
}

/// Whether this row can be removed from a parent dynamic collection (`Vec`, `Set`, `Map`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemovableSlot {
    Fixed,
    Removable { parent_path: NodePath, index: usize },
}

/// Action routing entry paired 1-to-1 with each [`EditorRow::id`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowTarget {
    pub path: NodePath,
    pub collapse_key: u64,
    pub removable: RemovableSlot,
    pub map_entry_index: usize,
}

/// One projected flat row rendered inside [`KindViewer`](crate::KindViewer)'s scrollable schema editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorRow {
    pub id: u64,
    pub key: u64,
    pub depth: u32,
    pub kind: RowKind,
    pub label: Str,
    pub type_badge: Str,
    pub summary: Str,
    pub collapsed: bool,
    pub can_add: bool,
    pub can_remove: bool,
    pub bool_value: bool,
    pub text_value: String,
    pub placeholder: Str,
    pub invalid: bool,
    pub error_message: Str,
    pub variant_options: Options,
    pub chosen_variant: u32,
    pub compact_cells: Vec<CompactCell>,
}

impl EditorRow {
    #[must_use]
    pub const fn is_section(&self) -> bool {
        matches!(self.kind, RowKind::Section)
    }

    #[must_use]
    pub const fn is_bool(&self) -> bool {
        matches!(self.kind, RowKind::Bool)
    }

    #[must_use]
    pub const fn is_text(&self) -> bool {
        matches!(self.kind, RowKind::Text | RowKind::MapKey)
    }

    #[must_use]
    pub const fn is_enum(&self) -> bool {
        matches!(self.kind, RowKind::Enum)
    }

    #[must_use]
    pub const fn is_optional(&self) -> bool {
        matches!(self.kind, RowKind::Optional)
    }

    #[must_use]
    pub const fn is_compact_vector(&self) -> bool {
        matches!(self.kind, RowKind::CompactVector)
    }

    #[must_use]
    pub const fn is_map_key(&self) -> bool {
        matches!(self.kind, RowKind::MapKey)
    }

    #[must_use]
    pub const fn disclosure_glyph(&self) -> &'static str {
        if self.collapsed {
            "▸"
        } else {
            "▾"
        }
    }

    #[must_use]
    pub const fn bool_label(&self) -> &'static str {
        if self.bool_value {
            "true"
        } else {
            "false"
        }
    }

    #[must_use]
    pub const fn option_label(&self) -> &'static str {
        if self.bool_value {
            "Some"
        } else {
            "None"
        }
    }
}

/// Projects `doc` into visible flat rows and parallel target records, honoring `collapsed` section keys.
#[must_use]
pub fn project_rows(doc: &EnvelopeDocument, collapsed: &BTreeSet<u64>) -> (Vec<EditorRow>, Vec<RowTarget>) {
    let mut ctx = Projector { schema: &doc.schema, collapsed, rows: Vec::new(), targets: Vec::new() };
    let root_path = NodePath::default();
    let root_label = doc.root_name.clone();
    ctx.visit(&doc.root, &root_path, root_label, Str::empty(), 0, RemovableSlot::Fixed, true);
    (ctx.rows, ctx.targets)
}

struct Projector<'a> {
    schema: &'a SchemaNodes,
    collapsed: &'a BTreeSet<u64>,
    rows: Vec<EditorRow>,
    targets: Vec<RowTarget>,
}

impl Projector<'_> {
    fn push_row(&mut self, mut row: EditorRow, target: RowTarget) {
        let id = self.rows.len() as u64;
        row.id = id;
        self.rows.push(row);

        self.targets.push(target);
    }

    #[allow(clippy::too_many_arguments, reason = "tree traversal carries node metadata and parent slot")]
    fn visit(
        &mut self,
        node: &ValueNode,
        path: &NodePath,
        label: Str,
        wrapper_badge: Str,
        depth: u32,
        removable: RemovableSlot,
        is_root: bool,
    ) {
        // Unwrap single-field newtype structs (`Materials(Vec<Material>)`, `BoneId(u32)`) cleanly while keeping their
        // domain type name as the type badge.
        if let ValueNode::Struct { name, layout: StructLayoutKind::Single, fields } = node {
            if let Some(only) = fields.first() {
                let badge = if wrapper_badge.is_empty() {
                    name.clone()
                } else {
                    wrapper_badge
                };
                let child_path = path.child(PathStep::Field(0));
                self.visit(&only.value, &child_path, label, badge, depth, removable, is_root);

                return;
            }
        }

        let key = path.stable_key();
        let can_remove = matches!(removable, RemovableSlot::Removable { .. });

        if node.is_compact_numeric_group() {
            self.visit_compact_vector(node, path, key, label, wrapper_badge, depth, removable);
            return;
        }

        match node {
            ValueNode::Bool(flag) => {
                let badge = pick_badge(wrapper_badge, Str::from_static("bool"));
                self.push_row(
                    EditorRow {
                        id: 0,
                        key,
                        depth,
                        kind: RowKind::Bool,
                        label,
                        type_badge: badge,
                        summary: Str::empty(),
                        collapsed: false,
                        can_add: false,
                        can_remove,
                        bool_value: *flag,
                        text_value: String::new(),
                        placeholder: Str::empty(),
                        invalid: false,
                        error_message: Str::empty(),
                        variant_options: Options::default(),
                        chosen_variant: 0,
                        compact_cells: Vec::new(),
                    },
                    RowTarget { path: path.clone(), collapse_key: key, removable, map_entry_index: 0 },
                );
            }
            ValueNode::Integer { kind, text: raw, valid } => {
                let badge = pick_badge(wrapper_badge, Str::from_static(integer_name(*kind)));
                let err = valid.error_message().map_or_else(Str::empty, Str::copy_str);
                self.push_row(
                    EditorRow {
                        id: 0,
                        key,
                        depth,
                        kind: RowKind::Text,
                        label,
                        type_badge: badge,
                        summary: Str::empty(),
                        collapsed: false,
                        can_add: false,
                        can_remove,
                        bool_value: false,
                        text_value: raw.clone(),
                        placeholder: Str::from_static("0"),
                        invalid: valid.is_invalid(),
                        error_message: err,
                        variant_options: Options::default(),
                        chosen_variant: 0,
                        compact_cells: Vec::new(),
                    },
                    RowTarget { path: path.clone(), collapse_key: key, removable, map_entry_index: 0 },
                );
            }
            ValueNode::Float { kind, text: raw, valid } => {
                let default_badge = match kind {
                    Float::F32 => Str::from_static("f32"),
                    Float::F64 => Str::from_static("f64"),
                };
                let badge = pick_badge(wrapper_badge, default_badge);
                let err = valid.error_message().map_or_else(Str::empty, Str::copy_str);
                self.push_row(
                    EditorRow {
                        id: 0,
                        key,
                        depth,
                        kind: RowKind::Text,
                        label,
                        type_badge: badge,
                        summary: Str::empty(),
                        collapsed: false,
                        can_add: false,
                        can_remove,
                        bool_value: false,
                        text_value: raw.clone(),
                        placeholder: Str::from_static("0.0"),
                        invalid: valid.is_invalid(),
                        error_message: err,
                        variant_options: Options::default(),
                        chosen_variant: 0,
                        compact_cells: Vec::new(),
                    },
                    RowTarget { path: path.clone(), collapse_key: key, removable, map_entry_index: 0 },
                );
            }
            ValueNode::Text(raw) => {
                let badge = pick_badge(wrapper_badge, Str::from_static("str"));
                self.push_row(
                    EditorRow {
                        id: 0,
                        key,
                        depth,
                        kind: RowKind::Text,
                        label,
                        type_badge: badge,
                        summary: Str::empty(),
                        collapsed: false,
                        can_add: false,
                        can_remove,
                        bool_value: false,
                        text_value: raw.clone(),
                        placeholder: Str::from_static("empty"),
                        invalid: false,
                        error_message: Str::empty(),
                        variant_options: Options::default(),
                        chosen_variant: 0,
                        compact_cells: Vec::new(),
                    },
                    RowTarget { path: path.clone(), collapse_key: key, removable, map_entry_index: 0 },
                );
            }
            ValueNode::Bytes { hex, valid } => {
                let badge = pick_badge(wrapper_badge, Str::from_static("bytes (hex)"));
                let err = valid.error_message().map_or_else(Str::empty, Str::copy_str);
                self.push_row(
                    EditorRow {
                        id: 0,
                        key,
                        depth,
                        kind: RowKind::Text,
                        label,
                        type_badge: badge,
                        summary: Str::empty(),
                        collapsed: false,
                        can_add: false,
                        can_remove,
                        bool_value: false,
                        text_value: hex.clone(),
                        placeholder: Str::from_static("hex bytes"),
                        invalid: valid.is_invalid(),
                        error_message: err,
                        variant_options: Options::default(),
                        chosen_variant: 0,
                        compact_cells: Vec::new(),
                    },
                    RowTarget { path: path.clone(), collapse_key: key, removable, map_entry_index: 0 },
                );
            }
            ValueNode::ByteArray { length, hex, valid } => {
                let badge = pick_badge(wrapper_badge, text!("[u8; {length}] hex"));
                let err = valid.error_message().map_or_else(Str::empty, Str::copy_str);
                self.push_row(
                    EditorRow {
                        id: 0,
                        key,
                        depth,
                        kind: RowKind::Text,
                        label,
                        type_badge: badge,
                        summary: Str::empty(),
                        collapsed: false,
                        can_add: false,
                        can_remove,
                        bool_value: false,
                        text_value: hex.clone(),
                        placeholder: text!("{} hex chars", length * 2),
                        invalid: valid.is_invalid(),
                        error_message: err,
                        variant_options: Options::default(),
                        chosen_variant: 0,
                        compact_cells: Vec::new(),
                    },
                    RowTarget { path: path.clone(), collapse_key: key, removable, map_entry_index: 0 },
                );
            }
            ValueNode::JsonText { text: raw, valid } => {
                let badge = pick_badge(wrapper_badge, Str::from_static("json"));
                let err = valid.error_message().map_or_else(Str::empty, Str::copy_str);
                self.push_row(
                    EditorRow {
                        id: 0,
                        key,
                        depth,
                        kind: RowKind::Text,
                        label,
                        type_badge: badge,
                        summary: Str::empty(),
                        collapsed: false,
                        can_add: false,
                        can_remove,
                        bool_value: false,
                        text_value: raw.clone(),
                        placeholder: Str::from_static("null"),
                        invalid: valid.is_invalid(),
                        error_message: err,
                        variant_options: Options::default(),
                        chosen_variant: 0,
                        compact_cells: Vec::new(),
                    },
                    RowTarget { path: path.clone(), collapse_key: key, removable, map_entry_index: 0 },
                );
            }
            ValueNode::Optional { inner_node, state, .. } => {
                let badge = pick_badge(wrapper_badge, text!("Option<{}>", type_label(self.schema, *inner_node, 0)));
                let is_some = matches!(state, OptionalValue::Present(_));
                self.push_row(
                    EditorRow {
                        id: 0,
                        key,
                        depth,
                        kind: RowKind::Optional,
                        label: label.clone(),
                        type_badge: badge,
                        summary: Str::empty(),
                        collapsed: false,
                        can_add: false,
                        can_remove,
                        bool_value: is_some,
                        text_value: String::new(),
                        placeholder: Str::empty(),
                        invalid: false,
                        error_message: Str::empty(),
                        variant_options: Options::default(),
                        chosen_variant: 0,
                        compact_cells: Vec::new(),
                    },
                    RowTarget { path: path.clone(), collapse_key: key, removable, map_entry_index: 0 },
                );
                if let OptionalValue::Present(inner) = state {
                    let child_path = path.child(PathStep::OptionInner);
                    self.visit(
                        inner,
                        &child_path,
                        Str::from_static("value"),
                        Str::empty(),
                        depth + 1,
                        RemovableSlot::Fixed,
                        false,
                    );
                }
            }
            ValueNode::Sequence { element_node, items } => {
                let elem_type = type_label(self.schema, *element_node, 0);
                let badge = pick_badge(wrapper_badge, text!("Vec<{elem_type}>"));
                let summary = count_label(items.len(), "item", "items");
                let is_collapsed = !is_root && self.collapsed.contains(&key);
                self.push_row(
                    EditorRow {
                        id: 0,
                        key,
                        depth,
                        kind: RowKind::Section,
                        label,
                        type_badge: badge,
                        summary,
                        collapsed: is_collapsed,
                        can_add: true,
                        can_remove,
                        bool_value: false,
                        text_value: String::new(),
                        placeholder: Str::empty(),
                        invalid: false,
                        error_message: Str::empty(),
                        variant_options: Options::default(),
                        chosen_variant: 0,
                        compact_cells: Vec::new(),
                    },
                    RowTarget { path: path.clone(), collapse_key: key, removable, map_entry_index: 0 },
                );
                if !is_collapsed {
                    for (idx, item) in items.iter().enumerate() {
                        let item_path = path.child(PathStep::Index(idx));
                        self.visit(
                            item,
                            &item_path,
                            text!("[{idx}]"),
                            Str::empty(),
                            depth + 1,
                            RemovableSlot::Removable { parent_path: path.clone(), index: idx },
                            false,
                        );
                    }
                }
            }
            ValueNode::Set { element_node, items } => {
                let elem_type = type_label(self.schema, *element_node, 0);
                let badge = pick_badge(wrapper_badge, text!("Set<{elem_type}>"));
                let summary = count_label(items.len(), "item", "items");
                let is_collapsed = !is_root && self.collapsed.contains(&key);
                self.push_row(
                    EditorRow {
                        id: 0,
                        key,
                        depth,
                        kind: RowKind::Section,
                        label,
                        type_badge: badge,
                        summary,
                        collapsed: is_collapsed,
                        can_add: true,
                        can_remove,
                        bool_value: false,
                        text_value: String::new(),
                        placeholder: Str::empty(),
                        invalid: false,
                        error_message: Str::empty(),
                        variant_options: Options::default(),
                        chosen_variant: 0,
                        compact_cells: Vec::new(),
                    },
                    RowTarget { path: path.clone(), collapse_key: key, removable, map_entry_index: 0 },
                );
                if !is_collapsed {
                    for (idx, item) in items.iter().enumerate() {
                        let item_path = path.child(PathStep::Index(idx));
                        self.visit(
                            item,
                            &item_path,
                            text!("[{idx}]"),
                            Str::empty(),
                            depth + 1,
                            RemovableSlot::Removable { parent_path: path.clone(), index: idx },
                            false,
                        );
                    }
                }
            }
            ValueNode::Array { element_node, length, items, .. } => {
                let elem_type = type_label(self.schema, *element_node, 0);
                let badge = pick_badge(wrapper_badge, text!("[{elem_type}; {length}]"));
                let summary = text!("fixed ({length})");
                let is_collapsed = !is_root && self.collapsed.contains(&key);
                self.push_row(
                    EditorRow {
                        id: 0,
                        key,
                        depth,
                        kind: RowKind::Section,
                        label,
                        type_badge: badge,
                        summary,
                        collapsed: is_collapsed,
                        can_add: false,
                        can_remove,
                        bool_value: false,
                        text_value: String::new(),
                        placeholder: Str::empty(),
                        invalid: false,
                        error_message: Str::empty(),
                        variant_options: Options::default(),
                        chosen_variant: 0,
                        compact_cells: Vec::new(),
                    },
                    RowTarget { path: path.clone(), collapse_key: key, removable, map_entry_index: 0 },
                );
                if !is_collapsed {
                    for (idx, item) in items.iter().enumerate() {
                        let item_path = path.child(PathStep::Index(idx));
                        self.visit(
                            item,
                            &item_path,
                            text!("[{idx}]"),
                            Str::empty(),
                            depth + 1,
                            RemovableSlot::Fixed,
                            false,
                        );
                    }
                }
            }
            ValueNode::Map { key_node, value_node, entries } => {
                let key_type = type_label(self.schema, *key_node, 0);
                let val_type = type_label(self.schema, *value_node, 0);
                let badge = pick_badge(wrapper_badge, text!("Map<{key_type}, {val_type}>"));
                let summary = count_label(entries.len(), "entry", "entries");
                let is_collapsed = !is_root && self.collapsed.contains(&key);
                self.push_row(
                    EditorRow {
                        id: 0,
                        key,
                        depth,
                        kind: RowKind::Section,
                        label,
                        type_badge: badge,
                        summary,
                        collapsed: is_collapsed,
                        can_add: true,
                        can_remove,
                        bool_value: false,
                        text_value: String::new(),
                        placeholder: Str::empty(),
                        invalid: false,
                        error_message: Str::empty(),
                        variant_options: Options::default(),
                        chosen_variant: 0,
                        compact_cells: Vec::new(),
                    },
                    RowTarget { path: path.clone(), collapse_key: key, removable, map_entry_index: 0 },
                );
                if !is_collapsed {
                    for (idx, entry) in entries.iter().enumerate() {
                        let entry_key_id = key.wrapping_mul(31).wrapping_add(idx as u64).wrapping_add(17);
                        let err = entry.key_valid.error_message().map_or_else(Str::empty, Str::copy_str);
                        self.push_row(
                            EditorRow {
                                id: 0,
                                key: entry_key_id,
                                depth: depth + 1,
                                kind: RowKind::MapKey,
                                label: text!("key[{idx}]"),
                                type_badge: key_type.clone(),
                                summary: Str::empty(),
                                collapsed: false,
                                can_add: false,
                                can_remove: true,
                                bool_value: false,
                                text_value: entry.key_text.clone(),
                                placeholder: Str::from_static("key"),
                                invalid: entry.key_valid.is_invalid(),
                                error_message: err,
                                variant_options: Options::default(),
                                chosen_variant: 0,
                                compact_cells: Vec::new(),
                            },
                            RowTarget {
                                path: path.clone(),
                                collapse_key: entry_key_id,
                                removable: RemovableSlot::Removable { parent_path: path.clone(), index: idx },
                                map_entry_index: idx,
                            },
                        );
                        let val_path = path.child(PathStep::MapValue(idx));
                        self.visit(
                            &entry.value,
                            &val_path,
                            Str::from_static("value"),
                            Str::empty(),
                            depth + 2,
                            RemovableSlot::Fixed,
                            false,
                        );
                    }
                }
            }
            ValueNode::Tuple { elements } => {
                let badge = pick_badge(wrapper_badge, text!("tuple({})", elements.len()));
                let summary = count_label(elements.len(), "item", "items");
                let is_collapsed = !is_root && self.collapsed.contains(&key);
                self.push_row(
                    EditorRow {
                        id: 0,
                        key,
                        depth,
                        kind: RowKind::Section,
                        label,
                        type_badge: badge,
                        summary,
                        collapsed: is_collapsed,
                        can_add: false,
                        can_remove,
                        bool_value: false,
                        text_value: String::new(),
                        placeholder: Str::empty(),
                        invalid: false,
                        error_message: Str::empty(),
                        variant_options: Options::default(),
                        chosen_variant: 0,
                        compact_cells: Vec::new(),
                    },
                    RowTarget { path: path.clone(), collapse_key: key, removable, map_entry_index: 0 },
                );
                if !is_collapsed {
                    for (idx, elem) in elements.iter().enumerate() {
                        let elem_path = path.child(PathStep::Index(idx));
                        self.visit(
                            elem,
                            &elem_path,
                            text!("[{idx}]"),
                            Str::empty(),
                            depth + 1,
                            RemovableSlot::Fixed,
                            false,
                        );
                    }
                }
            }
            ValueNode::Struct { name, fields, .. } => {
                let badge = pick_badge(wrapper_badge, name.clone());
                let summary = count_label(fields.len(), "field", "fields");
                let is_collapsed = !is_root && self.collapsed.contains(&key);
                self.push_row(
                    EditorRow {
                        id: 0,
                        key,
                        depth,
                        kind: RowKind::Section,
                        label,
                        type_badge: badge,
                        summary,
                        collapsed: is_collapsed,
                        can_add: false,
                        can_remove,
                        bool_value: false,
                        text_value: String::new(),
                        placeholder: Str::empty(),
                        invalid: false,
                        error_message: Str::empty(),
                        variant_options: Options::default(),
                        chosen_variant: 0,
                        compact_cells: Vec::new(),
                    },
                    RowTarget { path: path.clone(), collapse_key: key, removable, map_entry_index: 0 },
                );
                if !is_collapsed {
                    for (idx, field) in fields.iter().enumerate() {
                        let field_path = path.child(PathStep::Field(idx));
                        self.visit(
                            &field.value,
                            &field_path,
                            field.name.clone(),
                            Str::empty(),
                            depth + 1,
                            RemovableSlot::Fixed,
                            false,
                        );
                    }
                }
            }
            ValueNode::Enum { name, schema_node, active_variant, payload } => {
                let badge = pick_badge(wrapper_badge, name.clone());
                let variant_options = match self.schema.node(*schema_node) {
                    Some(SchemaNode::Enum { variants, .. }) => {
                        variants.iter().map(|v| v.name.clone()).collect::<Options>()
                    }
                    _ => Options::default(),
                };
                self.push_row(
                    EditorRow {
                        id: 0,
                        key,
                        depth,
                        kind: RowKind::Enum,
                        label,
                        type_badge: badge,
                        summary: Str::empty(),
                        collapsed: false,
                        can_add: false,
                        can_remove,
                        bool_value: false,
                        text_value: String::new(),
                        placeholder: Str::empty(),
                        invalid: false,
                        error_message: Str::empty(),
                        variant_options,
                        chosen_variant: u32::try_from(*active_variant).unwrap_or(0),
                        compact_cells: Vec::new(),
                    },
                    RowTarget { path: path.clone(), collapse_key: key, removable, map_entry_index: 0 },
                );
                match payload {
                    EnumPayload::Unit => {}
                    EnumPayload::Single(inner) => {
                        let inner_path = path.child(PathStep::EnumSingle);
                        self.visit(
                            inner,
                            &inner_path,
                            Str::from_static("value"),
                            Str::empty(),
                            depth + 1,
                            RemovableSlot::Fixed,
                            false,
                        );
                    }
                    EnumPayload::Unnamed(items) => {
                        for (idx, item) in items.iter().enumerate() {
                            let item_path = path.child(PathStep::EnumUnnamed(idx));
                            self.visit(
                                item,
                                &item_path,
                                text!("[{idx}]"),
                                Str::empty(),
                                depth + 1,
                                RemovableSlot::Fixed,
                                false,
                            );
                        }
                    }
                    EnumPayload::Named(fields) => {
                        for (idx, field) in fields.iter().enumerate() {
                            let field_path = path.child(PathStep::EnumNamed(idx));
                            self.visit(
                                &field.value,
                                &field_path,
                                field.name.clone(),
                                Str::empty(),
                                depth + 1,
                                RemovableSlot::Fixed,
                                false,
                            );
                        }
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments, reason = "compact vector row builder takes full row metadata")]
    fn visit_compact_vector(
        &mut self,
        node: &ValueNode,
        path: &NodePath,
        key: u64,
        label: Str,
        wrapper_badge: Str,
        depth: u32,
        removable: RemovableSlot,
    ) {
        let mut cells = Vec::new();
        let mut first_error = Str::empty();
        let default_badge = match node {
            ValueNode::Struct { name, fields, .. } => {
                for (idx, field) in fields.iter().enumerate() {
                    let (val, invalid, err) = leaf_cell_parts(&field.value);
                    if first_error.is_empty() && !err.is_empty() {
                        first_error = text!("{}: {err}", field.name);
                    }
                    cells.push(CompactCell { index: idx as u32, label: field.name.clone(), value: val, invalid });
                }
                name.clone()
            }
            ValueNode::Array { element_node, length, items, .. } => {
                let elem_type = type_label(self.schema, *element_node, 0);
                for (idx, item) in items.iter().enumerate() {
                    let (val, invalid, err) = leaf_cell_parts(item);
                    let axis = compact_axis_name(idx, items.len());
                    if first_error.is_empty() && !err.is_empty() {
                        first_error = text!("{axis}: {err}");
                    }
                    cells.push(CompactCell { index: idx as u32, label: Str::from_static(axis), value: val, invalid });
                }
                text!("[{elem_type}; {length}]")
            }
            ValueNode::Tuple { elements } => {
                for (idx, elem) in elements.iter().enumerate() {
                    let (val, invalid, err) = leaf_cell_parts(elem);
                    let axis = compact_axis_name(idx, elements.len());
                    if first_error.is_empty() && !err.is_empty() {
                        first_error = text!("{axis}: {err}");
                    }
                    cells.push(CompactCell { index: idx as u32, label: Str::from_static(axis), value: val, invalid });
                }
                text!("tuple({})", elements.len())
            }
            _ => Str::empty(),
        };

        let can_remove = matches!(removable, RemovableSlot::Removable { .. });
        let badge = pick_badge(wrapper_badge, default_badge);
        let invalid = !first_error.is_empty();
        self.push_row(
            EditorRow {
                id: 0,
                key,
                depth,
                kind: RowKind::CompactVector,
                label,
                type_badge: badge,
                summary: Str::empty(),
                collapsed: false,
                can_add: false,
                can_remove,
                bool_value: false,
                text_value: String::new(),
                placeholder: Str::empty(),
                invalid,
                error_message: first_error,
                variant_options: Options::default(),
                chosen_variant: 0,
                compact_cells: cells,
            },
            RowTarget { path: path.clone(), collapse_key: key, removable, map_entry_index: 0 },
        );
    }
}

fn leaf_cell_parts(node: &ValueNode) -> (String, bool, Str) {
    match node {
        ValueNode::Integer { text: raw, valid, .. } | ValueNode::Float { text: raw, valid, .. } => {
            let err = valid.error_message().map_or_else(Str::empty, Str::copy_str);
            (raw.clone(), valid.is_invalid(), err)
        }
        _ => (String::new(), false, Str::empty()),
    }
}

const fn compact_axis_name(index: usize, len: usize) -> &'static str {
    if len <= 4 {
        match index {
            0 => "x",
            1 => "y",
            2 => "z",
            3 => "w",
            _ => "n",
        }
    } else {
        "n"
    }
}

fn pick_badge(wrapper: Str, fallback: Str) -> Str {
    if wrapper.is_empty() {
        fallback
    } else {
        wrapper
    }
}

fn count_label(count: usize, singular: &str, plural: &str) -> Str {
    if count == 1 {
        text!("1 {singular}")
    } else {
        text!("{count} {plural}")
    }
}
