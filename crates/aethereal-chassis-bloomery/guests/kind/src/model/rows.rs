//! Flat 3-column (`FIELD` | `TYPE` | `VALUE`) tree projection turning a decoded [`EnvelopeDocument`]
//! into virtualized, keyed [`TreeRow`] items with expand/collapse and live search filtering.

use super::decode::{TypeCategory, detect_color_swatch, integer_name, type_label};
use super::{EnumPayload, EnvelopeDocument, NamedField, OptionalValue, StructLayoutKind, ValueNode};
use aethereal_data::{Float, Fnv, SchemaNodes, Str, text};
use aethereal_render::text::Colour;
use std::collections::BTreeSet;

/// Optional inline color swatch carried by a [`TreeRow`] without using `Option<Colour>`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum SwatchFill {
    #[default]
    Empty,
    Colour(Colour),
}

/// Expansion state of one projected [`TreeRow`], eliminating impossible `(leaf, collapsed)` combinations.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RowExpansion {
    #[default]
    Leaf,
    Expanded {
        key: u64,
    },
    Collapsed {
        key: u64,
    },
}

/// One projected flat row rendered inside [`KindViewer`](crate::KindViewer)'s 3-column `Tree` table.
#[derive(Debug, Clone, PartialEq)]
pub struct TreeRow {
    pub id: u64,
    pub key: u64,
    pub depth: u32,
    pub name: Str,
    pub type_badge: Str,
    pub type_category: TypeCategory,
    pub value: Str,
    pub value_muted: bool,
    pub swatch: SwatchFill,
    pub expansion: RowExpansion,
}

impl TreeRow {
    /// Returns whether this row is nested below depth 0.
    #[must_use]
    pub const fn is_indented(&self) -> bool {
        self.depth > 0
    }

    /// Returns whether this row represents an expandable container.
    #[must_use]
    pub const fn is_expandable(&self) -> bool {
        !matches!(self.expansion, RowExpansion::Leaf)
    }

    /// Returns whether this row carries an inline color swatch.
    #[must_use]
    pub const fn has_swatch(&self) -> bool {
        matches!(self.swatch, SwatchFill::Colour(_))
    }

    /// Returns the swatch color when present, or `Colour::CLEAR` when absent.
    #[must_use]
    pub const fn swatch_colour(&self) -> Colour {
        match self.swatch {
            SwatchFill::Empty => Colour::CLEAR,
            SwatchFill::Colour(colour) => colour,
        }
    }

    /// Returns the container collapse key, if expandable.
    #[must_use]
    pub const fn collapse_key(&self) -> Option<u64> {
        match self.expansion {
            RowExpansion::Leaf => None,
            RowExpansion::Expanded { key } | RowExpansion::Collapsed { key } => Some(key),
        }
    }

    /// Disclosure chevron shown in the `FIELD` column (`▾` expanded, `▸` collapsed, blank on leaves).
    #[must_use]
    pub const fn chevron_glyph(&self) -> &'static str {
        match self.expansion {
            RowExpansion::Leaf => "",
            RowExpansion::Expanded { .. } => "▾",
            RowExpansion::Collapsed { .. } => "▸",
        }
    }
}

/// Projected rows and full set of container collapse keys for [`KindViewer`](crate::KindViewer)'s `Tree` tab.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TreeProjection {
    pub rows: Vec<TreeRow>,
    pub all_collapse_keys: Vec<u64>,
}

