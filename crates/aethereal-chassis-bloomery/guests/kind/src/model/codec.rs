//! Schema-driven JSON value decoding, ADR-0007 JSON emission, default value synthesis, and primitive validation,
//! delegating ADR-0007 layout, key, integer, float, and hex rules directly to `aethereal-data`.

use super::{
    COMPACT_BYTE_ARRAY_MAX_LENGTH, ENVELOPE_BUDGET_BYTES, EnumPayload, MapEntry, NamedField, OptionalValue,
    StructLayoutKind, ValidationState, ValueNode,
};
use aethereal_data::{
    Budget, DEPTH_LIMIT, FieldNode, FieldsNode, Float, Integer, JsonAt, JsonKeyShape, JsonLayout, JsonTree, JsonValue,
    SchemaNode, SchemaNodes, Str, json_key_shape, parse_json_integer, read_hex, read_json, text, validate_json_float,
    validate_json_key, write_hex, write_json_float, write_json_integer, write_json_string,
};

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

/// Decodes a [`JsonValue`] into a schema-typed [`ValueNode`] tree.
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
    let resolved_index = at.index();
    match at.node() {
        SchemaNode::Boolean => match value {
            JsonValue::Boolean(flag) => Ok(ValueNode::Bool(*flag)),
            _ => Err(Str::from_static("Expected JSON boolean")),
        },
        SchemaNode::Integer(kind) => {
            let text_val = match value {
                JsonValue::Number(num) => String::from(*num),
                JsonValue::String(s) => s.clone(),
                _ => return Err(Str::from_static("Expected JSON integer")),
            };
            let valid = validate_integer(*kind, &text_val);
            Ok(ValueNode::Integer { kind: *kind, text: text_val, valid })
        }
        SchemaNode::Float(kind) => {
            let text_val = match value {
                JsonValue::Number(num) => String::from(*num),
                JsonValue::String(s) => s.clone(),
                _ => return Err(Str::from_static("Expected JSON float")),
            };
            let valid = validate_float(*kind, &text_val);
            Ok(ValueNode::Float { kind: *kind, text: text_val, valid })
        }
        SchemaNode::String => match value {
            JsonValue::String(s) => Ok(ValueNode::Text(s.clone())),
            _ => Err(Str::from_static("Expected JSON string")),
        },
        SchemaNode::Bytes => match value {
            JsonValue::String(hex) => {
                let valid = validate_hex(hex, None);
                Ok(ValueNode::Bytes { hex: hex.clone(), valid })
            }
            _ => Err(Str::from_static("Expected JSON hex string for bytes")),
        },
        SchemaNode::Json => {
            let mut buf = String::new();
            tree.write(value, &mut buf);
            let valid = validate_json_text(&buf);
            Ok(ValueNode::JsonText { text: buf, valid })
        }
        SchemaNode::Option(inner) => {
            let wraps_null = could_be_null(schema, *inner);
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
                        decode_value(schema, *inner, tree, first, depth + 1)?
                    } else {
                        decode_value(schema, *inner, tree, other, depth + 1)?
                    };
                    OptionalValue::Present(Box::new(inner_val))
                }
            };
            Ok(ValueNode::Optional { inner_node: *inner, wraps_null, state })
        }
        SchemaNode::Sequence(element) => {
            let JsonValue::Array(span) = value else {
                return Err(Str::from_static("Expected JSON array for sequence"));
            };
            let mut items = Vec::with_capacity(tree.elements(*span).len());
            for elem in tree.elements(*span) {
                items.push(decode_value(schema, *element, tree, elem, depth + 1)?);
            }
            Ok(ValueNode::Sequence { element_node: *element, items })
        }
        SchemaNode::Set(element) => {
            let JsonValue::Array(span) = value else {
                return Err(Str::from_static("Expected JSON array for set"));
            };
            let mut items = Vec::with_capacity(tree.elements(*span).len());
            for elem in tree.elements(*span) {
                items.push(decode_value(schema, *element, tree, elem, depth + 1)?);
            }
            Ok(ValueNode::Set { element_node: *element, items })
        }
        SchemaNode::Array { element, length } => {
            let elem_at = at_node(schema, *element)?;
            if *elem_at.node() == SchemaNode::Integer(Integer::U8) {
                let JsonValue::String(hex) = value else {
                    return Err(Str::from_static("Expected JSON hex string for fixed byte array"));
                };
                if *length <= COMPACT_BYTE_ARRAY_MAX_LENGTH {
                    let mut bytes = Vec::new();
                    read_hex(&hex.trim().to_ascii_lowercase(), &mut bytes).map_err(|err| text!("{err}"))?;
                    let items = bytes
                        .into_iter()
                        .map(|byte| ValueNode::Integer {
                            kind: Integer::U8,
                            text: format!("{byte}"),
                            valid: ValidationState::Valid,
                        })
                        .collect();
                    return Ok(ValueNode::Array { element_node: *element, length: *length, as_hex_bytes: true, items });
                }

                let valid = validate_hex(hex, Some(*length));
                return Ok(ValueNode::ByteArray { length: *length, hex: hex.clone(), valid });
            }

            let JsonValue::Array(span) = value else {
                return Err(Str::from_static("Expected JSON array for fixed array"));
            };
            let mut items = Vec::with_capacity(tree.elements(*span).len());
            for elem in tree.elements(*span) {
                items.push(decode_value(schema, *element, tree, elem, depth + 1)?);
            }
            Ok(ValueNode::Array { element_node: *element, length: *length, as_hex_bytes: false, items })
        }
        SchemaNode::Map { key, value: val_node } => {
            let JsonValue::Object(span) = value else {
                return Err(Str::from_static("Expected JSON object for map"));
            };
            let mut entries = Vec::with_capacity(tree.members(*span).len());
            for member in tree.members(*span) {
                let key_valid = validate_map_key(schema, *key, &member.name);
                let val = decode_value(schema, *val_node, tree, &member.value, depth + 1)?;
                entries.push(MapEntry { key_text: member.name.clone(), key_valid, value: val });
            }
            Ok(ValueNode::Map { key_node: *key, value_node: *val_node, entries })
        }
        SchemaNode::Tuple { elements } => {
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
        SchemaNode::Struct { name, fields } => {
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
                        decoded_fields.push(NamedField {
                            name: field.name.clone(),
                            schema_node: field.shape,
                            value: val,
                        });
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
                        decoded_fields.push(NamedField {
                            name: field.name.clone(),
                            schema_node: field.shape,
                            value: val,
                        });
                    }
                }
            }
            Ok(ValueNode::Struct { name: name.clone(), layout, fields: decoded_fields })
        }
        SchemaNode::Enum { name, variants } => {
            let (variant_name, raw_payload) = match value {
                JsonValue::String(s) => (s.as_str(), None),
                JsonValue::Object(span) => {
                    let members = tree.members(*span);
                    let [only] = members else {
                        return Err(text!("Expected single-key object for enum `{name}`"));
                    };
                    (only.name.as_str(), Some(&only.value))
                }
                _ => return Err(text!("Expected string or object for enum `{name}`")),
            };
            let found = variants.iter().enumerate().find(|(_, v)| v.name.as_str() == variant_name);
            let Some((active_variant, variant)) = found else {
                return Err(text!("Unknown variant `{variant_name}` for enum `{name}`"));
            };
            let payload = match (JsonLayout::of_variant(&variant.fields), raw_payload) {
                (JsonLayout::Empty, None) => EnumPayload::Unit,
                (JsonLayout::Single(index), Some(raw)) => {
                    let inner = decode_value(schema, index, tree, raw, depth + 1)?;
                    EnumPayload::Single(Box::new(inner))
                }
                (JsonLayout::Several(indices), Some(JsonValue::Array(span))) => {
                    let raw_elems = tree.elements(*span);
                    let mut items = Vec::with_capacity(indices.len());
                    for (idx, elem_node) in indices.iter().enumerate() {
                        let Some(raw) = raw_elems.get(idx) else {
                            return Err(text!("Variant `{variant_name}` missing element {idx}"));
                        };
                        items.push(decode_value(schema, *elem_node, tree, raw, depth + 1)?);
                    }
                    EnumPayload::Unnamed(items)
                }
                (JsonLayout::Named(fields), Some(JsonValue::Object(span))) => {
                    let mut decoded = Vec::with_capacity(fields.len());
                    for field in fields {
                        let Some(raw) = tree.member(*span, field.name.as_str()) else {
                            return Err(text!("Variant `{variant_name}` missing field `{}`", field.name));
                        };
                        let val = decode_value(schema, field.shape, tree, raw, depth + 1)?;
                        decoded.push(NamedField { name: field.name.clone(), schema_node: field.shape, value: val });
                    }
                    EnumPayload::Named(decoded)
                }
                _ => return Err(text!("Payload shape mismatch for variant `{variant_name}` of `{name}`")),
            };
            Ok(ValueNode::Enum { name: name.clone(), schema_node: resolved_index, active_variant, payload })
        }
        SchemaNode::Reference { .. } | SchemaNode::Link { .. } => {
            Err(Str::from_static("Unreachable wrapped schema node"))
        }
    }
}

