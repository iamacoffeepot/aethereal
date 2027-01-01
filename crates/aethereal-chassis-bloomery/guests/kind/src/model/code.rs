//! Rust schema formatting directly from embedded [`SchemaNodes`], plus lightweight theme-aware syntax
//! line tokenization for the `Code` and `JSON` tabs of [`KindViewer`](crate::KindViewer).

use super::decode::integer_name;
use aethereal_data::{FieldsNode, Float, JsonLayout, KindHead, SchemaNode, SchemaNodes, Str, text};
use aethereal_lattice::palette::{Ink, Palette};
use aethereal_render::text::Run;
use std::collections::BTreeSet;
use std::fmt::Write as _;

/// One numbered, syntax-highlighted line rendered inside a virtualized `Scroll` pane.
#[derive(Debug, Clone, PartialEq)]
pub struct CodeLine {
    pub number: u32,
    pub gutter: Str,
    pub runs: Vec<Run>,
}

/// Formats readable Rust `struct` / `enum` definitions directly from the `Envelope`'s embedded [`SchemaNodes`].
///
/// The root type is emitted first followed by its referenced nested `struct` and `enum` types in deterministic
/// traversal order.
#[must_use]
pub fn format_rust_schema(schema: &SchemaNodes, root_name: &Str, head: KindHead) -> Str {
    let key_hex = u64::from_le_bytes(head.key.plain_bytes());
    let mut out = String::new();
    let _ = writeln!(out, "// kind: {root_name} (key 0x{key_hex:016x})");
    let _ = writeln!(out, "// generated from {} embedded SchemaNodes", schema.count());

    let root_index = schema.count().saturating_sub(1);
    let mut visited = BTreeSet::new();
    let mut ordered_defs = Vec::new();
    collect_named_defs(schema, root_index, &mut visited, &mut ordered_defs);

    if let Some(root_node) = schema.node(root_index) {
        if !matches!(root_node, SchemaNode::Struct { .. } | SchemaNode::Enum { .. }) {
            out.push('\n');
            let _ = writeln!(out, "pub type Root = {};", rust_type(schema, root_index, 0));
        }
    }

    for node_index in ordered_defs {
        let Some(node) = schema.node(node_index) else {
            continue;
        };
        out.push('\n');
        match node {
            SchemaNode::Struct { name, fields } => {
                write_struct_def(&mut out, schema, name, fields);
            }
            SchemaNode::Enum { name, variants } => {
                write_enum_def(&mut out, schema, name, variants);
            }
            _ => {}
        }
    }

    Str::from_owned(out)
}

fn collect_named_defs(schema: &SchemaNodes, index: u32, visited: &mut BTreeSet<u32>, out: &mut Vec<u32>) {
    if !visited.insert(index) {
        return;
    }
    let Some(node) = schema.node(index) else {
        return;
    };
    match node {
        SchemaNode::Struct { fields, .. } => {
            out.push(index);
            for field in fields {
                collect_named_defs(schema, field.shape, visited, out);
            }
        }
        SchemaNode::Enum { variants, .. } => {
            out.push(index);
            for variant in variants {
                match &variant.fields {
                    FieldsNode::Named(fields) => {
                        for field in fields {
                            collect_named_defs(schema, field.shape, visited, out);
                        }
                    }
                    FieldsNode::Unnamed(indices) => {
                        for child in indices {
                            collect_named_defs(schema, *child, visited, out);
                        }
                    }
                }
            }
        }
        SchemaNode::Option(child)
        | SchemaNode::Sequence(child)
        | SchemaNode::Set(child)
        | SchemaNode::Array { element: child, .. }
        | SchemaNode::Reference { written: child, .. }
        | SchemaNode::Link { written: child, .. } => {
            collect_named_defs(schema, *child, visited, out);
        }
        SchemaNode::Map { key, value } => {
            collect_named_defs(schema, *key, visited, out);
            collect_named_defs(schema, *value, visited, out);
        }
        SchemaNode::Tuple { elements } => {
            for child in elements {
                collect_named_defs(schema, *child, visited, out);
            }
        }
        SchemaNode::Boolean
        | SchemaNode::Integer(_)
        | SchemaNode::Float(_)
        | SchemaNode::String
        | SchemaNode::Bytes
        | SchemaNode::Json => {}
    }
}

fn write_struct_def(out: &mut String, schema: &SchemaNodes, name: &Str, fields: &[aethereal_data::FieldNode]) {
    match JsonLayout::of_struct(fields) {
        JsonLayout::Empty => {
            let _ = writeln!(out, "pub struct {name};");
        }
        JsonLayout::Single(shape) => {
            let _ = writeln!(out, "pub struct {name}(pub {});", rust_type(schema, shape, 0));
        }
        JsonLayout::Several(shapes) => {
            let _ = write!(out, "pub struct {name}(");
            for (idx, shape) in shapes.iter().enumerate() {
                if idx > 0 {
                    out.push_str(", ");
                }
                let _ = write!(out, "pub {}", rust_type(schema, *shape, 0));
            }
            out.push_str(");\n");
        }
        JsonLayout::Named(named_fields) => {
            let _ = writeln!(out, "pub struct {name} {{");
            for field in named_fields {
                let _ = writeln!(out, "    pub {}: {},", field.name, rust_type(schema, field.shape, 0));
            }
            out.push_str("}\n");
        }
    }
}