/// Projects `doc` into aligned 3-column [`TreeRow`] items honoring `collapsed` keys and case-insensitive `filter_query`.
///
/// When `filter_query` is non-empty, nested containers are traversed regardless of `collapsed` so matching descendants
/// remain discoverable without losing the user's stored `collapsed` state.
#[must_use]
pub fn project_rows(doc: &EnvelopeDocument, collapsed: &BTreeSet<u64>, filter_query: &str) -> TreeProjection {
    let query = filter_query.trim().to_ascii_lowercase();
    let filtering = !query.is_empty();
    let mut ctx =
        Projector { schema: &doc.schema, collapsed, filtering, rows: Vec::new(), all_collapse_keys: Vec::new() };
    ctx.visit_root(&doc.root, &doc.root_name);

    if filtering {
        ctx.rows.retain(|row| row_matches(row, &query));
        for (idx, row) in ctx.rows.iter_mut().enumerate() {
            row.id = idx as u64;
        }
    }

    TreeProjection { rows: ctx.rows, all_collapse_keys: ctx.all_collapse_keys }
}

fn row_matches(row: &TreeRow, needle: &str) -> bool {
    row.name.as_str().to_ascii_lowercase().contains(needle)
        || row.type_badge.as_str().to_ascii_lowercase().contains(needle)
        || row.value.as_str().to_ascii_lowercase().contains(needle)
}

struct Projector<'a> {
    schema: &'a SchemaNodes,
    collapsed: &'a BTreeSet<u64>,
    filtering: bool,
    rows: Vec<TreeRow>,
    all_collapse_keys: Vec<u64>,
}