/// Synthesizes a schema-valid default [`ValueNode`] for `node_index`.
pub fn default_value(schema: &SchemaNodes, node_index: u32, depth: u32) -> ValueNode {
    if depth > DEPTH_LIMIT {
        return ValueNode::Text(String::new());
    }
    let Ok(at) = at_node(schema, node_index) else {
        return ValueNode::Text(String::new());
    };
    let resolved_index = at.index();
    match at.node() {
        SchemaNode::Boolean => ValueNode::Bool(false),
        SchemaNode::Integer(kind) => {
            ValueNode::Integer { kind: *kind, text: String::from("0"), valid: ValidationState::Valid }
        }
        SchemaNode::Float(kind) => {
            ValueNode::Float { kind: *kind, text: String::from("0.0"), valid: ValidationState::Valid }
        }
        SchemaNode::String => ValueNode::Text(String::new()),
        SchemaNode::Bytes => ValueNode::Bytes { hex: String::new(), valid: ValidationState::Valid },
        SchemaNode::Json => ValueNode::JsonText { text: String::from("null"), valid: ValidationState::Valid },
        SchemaNode::Option(inner) => ValueNode::Optional {
            inner_node: *inner,
            wraps_null: could_be_null(schema, *inner),
            state: OptionalValue::Absent,
        },
        SchemaNode::Sequence(element) => ValueNode::Sequence { element_node: *element, items: Vec::new() },
        SchemaNode::Set(element) => ValueNode::Set { element_node: *element, items: Vec::new() },
        SchemaNode::Array { element, length } => {
            let is_u8 = at_node(schema, *element).is_ok_and(|elem| *elem.node() == SchemaNode::Integer(Integer::U8));
            if is_u8 && *length > COMPACT_BYTE_ARRAY_MAX_LENGTH {
                return ValueNode::ByteArray {
                    length: *length,
                    hex: "00".repeat(*length as usize),
                    valid: ValidationState::Valid,
                };
            }
            let items = (0..*length).map(|_| default_value(schema, *element, depth + 1)).collect();
            ValueNode::Array { element_node: *element, length: *length, as_hex_bytes: is_u8, items }
        }
        SchemaNode::Map { key, value } => ValueNode::Map { key_node: *key, value_node: *value, entries: Vec::new() },
        SchemaNode::Tuple { elements } => {
            ValueNode::Tuple { elements: elements.iter().map(|idx| default_value(schema, *idx, depth + 1)).collect() }
        }
        SchemaNode::Struct { name, fields } => {
            let layout = struct_layout_kind(fields);
            let default_fields = fields
                .iter()
                .map(|field| NamedField {
                    name: field.name.clone(),
                    schema_node: field.shape,
                    value: default_value(schema, field.shape, depth + 1),
                })
                .collect();
            ValueNode::Struct { name: name.clone(), layout, fields: default_fields }
        }
        SchemaNode::Enum { name, variants } => {
            let payload =
                variants.first().map_or(EnumPayload::Unit, |v| default_enum_payload(schema, &v.fields, depth + 1));
            ValueNode::Enum { name: name.clone(), schema_node: resolved_index, active_variant: 0, payload }
        }
        SchemaNode::Reference { .. } | SchemaNode::Link { .. } => ValueNode::Text(String::new()),
    }
}

