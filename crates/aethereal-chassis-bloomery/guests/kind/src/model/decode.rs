//! Read-only schema-driven JSON decoding, type badge classification, and strict shape-based color swatch detection,
//! delegating ADR-0007 layout and hex rules directly to `aethereal-data`.

use super::{
    COMPACT_BYTE_ARRAY_MAX_LENGTH, EnumPayload, MapEntry, NamedField, OptionalValue, StructLayoutKind, ValueNode,
};
use aethereal_data::{
    DEPTH_LIMIT, FieldNode, Float, Integer, JsonAt, JsonLayout, JsonTree, JsonValue, SchemaNode, SchemaNodes, Str,
    read_hex, text,
};
use aethereal_render::text::Colour;

/// Broad category used to tint type pills cleanly across themes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TypeCategory {
    #[default]
    Primitive,
    Container,
    Enum,
}

/// Detected color swatch derived strictly from a real color struct's channel shape (`r/g/b[/a]` or `red/green/blue[/alpha]`).
#[derive(Debug, Clone, PartialEq)]
pub struct ColorSwatch {
    pub colour: Colour,
    pub hex: Str,
    pub formatted: Str,
}

fn at_node(schema: &SchemaNodes, node_index: u32) -> Result<JsonAt<'_>, Str> {
    let rooted =
        JsonAt::rooted(schema, node_index).ok_or_else(|| text!("Schema node index {node_index} out of bounds"))?;
    rooted.unwrap_transparent().map_err(|err| text!("{err}"))
}

fn struct_layout_kind(fields: &[FieldNode]) -> StructLayoutKind {
    match JsonLayout::of_struct(fields) {
        JsonLayout::Empty => StructLayoutKind::Empty,
        JsonLayout::Single(_) => StructLayoutKind::Single,
        JsonLayout::Several(_) => StructLayoutKind::Positional,
        JsonLayout::Named(_) => StructLayoutKind::Named,
    }
}

fn could_be_null(schema: &SchemaNodes, node_index: u32) -> bool {
    JsonAt::rooted(schema, node_index).and_then(|at| at.could_be_null().ok()).unwrap_or(false)
}

/// Decodes a [`JsonValue`] into a read-only schema-typed [`ValueNode`] tree.
///
/// # Errors
///
/// Returns a human-readable message if the JSON shape diverges from `schema` or exceeds `DEPTH_LIMIT`.
pub fn decode_value(
    schema: &SchemaNodes,
    node_index: u32,
    tree: &JsonTree<'_>,
    value: &JsonValue<'_>,
    depth: u32,
) -> Result<ValueNode, Str> {
    if depth > DEPTH_LIMIT {
        return Err(Str::from_static("Schema nesting depth exceeded"));
    }

    let at = at_node(schema, node_index)?;
    match at.node() {
        SchemaNode::Boolean => match value {
            JsonValue::Boolean(flag) => Ok(ValueNode::Bool(*flag)),
            _ => Err(Str::from_static("Expected JSON boolean")),
        },
        SchemaNode::Integer(kind) => {
            let text_val = match value {
                JsonValue::Number(num) => Str::copy_str(num),
                JsonValue::String(s) => Str::copy_str(s),
                _ => return Err(Str::from_static("Expected JSON integer")),
            };
            Ok(ValueNode::Integer { kind: *kind, text: text_val })
        }
        SchemaNode::Float(kind) => {
            let text_val = match value {
                JsonValue::Number(num) => Str::copy_str(num),
                JsonValue::String(s) => Str::copy_str(s),
                _ => return Err(Str::from_static("Expected JSON float")),
            };
            Ok(ValueNode::Float { kind: *kind, text: text_val })
        }
        SchemaNode::String => match value {
            JsonValue::String(s) => Ok(ValueNode::Text(Str::copy_str(s))),
            _ => Err(Str::from_static("Expected JSON string")),
        },
        SchemaNode::Bytes => match value {
            JsonValue::String(hex) => Ok(ValueNode::Bytes { hex: Str::copy_str(hex) }),
            _ => Err(Str::from_static("Expected JSON hex string for bytes")),
        },
        SchemaNode::Json => {
            let mut buf = String::new();
            tree.write(value, &mut buf);
            Ok(ValueNode::JsonText(Str::from_owned(buf)))
        }
        SchemaNode::Option(inner) => decode_option(schema, *inner, tree, value, depth),
        SchemaNode::Sequence(inner) => decode_sequence(schema, *inner, tree, value, depth, false),
        SchemaNode::Set(inner) => decode_sequence(schema, *inner, tree, value, depth, true),
        SchemaNode::Array { element, length } => decode_array(schema, *element, *length, tree, value, depth),
        SchemaNode::Map { key, value: val_node } => decode_map(schema, *key, *val_node, tree, value, depth),
        SchemaNode::Tuple { elements } => decode_tuple(schema, elements, tree, value, depth),
        SchemaNode::Struct { name, fields } => decode_struct(schema, name, fields, tree, value, depth),
        SchemaNode::Enum { name, variants } => decode_enum(schema, name, variants, tree, value, depth),
        SchemaNode::Reference { .. } | SchemaNode::Link { .. } => {
            Err(Str::from_static("Unresolved transparent schema node"))
        }
    }
}