impl Projector<'_> {
    fn push_row(&mut self, mut row: TreeRow) {
        row.id = self.rows.len() as u64;
        self.rows.push(row);
    }

    fn record_container(&mut self, key: u64) -> (bool, RowExpansion) {
        self.all_collapse_keys.push(key);
        let is_collapsed = !self.filtering && self.collapsed.contains(&key);
        let expansion = if is_collapsed {
            RowExpansion::Collapsed { key }
        } else {
            RowExpansion::Expanded { key }
        };
        (is_collapsed, expansion)
    }

    fn visit_root(&mut self, root: &ValueNode, root_name: &Str) {
        let root_key = hash_step(0, b"root");
        match root {
            ValueNode::Struct { layout: StructLayoutKind::Named, fields, .. } if !fields.is_empty() => {
                if detect_color_swatch(root).is_some() || root.is_compact_vector() {
                    self.visit(root, root_key, root_name.clone(), Str::empty(), TypeCategory::Container, 0);
                    return;
                }
                for (idx, field) in fields.iter().enumerate() {
                    let key = hash_index(root_key, idx);
                    self.visit(&field.value, key, field.name.clone(), Str::empty(), TypeCategory::Container, 0);
                }
            }
            ValueNode::Struct { layout: StructLayoutKind::Single, fields, name } if fields.len() == 1 => {
                let inner = &fields[0].value;
                match inner {
                    ValueNode::Sequence { items, .. } | ValueNode::Set { items, .. } if !items.is_empty() => {
                        for (idx, item) in items.iter().enumerate() {
                            let key = hash_index(root_key, idx);
                            let label = sequence_item_label(idx, item);
                            self.visit(item, key, label, Str::empty(), TypeCategory::Container, 0);
                        }
                    }
                    ValueNode::Struct { layout: StructLayoutKind::Named, fields: inner_fields, .. }
                        if !inner_fields.is_empty() =>
                    {
                        for (idx, field) in inner_fields.iter().enumerate() {
                            let key = hash_index(root_key, idx);
                            self.visit(&field.value, key, field.name.clone(), Str::empty(), TypeCategory::Container, 0);
                        }
                    }
                    _ => {
                        self.visit(inner, root_key, root_name.clone(), name.clone(), TypeCategory::Container, 0);
                    }
                }
            }
            ValueNode::Sequence { items, .. } | ValueNode::Set { items, .. } if !items.is_empty() => {
                for (idx, item) in items.iter().enumerate() {
                    let key = hash_index(root_key, idx);
                    let label = sequence_item_label(idx, item);
                    self.visit(item, key, label, Str::empty(), TypeCategory::Container, 0);
                }
            }
            _ => {
                self.visit(root, root_key, root_name.clone(), Str::empty(), TypeCategory::Container, 0);
            }
        }
    }

    fn visit(
        &mut self,
        node: &ValueNode,
        key: u64,
        label: Str,
        wrapper_badge: Str,
        wrapper_category: TypeCategory,
        depth: u32,
    ) {
        if let ValueNode::Struct { name, layout: StructLayoutKind::Single, fields } = node {
            if let Some(only) = fields.first() {
                let badge = pick_badge(wrapper_badge, name.clone());
                let cat = if is_primitive_like(&only.value) {
                    TypeCategory::Primitive
                } else {
                    TypeCategory::Container
                };
                self.visit(&only.value, key, label, badge, cat, depth);
                return;
            }
        }

        if let Some(swatch) = detect_color_swatch(node) {
            let default_badge = match node {
                ValueNode::Struct { name, .. } => name.clone(),
                _ => Str::from_static("Colour"),
            };
            self.push_row(TreeRow {
                id: 0,
                key,
                depth,
                name: label,
                type_badge: pick_badge(wrapper_badge, default_badge),
                type_category: TypeCategory::Container,
                value: swatch.formatted,
                value_muted: false,
                swatch: SwatchFill::Colour(swatch.colour),
                expansion: RowExpansion::Leaf,
            });
            return;
        }

        if node.is_compact_vector() {
            let badge = pick_badge(wrapper_badge, self.vector_type_badge(node));
            let value = format_compact_vector(node);
            self.push_row(TreeRow {
                id: 0,
                key,
                depth,
                name: label,
                type_badge: badge,
                type_category: TypeCategory::Container,
                value,
                value_muted: false,
                swatch: SwatchFill::Empty,
                expansion: RowExpansion::Leaf,
            });
            return;
        }

        match node {
            ValueNode::Bool(flag) => {
                self.push_leaf(
                    key,
                    depth,
                    label,
                    pick_badge(wrapper_badge, Str::from_static("bool")),
                    TypeCategory::Primitive,
                    Str::from_static(if *flag {
                        "true"
                    } else {
                        "false"
                    }),
                    false,
                );
            }
            ValueNode::Integer { kind, text: raw } => {
                self.push_leaf(
                    key,
                    depth,
                    label,
                    pick_badge(wrapper_badge, Str::from_static(integer_name(*kind))),
                    TypeCategory::Primitive,
                    raw.clone(),
                    false,
                );
            }
            ValueNode::Float { kind, text: raw } => {
                let badge = match kind {
                    Float::F32 => Str::from_static("f32"),
                    Float::F64 => Str::from_static("f64"),
                };
                self.push_leaf(
                    key,
                    depth,
                    label,
                    pick_badge(wrapper_badge, badge),
                    TypeCategory::Primitive,
                    format_float_display(raw.as_str()),
                    false,
                );
            }
            ValueNode::Text(s) => {
                self.push_leaf(
                    key,
                    depth,
                    label,
                    pick_badge(wrapper_badge, Str::from_static("Str")),
                    TypeCategory::Primitive,
                    text!("\"{s}\""),
                    false,
                );
            }
            ValueNode::Bytes { hex } => {
                let badge = pick_badge(wrapper_badge, Str::from_static("Bytes"));
                let value = if hex.is_empty() {
                    Str::from_static("(empty)")
                } else {
                    hex.clone()
                };
                self.push_leaf(key, depth, label, badge, TypeCategory::Primitive, value, hex.is_empty());
            }
            ValueNode::ByteArray { length, hex } => {
                let badge = pick_badge(wrapper_badge, text!("[u8; {length}]"));
                self.push_leaf(key, depth, label, badge, TypeCategory::Primitive, hex.clone(), false);
            }
            ValueNode::JsonText(raw) => {
                self.push_leaf(
                    key,
                    depth,
                    label,
                    pick_badge(wrapper_badge, Str::from_static("Json")),
                    TypeCategory::Primitive,
                    raw.clone(),
                    false,
                );
            }
            ValueNode::Optional { inner_node, state } => {
                self.visit_option(key, label, wrapper_badge, depth, *inner_node, state);
            }
            ValueNode::Sequence { element_node, items } => {
                let default_badge = text!("Vec<{}>", type_label(self.schema, *element_node, 0));
                self.visit_list(key, label, pick_badge(wrapper_badge, default_badge), depth, items);
            }
            ValueNode::Set { element_node, items } => {
                let default_badge = text!("Set<{}>", type_label(self.schema, *element_node, 0));
                self.visit_list(key, label, pick_badge(wrapper_badge, default_badge), depth, items);
            }
            ValueNode::Array { element_node, length, items } => {
                let default_badge = text!("[{}; {length}]", type_label(self.schema, *element_node, 0));
                self.visit_list(key, label, pick_badge(wrapper_badge, default_badge), depth, items);
            }
            ValueNode::Map { key_node, value_node, entries } => {
                let default_badge = text!(
                    "Map<{}, {}>",
                    type_label(self.schema, *key_node, 0),
                    type_label(self.schema, *value_node, 0)
                );
                let badge = pick_badge(wrapper_badge, default_badge);
                if entries.is_empty() {
                    self.push_leaf(
                        key,
                        depth,
                        label,
                        badge,
                        TypeCategory::Container,
                        Str::from_static("{ 0 entries }"),
                        true,
                    );
                    return;
                }
                let (is_collapsed, expansion) = self.record_container(key);
                let summary = if entries.len() == 1 {
                    Str::from_static("{ 1 entry }")
                } else {
                    text!("{{ {} entries }}", entries.len())
                };
                self.push_row(TreeRow {
                    id: 0,
                    key,
                    depth,
                    name: label,
                    type_badge: badge,
                    type_category: TypeCategory::Container,
                    value: summary,
                    value_muted: true,
                    swatch: SwatchFill::Empty,
                    expansion,
                });
                if !is_collapsed {
                    for (idx, entry) in entries.iter().enumerate() {
                        let entry_key = hash_index(key, idx);
                        self.visit(
                            &entry.value,
                            entry_key,
                            entry.key.clone(),
                            Str::empty(),
                            TypeCategory::Container,
                            depth + 1,
                        );
                    }
                }
            }
            ValueNode::Tuple { elements } => {
                let badge = pick_badge(wrapper_badge, text!("tuple({})", elements.len()));
                if elements.is_empty() {
                    self.push_leaf(key, depth, label, badge, TypeCategory::Container, Str::from_static("()"), true);
                    return;
                }
                let (is_collapsed, expansion) = self.record_container(key);
                let summary = text!("( {} items )", elements.len());
                self.push_row(TreeRow {
                    id: 0,
                    key,
                    depth,
                    name: label,
                    type_badge: badge,
                    type_category: TypeCategory::Container,
                    value: summary,
                    value_muted: true,
                    swatch: SwatchFill::Empty,
                    expansion,
                });
                if !is_collapsed {
                    for (idx, elem) in elements.iter().enumerate() {
                        let elem_key = hash_index(key, idx);
                        self.visit(elem, elem_key, text!("[{idx}]"), Str::empty(), TypeCategory::Container, depth + 1);
                    }
                }
            }
            ValueNode::Struct { name, fields, .. } => {
                let badge = pick_badge(wrapper_badge, name.clone());
                let cat = if fields.is_empty() {
                    wrapper_category
                } else {
                    TypeCategory::Container
                };
                if fields.is_empty() {
                    self.push_leaf(key, depth, label, badge, cat, Str::from_static("{ 0 fields }"), true);
                    return;
                }
                let (is_collapsed, expansion) = self.record_container(key);
                let summary = format_struct_summary(fields);
                self.push_row(TreeRow {
                    id: 0,
                    key,
                    depth,
                    name: label,
                    type_badge: badge,
                    type_category: TypeCategory::Container,
                    value: summary,
                    value_muted: true,
                    swatch: SwatchFill::Empty,
                    expansion,
                });
                if !is_collapsed {
                    for (idx, field) in fields.iter().enumerate() {
                        let field_key = hash_index(key, idx);
                        self.visit(
                            &field.value,
                            field_key,
                            field.name.clone(),
                            Str::empty(),
                            TypeCategory::Container,
                            depth + 1,
                        );
                    }
                }
            }
            ValueNode::Enum { name, variant_name, payload } => {
                self.visit_enum(key, label, pick_badge(wrapper_badge, name.clone()), depth, variant_name, payload);
            }
        }
    }

    #[allow(clippy::too_many_arguments, reason = "leaf row builder takes all flat cell fields")]
    fn push_leaf(
        &mut self,
        key: u64,
        depth: u32,
        name: Str,
        type_badge: Str,
        type_category: TypeCategory,
        value: Str,
        value_muted: bool,
    ) {
        self.push_row(TreeRow {
            id: 0,
            key,
            depth,
            name,
            type_badge,
            type_category,
            value,
            value_muted,
            swatch: SwatchFill::Empty,
            expansion: RowExpansion::Leaf,
        });
    }

    fn visit_list(&mut self, key: u64, label: Str, badge: Str, depth: u32, items: &[ValueNode]) {
        if items.is_empty() {
            self.push_leaf(key, depth, label, badge, TypeCategory::Container, Str::from_static("[ 0 items ]"), true);
            return;
        }
        let (is_collapsed, expansion) = self.record_container(key);
        let summary = if items.len() == 1 {
            Str::from_static("[ 1 item ]")
        } else {
            text!("[ {} items ]", items.len())
        };
        self.push_row(TreeRow {
            id: 0,
            key,
            depth,
            name: label,
            type_badge: badge,
            type_category: TypeCategory::Container,
            value: summary,
            value_muted: true,
            swatch: SwatchFill::Empty,
            expansion,
        });
        if !is_collapsed {
            for (idx, item) in items.iter().enumerate() {
                let item_key = hash_index(key, idx);
                let item_label = sequence_item_label(idx, item);
                self.visit(item, item_key, item_label, Str::empty(), TypeCategory::Container, depth + 1);
            }
        }
    }

    fn visit_option(
        &mut self,
        key: u64,
        label: Str,
        wrapper_badge: Str,
        depth: u32,
        inner_node: u32,
        state: &OptionalValue,
    ) {
        let badge = pick_badge(wrapper_badge, text!("Option<{}>", type_label(self.schema, inner_node, 0)));
        match state {
            OptionalValue::Absent => {
                self.push_leaf(key, depth, label, badge, TypeCategory::Container, Str::from_static("None"), true);
            }
            OptionalValue::Present(inner) => {
                if let Some(inline) = format_inline_scalar(inner) {
                    self.push_leaf(key, depth, label, badge, TypeCategory::Container, text!("Some({inline})"), false);
                    return;
                }
                let (is_collapsed, expansion) = self.record_container(key);
                self.push_row(TreeRow {
                    id: 0,
                    key,
                    depth,
                    name: label,
                    type_badge: badge,
                    type_category: TypeCategory::Container,
                    value: Str::from_static("Some(...)"),
                    value_muted: true,
                    swatch: SwatchFill::Empty,
                    expansion,
                });
                if !is_collapsed {
                    let child_key = hash_step(key, b"some");
                    self.visit(
                        inner,
                        child_key,
                        Str::from_static("value"),
                        Str::empty(),
                        TypeCategory::Container,
                        depth + 1,
                    );
                }
            }
        }
    }

    fn visit_enum(&mut self, key: u64, label: Str, badge: Str, depth: u32, variant_name: &Str, payload: &EnumPayload) {
        match payload {
            EnumPayload::Unit => {
                self.push_leaf(key, depth, label, badge, TypeCategory::Enum, variant_name.clone(), false);
            }
            EnumPayload::Single(inner) => {
                if let Some(inline) = format_inline_scalar(inner) {
                    self.push_leaf(
                        key,
                        depth,
                        label,
                        badge,
                        TypeCategory::Enum,
                        text!("{variant_name}({inline})"),
                        false,
                    );
                    return;
                }
                let (is_collapsed, expansion) = self.record_container(key);
                self.push_row(TreeRow {
                    id: 0,
                    key,
                    depth,
                    name: label,
                    type_badge: badge,
                    type_category: TypeCategory::Enum,
                    value: text!("{variant_name}(...)"),
                    value_muted: true,
                    swatch: SwatchFill::Empty,
                    expansion,
                });
                if !is_collapsed {
                    let child_key = hash_step(key, b"single");
                    self.visit(
                        inner,
                        child_key,
                        Str::from_static("0"),
                        Str::empty(),
                        TypeCategory::Container,
                        depth + 1,
                    );
                }
            }
            EnumPayload::Unnamed(items) => {
                let (is_collapsed, expansion) = self.record_container(key);
                let summary = text!("{variant_name}({} items)", items.len());
                self.push_row(TreeRow {
                    id: 0,
                    key,
                    depth,
                    name: label,
                    type_badge: badge,
                    type_category: TypeCategory::Enum,
                    value: summary,
                    value_muted: true,
                    swatch: SwatchFill::Empty,
                    expansion,
                });
                if !is_collapsed {
                    for (idx, item) in items.iter().enumerate() {
                        let item_key = hash_index(key, idx);
                        self.visit(item, item_key, text!("{idx}"), Str::empty(), TypeCategory::Container, depth + 1);
                    }
                }
            }
            EnumPayload::Named(fields) => {
                let (is_collapsed, expansion) = self.record_container(key);
                let summary = text!("{variant_name} {}", format_struct_summary(fields));
                self.push_row(TreeRow {
                    id: 0,
                    key,
                    depth,
                    name: label,
                    type_badge: badge,
                    type_category: TypeCategory::Enum,
                    value: summary,
                    value_muted: true,
                    swatch: SwatchFill::Empty,
                    expansion,
                });
                if !is_collapsed {
                    for (idx, field) in fields.iter().enumerate() {
                        let field_key = hash_index(key, idx);
                        self.visit(
                            &field.value,
                            field_key,
                            field.name.clone(),
                            Str::empty(),
                            TypeCategory::Container,
                            depth + 1,
                        );
                    }
                }
            }
        }
    }

    fn vector_type_badge(&self, node: &ValueNode) -> Str {
        match node {
            ValueNode::Struct { name, .. } => name.clone(),
            ValueNode::Array { element_node, length, .. } => {
                text!("[{}; {length}]", type_label(self.schema, *element_node, 0))
            }
            ValueNode::Tuple { elements } => text!("tuple({})", elements.len()),
            _ => Str::empty(),
        }
    }
}