/// Synthesizes a schema-valid default [`EnumPayload`] for `fields`.
pub fn default_enum_payload(schema: &SchemaNodes, fields: &FieldsNode, depth: u32) -> EnumPayload {
    match JsonLayout::of_variant(fields) {
        JsonLayout::Empty => EnumPayload::Unit,
        JsonLayout::Single(index) => EnumPayload::Single(Box::new(default_value(schema, index, depth))),
        JsonLayout::Several(indices) => {
            EnumPayload::Unnamed(indices.iter().map(|idx| default_value(schema, *idx, depth)).collect())
        }
        JsonLayout::Named(named) => EnumPayload::Named(
            named
                .iter()
                .map(|field| NamedField {
                    name: field.name.clone(),
                    schema_node: field.shape,
                    value: default_value(schema, field.shape, depth),
                })
                .collect(),
        ),
    }
}

/// Synthesizes a clean default map key string for `key_node` using `index` to avoid immediate collisions.
pub fn default_map_key(schema: &SchemaNodes, key_node: u32, index: usize) -> String {
    match resolve_key_shape(schema, key_node) {
        Some(JsonKeyShape::Integer(_)) => format!("{index}"),
        Some(JsonKeyShape::String) | None => format!("key_{index}"),
        Some(JsonKeyShape::Bytes) => {
            let mut out = String::new();
            write_hex(&[(index & 0xff) as u8], &mut out);
            out
        }
        Some(JsonKeyShape::ByteArray(length)) => {
            let mut bytes = vec![0_u8; length as usize];
            if let Some(last) = bytes.last_mut() {
                *last = (index & 0xff) as u8;
            }
            let mut out = String::with_capacity(bytes.len() * 2);
            write_hex(&bytes, &mut out);
            out
        }
    }
}