fn decode_option(
    schema: &SchemaNodes,
    inner: u32,
    tree: &JsonTree<'_>,
    value: &JsonValue<'_>,
    depth: u32,
) -> Result<ValueNode, Str> {
    let wraps_null = could_be_null(schema, inner);
    let state = match value {
        JsonValue::Null => OptionalValue::Absent,
        other => {
            let inner_val = if wraps_null {
                let JsonValue::Array(span) = other else {
                    return Err(Str::from_static("Expected wrapped 1-element array for nullable Option"));
                };
                let elems = tree.elements(*span);
                let Some(first) = elems.first() else {
                    return Err(Str::from_static("Empty wrapper array for nullable Option"));
                };
                decode_value(schema, inner, tree, first, depth + 1)?
            } else {
                decode_value(schema, inner, tree, other, depth + 1)?
            };
            OptionalValue::Present(Box::new(inner_val))
        }
    };
    Ok(ValueNode::Optional { inner_node: inner, state })
}

fn decode_sequence(
    schema: &SchemaNodes,
    inner: u32,
    tree: &JsonTree<'_>,
    value: &JsonValue<'_>,
    depth: u32,
    is_set: bool,
) -> Result<ValueNode, Str> {
    let JsonValue::Array(span) = value else {
        return Err(Str::from_static("Expected JSON array for sequence"));
    };
    let elems = tree.elements(*span);
    let mut items = Vec::with_capacity(elems.len());
    for elem in elems {
        items.push(decode_value(schema, inner, tree, elem, depth + 1)?);
    }
    if is_set {
        Ok(ValueNode::Set { element_node: inner, items })
    } else {
        Ok(ValueNode::Sequence { element_node: inner, items })
    }
}

fn decode_array(
    schema: &SchemaNodes,
    element: u32,
    length: u32,
    tree: &JsonTree<'_>,
    value: &JsonValue<'_>,
    depth: u32,
) -> Result<ValueNode, Str> {
    let elem_at = at_node(schema, element)?;
    if *elem_at.node() == SchemaNode::Integer(Integer::U8) {
        let JsonValue::String(hex) = value else {
            return Err(Str::from_static("Expected JSON hex string for fixed byte array"));
        };
        if length <= COMPACT_BYTE_ARRAY_MAX_LENGTH {
            let mut bytes = Vec::new();
            read_hex(&hex.trim().to_ascii_lowercase(), &mut bytes).map_err(|err| text!("{err}"))?;
            let items =
                bytes.into_iter().map(|byte| ValueNode::Integer { kind: Integer::U8, text: text!("{byte}") }).collect();
            return Ok(ValueNode::Array { element_node: element, length, items });
        }

        return Ok(ValueNode::ByteArray { length, hex: Str::copy_str(hex) });
    }

    let JsonValue::Array(span) = value else {
        return Err(Str::from_static("Expected JSON array for fixed array"));
    };
    let elems = tree.elements(*span);
    let mut items = Vec::with_capacity(elems.len());
    for elem in elems {
        items.push(decode_value(schema, element, tree, elem, depth + 1)?);
    }
    Ok(ValueNode::Array { element_node: element, length, items })
}