fn is_primitive_like(node: &ValueNode) -> bool {
    matches!(
        node,
        ValueNode::Bool(_)
            | ValueNode::Integer { .. }
            | ValueNode::Float { .. }
            | ValueNode::Text(_)
            | ValueNode::Bytes { .. }
            | ValueNode::ByteArray { .. }
            | ValueNode::JsonText(_)
    )
}

fn format_inline_scalar(node: &ValueNode) -> Option<Str> {
    if let Some(swatch) = detect_color_swatch(node) {
        return Some(swatch.hex);
    }
    if node.is_compact_vector() {
        return Some(format_compact_vector(node));
    }
    match node {
        ValueNode::Bool(flag) => Some(Str::from_static(if *flag {
            "true"
        } else {
            "false"
        })),
        ValueNode::Integer { text: raw, .. } => Some(raw.clone()),
        ValueNode::Float { text: raw, .. } => Some(format_float_display(raw.as_str())),
        ValueNode::Text(s) => Some(text!("\"{s}\"")),
        ValueNode::Bytes { hex } | ValueNode::ByteArray { hex, .. } => Some(hex.clone()),
        ValueNode::Enum { variant_name, payload: EnumPayload::Unit, .. } => Some(variant_name.clone()),
        ValueNode::Struct { layout: StructLayoutKind::Single, fields, .. } if fields.len() == 1 => {
            format_inline_scalar(&fields[0].value)
        }
        _ => None,
    }
}