fn write_enum_def(out: &mut String, schema: &SchemaNodes, name: &Str, variants: &[aethereal_data::VariantNode]) {
    let _ = writeln!(out, "pub enum {name} {{");
    for variant in variants {
        match &variant.fields {
            FieldsNode::Unnamed(indices) if indices.is_empty() => {
                let _ = writeln!(out, "    {},", variant.name);
            }
            FieldsNode::Unnamed(indices) => {
                let _ = write!(out, "    {}(", variant.name);
                for (idx, shape) in indices.iter().enumerate() {
                    if idx > 0 {
                        out.push_str(", ");
                    }
                    out.push_str(rust_type(schema, *shape, 0).as_str());
                }
                out.push_str("),\n");
            }
            FieldsNode::Named(fields) => {
                let _ = writeln!(out, "    {} {{", variant.name);
                for field in fields {
                    let _ = writeln!(out, "        {}: {},", field.name, rust_type(schema, field.shape, 0));
                }
                out.push_str("    },\n");
            }
        }
    }
    out.push_str("}\n");
}

fn rust_type(schema: &SchemaNodes, node_index: u32, depth: u32) -> Str {
    if depth > 16 {
        return Str::from_static("...");
    }
    let Some(node) = schema.node(node_index) else {
        return Str::from_static("/* unknown */");
    };
    match node {
        SchemaNode::Boolean => Str::from_static("bool"),
        SchemaNode::Integer(kind) => Str::from_static(integer_name(*kind)),
        SchemaNode::Float(Float::F32) => Str::from_static("f32"),
        SchemaNode::Float(Float::F64) => Str::from_static("f64"),
        SchemaNode::String => Str::from_static("Str"),
        SchemaNode::Bytes => Str::from_static("Bytes"),
        SchemaNode::Json => Str::from_static("Json"),
        SchemaNode::Option(inner) => text!("Option<{}>", rust_type(schema, *inner, depth + 1)),
        SchemaNode::Sequence(inner) => text!("Vec<{}>", rust_type(schema, *inner, depth + 1)),
        SchemaNode::Set(inner) => text!("BTreeSet<{}>", rust_type(schema, *inner, depth + 1)),
        SchemaNode::Array { element, length } => text!("[{}; {length}]", rust_type(schema, *element, depth + 1)),
        SchemaNode::Map { key, value } => {
            text!("BTreeMap<{}, {}>", rust_type(schema, *key, depth + 1), rust_type(schema, *value, depth + 1))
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
                    out.push_str(rust_type(schema, *elem, depth + 1).as_str());
                }
                if elements.len() == 1 {
                    out.push(',');
                }
                out.push(')');
                Str::from_owned(out)
            }
        }
        SchemaNode::Struct { name, .. } | SchemaNode::Enum { name, .. } => name.clone(),
        SchemaNode::Reference { written, .. } => text!("Reference<{}>", rust_type(schema, *written, depth + 1)),
        SchemaNode::Link { written, kind } => {
            let inner = rust_type(schema, *written, depth + 1);
            match kind {
                Some(key) => {
                    let hex = u64::from_le_bytes(key.plain_bytes());
                    text!("Link<{inner}> /* 0x{hex:016x} */")
                }
                None => text!("Link<{inner}>"),
            }
        }
    }
}

/// Tokenizes generated Rust schema text into numbered, theme-calibrated [`CodeLine`] entries.
#[must_use]
pub fn tokenize_rust_lines(source: &str, palette: &Palette) -> Vec<CodeLine> {
    source
        .lines()
        .enumerate()
        .map(|(idx, line)| {
            let number = (idx + 1) as u32;
            let runs = highlight_rust_line(line, palette);
            CodeLine { number, gutter: text!("{number}"), runs }
        })
        .collect()
}