/// Emits ADR-0007 canonical JSON text for `node`.
pub fn write_json(schema: &SchemaNodes, node: &ValueNode, out: &mut String) -> Result<(), Str> {
    match node {
        ValueNode::Bool(flag) => {
            out.push_str(if *flag {
                "true"
            } else {
                "false"
            });
            Ok(())
        }
        ValueNode::Integer { kind, text: raw, valid } => {
            if let Some(err) = valid.error_message() {
                return Err(Str::copy_str(err));
            }

            write_json_integer(*kind, raw, out).map_err(|err| text!("{err}"))
        }
        ValueNode::Float { kind, text: raw, valid } => {
            if let Some(err) = valid.error_message() {
                return Err(Str::copy_str(err));
            }

            write_json_float(*kind, raw, out).map_err(|err| text!("{err}"))
        }
        ValueNode::Text(s) => {
            write_json_string(s, out);
            Ok(())
        }
        ValueNode::Bytes { hex, valid } | ValueNode::ByteArray { hex, valid, .. } => {
            if let Some(err) = valid.error_message() {
                return Err(Str::copy_str(err));
            }
            out.push('"');
            out.push_str(&hex.trim().to_ascii_lowercase());
            out.push('"');

            Ok(())
        }
        ValueNode::JsonText { text: raw, valid } => {
            if let Some(err) = valid.error_message() {
                return Err(Str::copy_str(err));
            }
            out.push_str(raw.trim());

            Ok(())
        }
        ValueNode::Optional { wraps_null, state, .. } => match state {
            OptionalValue::Absent => {
                out.push_str("null");
                Ok(())
            }
            OptionalValue::Present(inner) => {
                if *wraps_null {
                    out.push('[');
                    write_json(schema, inner, out)?;
                    out.push(']');
                } else {
                    write_json(schema, inner, out)?;
                }
                Ok(())
            }
        },
        ValueNode::Sequence { items, .. } | ValueNode::Set { items, .. } => write_json_sequence(schema, items, out),
        ValueNode::Array { as_hex_bytes, items, .. } => {
            if *as_hex_bytes {
                let mut bytes = Vec::with_capacity(items.len());
                for item in items {
                    let ValueNode::Integer { text: raw, valid, .. } = item else {
                        return Err(Str::from_static("Expected u8 byte element"));
                    };
                    if let Some(err) = valid.error_message() {
                        return Err(Str::copy_str(err));
                    }
                    let parsed = parse_json_integer(Integer::U8, raw).map_err(|err| text!("{err}"))?;
                    bytes.push(parsed as u8);
                }
                out.push('"');
                write_hex(&bytes, out);
                out.push('"');

                return Ok(());
            }

            write_json_sequence(schema, items, out)
        }
        ValueNode::Map { key_node, entries, .. } => {
            let key_shape = resolve_key_shape(schema, *key_node);
            out.push('{');
            for (idx, entry) in entries.iter().enumerate() {
                if let Some(err) = entry.key_valid.error_message() {
                    return Err(Str::copy_str(err));
                }
                if idx > 0 {
                    out.push(',');
                }
                let formatted_key = format_map_key(key_shape, &entry.key_text)?;
                write_json_string(&formatted_key, out);
                out.push(':');
                write_json(schema, &entry.value, out)?;
            }
            out.push('}');

            Ok(())
        }
        ValueNode::Tuple { elements } => write_json_sequence(schema, elements, out),
        ValueNode::Struct { layout, fields, .. } => match layout {
            StructLayoutKind::Empty => {
                out.push_str("{}");
                Ok(())
            }
            StructLayoutKind::Single => write_json(schema, &fields[0].value, out),
            StructLayoutKind::Positional => {
                out.push('[');
                for (idx, field) in fields.iter().enumerate() {
                    if idx > 0 {
                        out.push(',');
                    }
                    write_json(schema, &field.value, out)?;
                }
                out.push(']');

                Ok(())
            }
            StructLayoutKind::Named => write_json_named_fields(schema, fields, out),
        },
        ValueNode::Enum { schema_node, active_variant, payload, .. } => {
            let Some(SchemaNode::Enum { variants, .. }) = schema.node(*schema_node) else {
                return Err(Str::from_static("Missing enum definition in schema"));
            };
            let Some(variant) = variants.get(*active_variant) else {
                return Err(Str::from_static("Enum variant index out of range"));
            };
            match payload {
                EnumPayload::Unit => {
                    write_json_string(variant.name.as_str(), out);
                    Ok(())
                }
                EnumPayload::Single(inner) => {
                    out.push('{');
                    write_json_string(variant.name.as_str(), out);
                    out.push(':');
                    write_json(schema, inner, out)?;
                    out.push('}');
                    Ok(())
                }
                EnumPayload::Unnamed(items) => {
                    out.push('{');
                    write_json_string(variant.name.as_str(), out);
                    out.push(':');
                    write_json_sequence(schema, items, out)?;
                    out.push('}');
                    Ok(())
                }
                EnumPayload::Named(fields) => {
                    out.push('{');
                    write_json_string(variant.name.as_str(), out);
                    out.push(':');
                    write_json_named_fields(schema, fields, out)?;
                    out.push('}');
                    Ok(())
                }
            }
        }
    }
}