fn format_compact_vector(node: &ValueNode) -> Str {
    let mut out = String::from("(");
    match node {
        ValueNode::Struct { fields, .. } => {
            for (idx, field) in fields.iter().enumerate() {
                if idx > 0 {
                    out.push_str(", ");
                }
                append_numeric(&mut out, &field.value);
            }
        }
        ValueNode::Array { items, .. } | ValueNode::Tuple { elements: items } => {
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push_str(", ");
                }
                append_numeric(&mut out, item);
            }
        }
        _ => {}
    }
    out.push(')');
    Str::from_owned(out)
}

fn append_numeric(out: &mut String, node: &ValueNode) {
    match node {
        ValueNode::Integer { text: raw, .. } => out.push_str(raw.as_str()),
        ValueNode::Float { text: raw, .. } => out.push_str(format_float_display(raw.as_str()).as_str()),
        _ => {}
    }
}

fn format_float_display(raw: &str) -> Str {
    if let Ok(val) = raw.parse::<f64>() {
        if val.is_finite() {
            let formatted = format!("{val:.2}");
            if formatted.parse::<f64>().is_ok_and(|rounded| (rounded - val).abs() < 1e-6) {
                return Str::from_owned(formatted);
            }
        }
    }
    Str::copy_str(raw)
}