fn decode_map(
    schema: &SchemaNodes,
    key_node: u32,
    value_node: u32,
    tree: &JsonTree<'_>,
    value: &JsonValue<'_>,
    depth: u32,
) -> Result<ValueNode, Str> {
    let JsonValue::Object(span) = value else {
        return Err(Str::from_static("Expected JSON object for map"));
    };
    let members = tree.members(*span);
    let mut entries = Vec::with_capacity(members.len());
    for member in members {
        let decoded = decode_value(schema, value_node, tree, &member.value, depth + 1)?;
        entries.push(MapEntry { key: Str::copy_str(&member.name), value: decoded });
    }
    Ok(ValueNode::Map { key_node, value_node, entries })
}

fn decode_tuple(
    schema: &SchemaNodes,
    elements: &[u32],
    tree: &JsonTree<'_>,
    value: &JsonValue<'_>,
    depth: u32,
) -> Result<ValueNode, Str> {
    let JsonValue::Array(span) = value else {
        return Err(Str::from_static("Expected JSON array for tuple"));
    };
    let raw_elems = tree.elements(*span);
    let mut decoded = Vec::with_capacity(elements.len());
    for (idx, elem_node) in elements.iter().enumerate() {
        let Some(raw) = raw_elems.get(idx) else {
            return Err(text!("Tuple missing element {idx}"));
        };
        decoded.push(decode_value(schema, *elem_node, tree, raw, depth + 1)?);
    }
    Ok(ValueNode::Tuple { elements: decoded })
}

fn decode_struct(
    schema: &SchemaNodes,
    name: &Str,
    fields: &[FieldNode],
    tree: &JsonTree<'_>,
    value: &JsonValue<'_>,
    depth: u32,
) -> Result<ValueNode, Str> {
    let layout = struct_layout_kind(fields);
    let mut decoded_fields = Vec::with_capacity(fields.len());
    match layout {
        StructLayoutKind::Empty => {}
        StructLayoutKind::Single => {
            let field = &fields[0];
            let val = decode_value(schema, field.shape, tree, value, depth + 1)?;
            decoded_fields.push(NamedField { name: field.name.clone(), schema_node: field.shape, value: val });
        }
        StructLayoutKind::Positional => {
            let JsonValue::Array(span) = value else {
                return Err(text!("Expected JSON array for tuple struct `{name}`"));
            };
            let raw_elems = tree.elements(*span);
            for (idx, field) in fields.iter().enumerate() {
                let Some(raw) = raw_elems.get(idx) else {
                    return Err(text!("Struct `{name}` missing positional field {idx}"));
                };
                let val = decode_value(schema, field.shape, tree, raw, depth + 1)?;
                decoded_fields.push(NamedField { name: field.name.clone(), schema_node: field.shape, value: val });
            }
        }
        StructLayoutKind::Named => {
            let JsonValue::Object(span) = value else {
                return Err(text!("Expected JSON object for struct `{name}`"));
            };
            for field in fields {
                let Some(raw) = tree.member(*span, field.name.as_str()) else {
                    return Err(text!("Struct `{name}` missing field `{}`", field.name));
                };
                let val = decode_value(schema, field.shape, tree, raw, depth + 1)?;
                decoded_fields.push(NamedField { name: field.name.clone(), schema_node: field.shape, value: val });
            }
        }
    }

    Ok(ValueNode::Struct { name: name.clone(), layout, fields: decoded_fields })
}