fn write_json_sequence(schema: &SchemaNodes, items: &[ValueNode], out: &mut String) -> Result<(), Str> {
    out.push('[');
    for (idx, item) in items.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        write_json(schema, item, out)?;
    }
    out.push(']');

    Ok(())
}

fn write_json_named_fields(schema: &SchemaNodes, fields: &[NamedField], out: &mut String) -> Result<(), Str> {
    out.push('{');
    for (idx, field) in fields.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        write_json_string(field.name.as_str(), out);
        out.push(':');
        write_json(schema, &field.value, out)?;
    }
    out.push('}');

    Ok(())
}

fn format_map_key(key_shape: Option<JsonKeyShape>, raw: &str) -> Result<String, Str> {
    match key_shape {
        Some(JsonKeyShape::Bytes | JsonKeyShape::ByteArray(_)) => Ok(raw.trim().to_ascii_lowercase()),
        Some(JsonKeyShape::Integer(kind)) => {
            let parsed = parse_json_integer(kind, raw).map_err(|err| text!("{err}"))?;
            Ok(format!("{parsed}"))
        }
        Some(JsonKeyShape::String) | None => Ok(String::from(raw)),
    }
}

/// Formats a compact human-readable schema type label for badges.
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
        SchemaNode::String => Str::from_static("str"),
        SchemaNode::Bytes => Str::from_static("bytes"),
        SchemaNode::Json => Str::from_static("json"),
        SchemaNode::Option(inner) => text!("Option<{}>", type_label(schema, *inner, depth + 1)),
        SchemaNode::Sequence(inner) => text!("Vec<{}>", type_label(schema, *inner, depth + 1)),
        SchemaNode::Set(inner) => text!("Set<{}>", type_label(schema, *inner, depth + 1)),
        SchemaNode::Array { element, length } => {
            text!("[{}; {length}]", type_label(schema, *element, depth + 1))
        }
        SchemaNode::Map { key, value } => {
            text!("Map<{}, {}>", type_label(schema, *key, depth + 1), type_label(schema, *value, depth + 1))
        }
        SchemaNode::Tuple { elements } => text!("tuple({})", elements.len()),
        SchemaNode::Struct { name, .. } | SchemaNode::Enum { name, .. } => name.clone(),
        SchemaNode::Reference { .. } | SchemaNode::Link { .. } => Str::from_static("link"),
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