fn format_struct_summary(fields: &[NamedField]) -> Str {
    let count = if fields.len() == 1 {
        Str::from_static("{ 1 field }")
    } else {
        text!("{{ {} fields }}", fields.len())
    };
    let mut previews = Vec::new();
    for field in fields {
        if previews.len() >= 2 {
            break;
        }
        match &field.value {
            ValueNode::Enum { variant_name, payload: EnumPayload::Unit, .. } => {
                previews.push(variant_name.clone());
            }
            ValueNode::Float { text: raw, .. } => {
                previews.push(text!("{}={}", field.name, format_float_display(raw.as_str())));
            }
            ValueNode::Integer { text: raw, .. } => {
                previews.push(text!("{}={raw}", field.name));
            }
            ValueNode::Bool(flag) => {
                previews.push(text!("{}={flag}", field.name));
            }
            _ => {}
        }
    }
    if previews.is_empty() {
        count
    } else {
        let mut out = String::from(count.as_str());
        out.push_str("  ");
        for (idx, piece) in previews.iter().enumerate() {
            if idx > 0 {
                out.push_str(", ");
            }
            out.push_str(piece.as_str());
        }
        Str::from_owned(out)
    }
}

fn sequence_item_label(index: usize, item: &ValueNode) -> Str {
    if let ValueNode::Struct { fields, .. } = item {
        for candidate in ["id", "name"] {
            if let Some(field) = fields.iter().find(|f| f.name.as_str() == candidate) {
                if let ValueNode::Text(label) = &field.value {
                    if !label.is_empty() {
                        return text!("[{index}] {label}");
                    }
                }
            }
        }
    }
    text!("[{index}]")
}

fn pick_badge(wrapper: Str, fallback: Str) -> Str {
    if wrapper.is_empty() {
        fallback
    } else {
        wrapper
    }
}

fn hash_step(parent: u64, tag: &[u8]) -> u64 {
    Fnv::new().bytes(&parent.to_le_bytes()).bytes(tag).finish()
}

fn hash_index(parent: u64, index: usize) -> u64 {
    Fnv::new().bytes(&parent.to_le_bytes()).bytes(&(index as u64).to_le_bytes()).finish()
}