fn decode_enum(
    schema: &SchemaNodes,
    name: &Str,
    variants: &[aethereal_data::VariantNode],
    tree: &JsonTree<'_>,
    value: &JsonValue<'_>,
    depth: u32,
) -> Result<ValueNode, Str> {
    match value {
        JsonValue::String(variant_name) => {
            let Some(variant) = variants.iter().find(|v| v.name.as_str() == variant_name.as_str()) else {
                return Err(text!("Unknown variant `{variant_name}` for enum `{name}`"));
            };
            Ok(ValueNode::Enum { name: name.clone(), variant_name: variant.name.clone(), payload: EnumPayload::Unit })
        }
        JsonValue::Object(span) => {
            let members = tree.members(*span);
            let Some(entry) = members.first() else {
                return Err(text!("Empty object for enum `{name}`"));
            };
            let Some(variant) = variants.iter().find(|v| v.name.as_str() == entry.name.as_str()) else {
                return Err(text!("Unknown variant `{}` for enum `{name}`", entry.name));
            };
            let payload = match JsonLayout::of_variant(&variant.fields) {
                JsonLayout::Empty => EnumPayload::Unit,
                JsonLayout::Single(inner_shape) => {
                    let val = decode_value(schema, inner_shape, tree, &entry.value, depth + 1)?;
                    EnumPayload::Single(Box::new(val))
                }
                JsonLayout::Several(shapes) => {
                    let JsonValue::Array(arr_span) = &entry.value else {
                        return Err(text!("Expected JSON array for variant `{}::{}`", name, variant.name));
                    };
                    let elems = tree.elements(*arr_span);
                    let mut vals = Vec::with_capacity(shapes.len());
                    for (idx, shape) in shapes.iter().enumerate() {
                        let Some(raw) = elems.get(idx) else {
                            return Err(text!("Variant `{}::{}` missing field {idx}", name, variant.name));
                        };
                        vals.push(decode_value(schema, *shape, tree, raw, depth + 1)?);
                    }
                    EnumPayload::Unnamed(vals)
                }
                JsonLayout::Named(fields) => {
                    let JsonValue::Object(obj_span) = &entry.value else {
                        return Err(text!("Expected JSON object for variant `{}::{}`", name, variant.name));
                    };
                    let mut named = Vec::with_capacity(fields.len());
                    for field in fields {
                        let Some(raw) = tree.member(*obj_span, field.name.as_str()) else {
                            return Err(text!("Variant `{}::{}` missing field `{}`", name, variant.name, field.name));
                        };
                        let val = decode_value(schema, field.shape, tree, raw, depth + 1)?;
                        named.push(NamedField { name: field.name.clone(), schema_node: field.shape, value: val });
                    }
                    EnumPayload::Named(named)
                }
            };
            Ok(ValueNode::Enum { name: name.clone(), variant_name: variant.name.clone(), payload })
        }
        _ => Err(text!("Expected JSON string or object for enum `{name}`")),
    }
}