/// Validates an integer text input against `kind`'s exact bit-width bounds via `aethereal-data`.
#[must_use]
pub fn validate_integer(kind: Integer, raw: &str) -> ValidationState {
    match parse_json_integer(kind, raw) {
        Ok(_) => ValidationState::Valid,
        Err(err) => ValidationState::Invalid(text!("Invalid {}: {err}", integer_name(kind))),
    }
}

/// Validates a float text input against `kind` via `aethereal-data`.
#[must_use]
pub fn validate_float(kind: Float, raw: &str) -> ValidationState {
    match validate_json_float(kind, raw) {
        Ok(()) => ValidationState::Valid,
        Err(err) => ValidationState::Invalid(text!("{err}")),
    }
}

/// Validates a hex byte string via `aethereal-data::read_hex` (optionally enforcing exact byte length).
#[must_use]
pub fn validate_hex(raw: &str, fixed_bytes: Option<u32>) -> ValidationState {
    let lowered = raw.trim().to_ascii_lowercase();
    let mut bytes = Vec::new();
    if let Err(err) = read_hex(&lowered, &mut bytes) {
        return ValidationState::Invalid(text!("{err}"));
    }
    if let Some(expected) = fixed_bytes {
        if bytes.len() != expected as usize {
            return ValidationState::Invalid(text!(
                "Expected {expected} bytes ({} hex chars), got {} bytes",
                expected * 2,
                bytes.len()
            ));
        }
    }

    ValidationState::Valid
}

/// Validates raw JSON text via `aethereal-data`'s JSON parser.
#[must_use]
pub fn validate_json_text(raw: &str) -> ValidationState {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ValidationState::Invalid(Str::from_static("Expected JSON value"));
    }

    let mut budget = Budget::new(ENVELOPE_BUDGET_BYTES);
    match read_json(trimmed, &mut budget) {
        Ok(_) => ValidationState::Valid,
        Err(err) => ValidationState::Invalid(text!("Invalid JSON: {err}")),
    }
}

fn resolve_key_shape(schema: &SchemaNodes, key_node: u32) -> Option<JsonKeyShape> {
    let at = JsonAt::rooted(schema, key_node)?;
    json_key_shape(at).ok()
}

/// Validates one map entry key string against `key_node`'s key shape via `aethereal-data`.
#[must_use]
pub fn validate_map_key(schema: &SchemaNodes, key_node: u32, raw: &str) -> ValidationState {
    let Some(key_shape) = resolve_key_shape(schema, key_node) else {
        return ValidationState::Valid;
    };
    let normalized = match format_map_key(Some(key_shape), raw) {
        Ok(text_val) => text_val,
        Err(err) => return ValidationState::Invalid(err),
    };
    match validate_json_key(key_shape, &normalized) {
        Ok(()) => ValidationState::Valid,
        Err(err) => ValidationState::Invalid(text!("{err}")),
    }
}