fn highlight_rust_line(line: &str, palette: &Palette) -> Vec<Run> {
    if line.is_empty() {
        return vec![palette.run(Str::from_static(" "), Ink::Text)];
    }

    let mut runs = Vec::new();
    let bytes = line.as_bytes();
    let mut pos = 0;

    while pos < bytes.len() {
        if line[pos..].starts_with("//") {
            push_run(&mut runs, palette.run(Str::copy_str(&line[pos..]), Ink::Dim));
            break;
        }
        if line[pos..].starts_with("/*") {
            let end = line[pos + 2..].find("*/").map_or(bytes.len(), |offset| pos + 2 + offset + 2);
            push_run(&mut runs, palette.run(Str::copy_str(&line[pos..end]), Ink::Dim));
            pos = end;
            continue;
        }
        let b = bytes[pos];
        if b == b'"' {
            let start = pos;
            pos += 1;
            while pos < bytes.len() {
                if bytes[pos] == b'\\' && pos + 1 < bytes.len() {
                    pos += 2;
                    continue;
                }
                if bytes[pos] == b'"' {
                    pos += 1;
                    break;
                }
                pos += 1;
            }
            push_run(&mut runs, palette.run(Str::copy_str(&line[start..pos]), Ink::Lichen));
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = pos;
            while pos < bytes.len() && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_') {
                pos += 1;
            }
            let word = &line[start..pos];
            let ink = if matches!(word, "pub" | "struct" | "enum" | "type") {
                Ink::Pass2
            } else if is_rust_type_token(word) {
                Ink::Link
            } else {
                Ink::Text
            };
            push_run(&mut runs, palette.run(Str::copy_str(word), ink));
            continue;
        }
        if b.is_ascii_digit() {
            let start = pos;
            while pos < bytes.len() && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_') {
                pos += 1;
            }
            push_run(&mut runs, palette.run(Str::copy_str(&line[start..pos]), Ink::Mark));
            continue;
        }
        let ch_len = line[pos..].chars().next().map_or(1, char::len_utf8);
        let ink = if b.is_ascii_whitespace() {
            Ink::Text
        } else {
            Ink::Dim
        };
        push_run(&mut runs, palette.run(Str::copy_str(&line[pos..pos + ch_len]), ink));
        pos += ch_len;
    }

    runs
}

fn is_rust_type_token(word: &str) -> bool {
    matches!(
        word,
        "bool"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "f32"
            | "f64"
            | "Str"
            | "Bytes"
            | "Json"
            | "Vec"
            | "Option"
            | "BTreeMap"
            | "BTreeSet"
            | "Link"
            | "Reference"
    ) || word.chars().next().is_some_and(char::is_uppercase)
}

/// Splits canonical pretty-printed JSON into numbered, theme-calibrated [`CodeLine`] entries.
#[must_use]
pub fn format_json_lines(pretty_json: &str, palette: &Palette) -> Vec<CodeLine> {
    pretty_json
        .lines()
        .enumerate()
        .map(|(idx, line)| {
            let number = (idx + 1) as u32;
            let runs = highlight_json_line(line, palette);
            CodeLine { number, gutter: text!("{number}"), runs }
        })
        .collect()
}

fn highlight_json_line(line: &str, palette: &Palette) -> Vec<Run> {
    if line.is_empty() {
        return vec![palette.run(Str::from_static(" "), Ink::Text)];
    }

    let mut runs = Vec::new();
    let bytes = line.as_bytes();
    let mut pos = 0;

    while pos < bytes.len() {
        let b = bytes[pos];
        if b == b'"' {
            let start = pos;
            pos += 1;
            while pos < bytes.len() {
                if bytes[pos] == b'\\' && pos + 1 < bytes.len() {
                    pos += 2;
                    continue;
                }
                if bytes[pos] == b'"' {
                    pos += 1;
                    break;
                }
                pos += 1;
            }
            let after = line[pos..].trim_start();
            let ink = if after.starts_with(':') {
                Ink::Link
            } else {
                Ink::Lichen
            };
            push_run(&mut runs, palette.run(Str::copy_str(&line[start..pos]), ink));
            continue;
        }
        if b.is_ascii_digit() || (b == b'-' && bytes.get(pos + 1).is_some_and(u8::is_ascii_digit)) {
            let start = pos;
            pos += 1;
            while pos < bytes.len()
                && (bytes[pos].is_ascii_digit() || matches!(bytes[pos], b'.' | b'e' | b'E' | b'+' | b'-'))
            {
                pos += 1;
            }
            push_run(&mut runs, palette.run(Str::copy_str(&line[start..pos]), Ink::Mark));
            continue;
        }
        if b.is_ascii_alphabetic() {
            let start = pos;
            while pos < bytes.len() && bytes[pos].is_ascii_alphabetic() {
                pos += 1;
            }
            let word = &line[start..pos];
            let ink = if matches!(word, "true" | "false" | "null") {
                Ink::Pass2
            } else {
                Ink::Text
            };
            push_run(&mut runs, palette.run(Str::copy_str(word), ink));
            continue;
        }
        let ch_len = line[pos..].chars().next().map_or(1, char::len_utf8);
        let ink = if b.is_ascii_whitespace() {
            Ink::Text
        } else {
            Ink::Dim
        };
        push_run(&mut runs, palette.run(Str::copy_str(&line[pos..pos + ch_len]), ink));
        pos += ch_len;
    }

    runs
}

fn push_run(runs: &mut Vec<Run>, next: Run) {
    if let Some(last) = runs.last_mut() {
        if last.colour == next.colour {
            let merged = text!("{}{}", last.text, next.text);
            last.text = merged;
            return;
        }
    }
    runs.push(next);
}