/// Formats a compact human-readable schema type label for badges in the `TYPE` column.
#[must_use]
pub fn type_label(schema: &SchemaNodes, node_index: u32, depth: u32) -> Str {
    if depth > 4 {
        return Str::from_static("...");
    }
    let Ok(at) = at_node(schema, node_index) else {
        return Str::from_static("?");
    };
    match at.node() {
        SchemaNode::Boolean => Str::from_static("bool"),
        SchemaNode::Integer(kind) => Str::from_static(integer_name(*kind)),
        SchemaNode::Float(Float::F32) => Str::from_static("f32"),
        SchemaNode::Float(Float::F64) => Str::from_static("f64"),
        SchemaNode::String => Str::from_static("Str"),
        SchemaNode::Bytes => Str::from_static("Bytes"),
        SchemaNode::Json => Str::from_static("Json"),
        SchemaNode::Option(inner) => text!("Option<{}>", type_label(schema, *inner, depth + 1)),
        SchemaNode::Sequence(inner) => text!("Vec<{}>", type_label(schema, *inner, depth + 1)),
        SchemaNode::Set(inner) => text!("Set<{}>", type_label(schema, *inner, depth + 1)),
        SchemaNode::Array { element, length } => {
            text!("[{}; {length}]", type_label(schema, *element, depth + 1))
        }
        SchemaNode::Map { key, value } => {
            text!("Map<{}, {}>", type_label(schema, *key, depth + 1), type_label(schema, *value, depth + 1))
        }
        SchemaNode::Tuple { elements } => {
            if elements.is_empty() {
                Str::from_static("()")
            } else {
                let mut out = String::from("(");
                for (idx, elem) in elements.iter().enumerate() {
                    if idx > 0 {
                        out.push_str(", ");
                    }
                    out.push_str(type_label(schema, *elem, depth + 1).as_str());
                }
                if elements.len() == 1 {
                    out.push(',');
                }
                out.push(')');
                Str::from_owned(out)
            }
        }
        SchemaNode::Struct { name, .. } | SchemaNode::Enum { name, .. } => name.clone(),
        SchemaNode::Reference { .. } | SchemaNode::Link { .. } => Str::from_static("Link"),
    }
}

/// Classifies a schema node into a [`TypeCategory`] for subtle type-pill tinting.
#[must_use]
pub fn type_category(schema: &SchemaNodes, node_index: u32) -> TypeCategory {
    let Ok(at) = at_node(schema, node_index) else {
        return TypeCategory::Primitive;
    };
    match at.node() {
        SchemaNode::Boolean
        | SchemaNode::Integer(_)
        | SchemaNode::Float(_)
        | SchemaNode::String
        | SchemaNode::Bytes
        | SchemaNode::Json => TypeCategory::Primitive,
        SchemaNode::Enum { .. } => TypeCategory::Enum,
        SchemaNode::Struct { fields, .. } if fields.len() == 1 => {
            if let Ok(inner) = at_node(schema, fields[0].shape) {
                match inner.node() {
                    SchemaNode::Boolean
                    | SchemaNode::Integer(_)
                    | SchemaNode::Float(_)
                    | SchemaNode::String
                    | SchemaNode::Bytes
                    | SchemaNode::Json => return TypeCategory::Primitive,
                    SchemaNode::Array { element, .. } => {
                        if let Ok(elem) = at_node(schema, *element) {
                            if *elem.node() == SchemaNode::Integer(Integer::U8) {
                                return TypeCategory::Primitive;
                            }
                        }
                    }
                    _ => {}
                }
            }
            TypeCategory::Container
        }
        SchemaNode::Option(_)
        | SchemaNode::Sequence(_)
        | SchemaNode::Set(_)
        | SchemaNode::Array { .. }
        | SchemaNode::Map { .. }
        | SchemaNode::Tuple { .. }
        | SchemaNode::Struct { .. }
        | SchemaNode::Reference { .. }
        | SchemaNode::Link { .. } => TypeCategory::Container,
    }
}

/// Returns the Rust-style width name for `kind`.
#[must_use]
pub const fn integer_name(kind: Integer) -> &'static str {
    match kind {
        Integer::U8 => "u8",
        Integer::U16 => "u16",
        Integer::U32 => "u32",
        Integer::U64 => "u64",
        Integer::I8 => "i8",
        Integer::I16 => "i16",
        Integer::I32 => "i32",
        Integer::I64 => "i64",
    }
}

/// Detects a real color struct strictly by field-name and numeric-channel shape (`r/g/b[/a]` or `red/green/blue[/alpha]`).
///
/// Plain math vectors (`Vec3 { x, y, z }`, `Vec4 { x, y, z, w }`, `[f32; 3]`, `[u8; 4]`) never match, avoiding false
/// color swatches on positions, normals, or HDR vectors.
#[must_use]
pub fn detect_color_swatch(node: &ValueNode) -> Option<ColorSwatch> {
    let ValueNode::Struct { layout: StructLayoutKind::Named, fields, .. } = node else {
        return None;
    };

    let has_alpha = match fields.as_slice() {
        [f0, f1, f2]
            if (f0.name.as_str() == "r" && f1.name.as_str() == "g" && f2.name.as_str() == "b")
                || (f0.name.as_str() == "red" && f1.name.as_str() == "green" && f2.name.as_str() == "blue") =>
        {
            false
        }
        [f0, f1, f2, f3]
            if (f0.name.as_str() == "r"
                && f1.name.as_str() == "g"
                && f2.name.as_str() == "b"
                && f3.name.as_str() == "a")
                || (f0.name.as_str() == "red"
                    && f1.name.as_str() == "green"
                    && f2.name.as_str() == "blue"
                    && f3.name.as_str() == "alpha") =>
        {
            true
        }
        _ => return None,
    };

    let all_floats = fields.iter().all(|f| matches!(f.value, ValueNode::Float { .. }));
    if all_floats {
        let r = parse_float_field(&fields[0])?;
        let g = parse_float_field(&fields[1])?;
        let b = parse_float_field(&fields[2])?;
        let r_u8 = channel_f32_to_u8(r);
        let g_u8 = channel_f32_to_u8(g);
        let b_u8 = channel_f32_to_u8(b);
        let hex = text!("#{r_u8:02x}{g_u8:02x}{b_u8:02x}");
        let formatted = if has_alpha {
            let a = parse_float_field(&fields[3])?;
            text!("{hex}  rgba({r:.2}, {g:.2}, {b:.2}, {a:.2})")
        } else {
            text!("{hex}  rgb({r:.2}, {g:.2}, {b:.2})")
        };
        let colour = Colour { red: r.clamp(0.0, 1.0), green: g.clamp(0.0, 1.0), blue: b.clamp(0.0, 1.0), alpha: 1.0 };
        return Some(ColorSwatch { colour, hex, formatted });
    }

    let all_u8 = fields.iter().all(|f| matches!(f.value, ValueNode::Integer { kind: Integer::U8, .. }));
    if all_u8 {
        let r = parse_u8_field(&fields[0])?;
        let g = parse_u8_field(&fields[1])?;
        let b = parse_u8_field(&fields[2])?;
        let hex = text!("#{r:02x}{g:02x}{b:02x}");
        let formatted = if has_alpha {
            let a = parse_u8_field(&fields[3])?;
            text!("{hex}  rgba({r}, {g}, {b}, {a})")
        } else {
            text!("{hex}  rgb({r}, {g}, {b})")
        };
        let colour = Colour {
            red: srgb_byte_to_linear(r),
            green: srgb_byte_to_linear(g),
            blue: srgb_byte_to_linear(b),
            alpha: 1.0,
        };
        return Some(ColorSwatch { colour, hex, formatted });
    }

    None
}

fn parse_float_field(field: &NamedField) -> Option<f32> {
    let ValueNode::Float { text: raw, .. } = &field.value else {
        return None;
    };
    let parsed = raw.as_str().parse::<f32>().ok()?;
    parsed.is_finite().then_some(parsed)
}

fn parse_u8_field(field: &NamedField) -> Option<u8> {
    let ValueNode::Integer { kind: Integer::U8, text: raw } = &field.value else {
        return None;
    };
    raw.as_str().parse::<u8>().ok()
}

fn channel_f32_to_u8(value: f32) -> u8 {
    let clamped = value.clamp(0.0, 1.0);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let byte = (clamped * 255.0).round() as u8;
    byte
}

fn srgb_byte_to_linear(channel: u8) -> f32 {
    let encoded = f32::from(channel) / 255.0;
    if encoded <= 0.040_45 {
        encoded / 12.92
    } else {
        ((encoded + 0.055) / 1.055).powf(2.4)
    }
}
