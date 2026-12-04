//! Type layout (in-memory size, alignment, field offsets), `Copy` classification, and ADR-0003/ADR-0006 `SchemaNodes`
//! construction for Quine types (ADR-0066).

use crate::ir::{EnumDef, EnumId, FloatType, IntType, StructDef, StructId, Type};
use aethereal_data::{FieldNode, FieldsNode, Float, Integer, SchemaNode, SchemaNodes, Str, VariantNode};
use wasm_encoder::ValType;

/// Computed in-memory layout of a Core IR [`Type`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypeLayout {
    pub size: u32,
    pub align: u32,
}

/// Computed layout of a struct's fields.
#[derive(Debug, Clone)]
pub struct StructLayout {
    pub size: u32,
    pub align: u32,
    pub field_offsets: Vec<u32>,
}

/// Computed layout of an enum: 4-byte `u32` tag + aligned union of variant payloads.
#[derive(Debug, Clone)]
pub struct EnumLayout {
    pub size: u32,
    pub align: u32,
    pub payload_offset: u32,
    pub variant_field_offsets: Vec<Vec<u32>>,
}

/// Aligns `offset` up to the next multiple of `align` (a power of two >= 1).
#[must_use]
pub const fn align_up(offset: u32, align: u32) -> u32 {
    let a = if align == 0 {
        1
    } else {
        align
    };
    (offset + a - 1) & !(a - 1)
}

/// Returns whether a [`Type`] is passed and returned directly as a single WASM scalar value (or zero values for ZSTs).
#[must_use]
pub const fn is_wasm_scalar(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Unit
            | Type::Never
            | Type::Bool
            | Type::Char
            | Type::Int(_)
            | Type::Float(_)
            | Type::Time
            | Type::WallTime
            | Type::Level
            | Type::Upgrade
            | Type::Why
            | Type::Ref { .. }
            | Type::TurnCtx
            | Type::BeginningCtx
            | Type::EndingCtx
            | Type::Portable(_)
    )
}

/// Returns the single WASM [`ValType`] for a scalar [`Type`], or `None` for zero-sized / aggregate types.
#[must_use]
pub const fn scalar_val_type(ty: &Type) -> Option<ValType> {
    match ty {
        Type::Unit
        | Type::Never
        | Type::Struct(_)
        | Type::Enum(_)
        | Type::Tuple(_)
        | Type::Option(_)
        | Type::Result { .. }
        | Type::Fault
        | Type::TakeOverError
        | Type::ActorRef
        | Type::Held(_)
        | Type::Answered(_)
        | Type::Ended
        | Type::StaticStr
        | Type::TurnCtx
        | Type::BeginningCtx
        | Type::EndingCtx
        | Type::Portable(_) => None,
        Type::Bool
        | Type::Char
        | Type::Int(IntType::I8 | IntType::U8 | IntType::I16 | IntType::U16 | IntType::I32 | IntType::U32)
        | Type::Level
        | Type::Upgrade
        | Type::Why
        | Type::Ref { .. } => Some(ValType::I32),
        Type::Int(IntType::I64 | IntType::U64) | Type::Time | Type::WallTime => Some(ValType::I64),
        Type::Float(FloatType::F32) => Some(ValType::F32),
        Type::Float(FloatType::F64) => Some(ValType::F64),
    }
}

/// Returns whether `ty` is zero-sized in linear memory.
#[must_use]
pub fn is_zero_sized(ty: &Type, structs: &[StructDef], enums: &[EnumDef]) -> bool {
    type_layout(ty, structs, enums).size == 0
}

/// Computes the in-memory size and alignment of `ty`.
#[must_use]
pub fn type_layout(ty: &Type, structs: &[StructDef], enums: &[EnumDef]) -> TypeLayout {
    match ty {
        Type::Unit | Type::Never | Type::TurnCtx | Type::BeginningCtx | Type::EndingCtx | Type::Portable(_) => {
            TypeLayout { size: 0, align: 1 }
        }
        Type::Bool => TypeLayout { size: 1, align: 1 },
        Type::Char | Type::Level | Type::Upgrade | Type::Why | Type::Ref { .. } => TypeLayout { size: 4, align: 4 },
        Type::Int(int) => TypeLayout { size: int.bytes(), align: int.bytes() },
        Type::Float(float) => TypeLayout { size: float.bytes(), align: float.bytes() },
        Type::Time | Type::WallTime => TypeLayout { size: 8, align: 8 },
        Type::TakeOverError | Type::StaticStr => TypeLayout { size: 8, align: 4 },
        Type::Fault | Type::ActorRef => TypeLayout { size: 16, align: 8 },
        Type::Ended => TypeLayout { size: 24, align: 8 },
        Type::Held(_) => TypeLayout { size: 40, align: 8 },
        Type::Struct(id) => {
            let layout = struct_layout(*id, structs, enums);
            TypeLayout { size: layout.size, align: layout.align }
        }
        Type::Enum(id) => {
            let layout = enum_layout(*id, structs, enums);
            TypeLayout { size: layout.size, align: layout.align }
        }
        Type::Tuple(elems) => {
            let layout = tuple_layout(elems, structs, enums);
            TypeLayout { size: layout.size, align: layout.align }
        }
        Type::Option(inner) => {
            let inner_layout = type_layout(inner, structs, enums);
            let align = inner_layout.align.max(1);
            let payload_off = align_up(1, align);
            let size = align_up(payload_off + inner_layout.size, align);
            TypeLayout { size, align }
        }
        Type::Result { ok, err } => {
            let ok_layout = type_layout(ok, structs, enums);
            let err_layout = type_layout(err, structs, enums);
            let align = 4u32.max(ok_layout.align).max(err_layout.align);
            let payload_off = align_up(4, align);
            let payload_size = ok_layout.size.max(err_layout.size);
            let size = align_up(payload_off + payload_size, align);
            TypeLayout { size, align }
        }
        Type::Answered(inner) => {
            let inner_layout = type_layout(inner, structs, enums);
            let align = 4u32.max(inner_layout.align);
            let payload_off = align_up(4, align);
            let size = align_up(payload_off + inner_layout.size, align);
            TypeLayout { size, align }
        }
    }
}

/// Computes the byte offset of the payload inside `Option<inner>`.
#[must_use]
pub fn option_payload_offset(inner: &Type, structs: &[StructDef], enums: &[EnumDef]) -> u32 {
    let inner_layout = type_layout(inner, structs, enums);
    align_up(1, inner_layout.align.max(1))
}

/// Computes the byte offset of the payload inside `Result<ok, err>`.
#[must_use]
pub fn result_payload_offset(ok: &Type, err: &Type, structs: &[StructDef], enums: &[EnumDef]) -> u32 {
    let ok_layout = type_layout(ok, structs, enums);
    let err_layout = type_layout(err, structs, enums);
    let align = 4u32.max(ok_layout.align).max(err_layout.align);
    align_up(4, align)
}

/// Computes the byte offset of the payload inside `Answered<inner>`.
#[must_use]
pub fn answered_payload_offset(inner: &Type, structs: &[StructDef], enums: &[EnumDef]) -> u32 {
    let inner_layout = type_layout(inner, structs, enums);
    let align = 4u32.max(inner_layout.align);
    align_up(4, align)
}

/// Computes the layout of a tuple's elements.
#[must_use]
pub fn tuple_layout(elems: &[Type], structs: &[StructDef], enums: &[EnumDef]) -> StructLayout {
    let mut offset = 0u32;
    let mut max_align = 1u32;
    let mut offsets = Vec::with_capacity(elems.len());
    for elem in elems {
        let layout = type_layout(elem, structs, enums);
        max_align = max_align.max(layout.align);
        offset = align_up(offset, layout.align);
        offsets.push(offset);
        offset += layout.size;
    }
    let size = align_up(offset, max_align);
    StructLayout { size, align: max_align, field_offsets: offsets }
}

/// Computes the layout of a user-defined struct.
#[must_use]
pub fn struct_layout(id: StructId, structs: &[StructDef], enums: &[EnumDef]) -> StructLayout {
    let def = &structs[id.0];
    let field_tys: Vec<Type> = def.fields.iter().map(|field| field.ty.clone()).collect();
    tuple_layout(&field_tys, structs, enums)
}

/// Computes the layout of a user-defined enum (`u32` tag + aligned variant payloads).
#[must_use]
pub fn enum_layout(id: EnumId, structs: &[StructDef], enums: &[EnumDef]) -> EnumLayout {
    let def = &enums[id.0];
    let mut max_align = 4u32;
    for variant in &def.variants {
        for field in &variant.fields {
            let layout = type_layout(&field.ty, structs, enums);
            max_align = max_align.max(layout.align);
        }
    }
    let payload_offset = align_up(4, max_align);
    let mut max_end = payload_offset;
    let mut variant_field_offsets = Vec::with_capacity(def.variants.len());
    for variant in &def.variants {
        let mut cur = payload_offset;
        let mut offsets = Vec::with_capacity(variant.fields.len());
        for field in &variant.fields {
            let layout = type_layout(&field.ty, structs, enums);
            cur = align_up(cur, layout.align);
            offsets.push(cur);
            cur += layout.size;
        }
        max_end = max_end.max(cur);
        variant_field_offsets.push(offsets);
    }
    let size = align_up(max_end, max_align);
    EnumLayout { size, align: max_align, payload_offset, variant_field_offsets }
}

/// Returns whether `ty` implements `Copy` in Quine's ownership checker.
#[must_use]
pub fn is_copy_type(ty: &Type, structs: &[StructDef], enums: &[EnumDef]) -> bool {
    match ty {
        Type::Unit
        | Type::Never
        | Type::Bool
        | Type::Char
        | Type::Int(_)
        | Type::Float(_)
        | Type::Time
        | Type::WallTime
        | Type::Level
        | Type::Upgrade
        | Type::Why
        | Type::ActorRef
        | Type::StaticStr
        | Type::Ref { mutable: false, .. } => true,
        Type::Ref { mutable: true, .. }
        | Type::Fault
        | Type::TakeOverError
        | Type::Held(_)
        | Type::Ended
        | Type::Portable(_)
        | Type::TurnCtx
        | Type::BeginningCtx
        | Type::EndingCtx => false,
        Type::Struct(id) => structs[id.0].is_copy,
        Type::Enum(id) => enums[id.0].is_copy,
        Type::Tuple(elems) => elems.iter().all(|elem| is_copy_type(elem, structs, enums)),
        Type::Option(inner) | Type::Answered(inner) => is_copy_type(inner, structs, enums),
        Type::Result { ok, err } => is_copy_type(ok, structs, enums) && is_copy_type(err, structs, enums),
    }
}

/// Builds a canonical ADR-0003 [`SchemaNodes`] matching `aethereal-data-derive` for any plain wire [`Type`].
///
/// # Errors
///
/// Returns an error description if `ty` cannot be represented on the ADR-0002 wire (e.g. borrows or context handles)
/// or fails `SchemaNodes::from_nodes` validation.
pub fn build_schema_nodes(ty: &Type, structs: &[StructDef], enums: &[EnumDef]) -> Result<SchemaNodes, String> {
    let mut nodes: Vec<SchemaNode> = Vec::new();
    let _ = intern_schema_node(ty, structs, enums, &mut nodes)?;
    SchemaNodes::from_nodes(nodes).map_err(|err| format!("failed to construct wire schema: {err}"))
}

fn push_unique(nodes: &mut Vec<SchemaNode>, node: SchemaNode) -> u32 {
    if let Some(pos) = nodes.iter().position(|existing| existing == &node) {
        return u32::try_from(pos).unwrap_or(u32::MAX);
    }
    let idx = u32::try_from(nodes.len()).unwrap_or(u32::MAX);
    nodes.push(node);
    idx
}

#[allow(clippy::too_many_lines, reason = "exhaustive ADR-0003 schema node construction over IR Type")]
fn intern_schema_node(
    ty: &Type,
    structs: &[StructDef],
    enums: &[EnumDef],
    nodes: &mut Vec<SchemaNode>,
) -> Result<u32, String> {
    let node = match ty {
        Type::Bool => SchemaNode::Boolean,
        Type::Char => SchemaNode::Integer(Integer::U32),
        Type::Int(int) => SchemaNode::Integer(match int {
            IntType::I8 => Integer::I8,
            IntType::U8 => Integer::U8,
            IntType::I16 => Integer::I16,
            IntType::U16 => Integer::U16,
            IntType::I32 => Integer::I32,
            IntType::U32 => Integer::U32,
            IntType::I64 => Integer::I64,
            IntType::U64 => Integer::U64,
        }),
        Type::Float(float) => SchemaNode::Float(match float {
            FloatType::F32 => Float::F32,
            FloatType::F64 => Float::F64,
        }),
        Type::Unit => SchemaNode::Tuple { elements: Vec::new() },
        Type::Tuple(elems) => {
            let mut elem_indices = Vec::with_capacity(elems.len());
            for elem in elems {
                elem_indices.push(intern_schema_node(elem, structs, enums, nodes)?);
            }
            SchemaNode::Tuple { elements: elem_indices }
        }
        Type::Option(inner) => {
            let child = intern_schema_node(inner, structs, enums, nodes)?;
            SchemaNode::Option(child)
        }
        Type::Result { ok, err } => {
            let ok_idx = intern_schema_node(ok, structs, enums, nodes)?;
            let err_idx = intern_schema_node(err, structs, enums, nodes)?;
            SchemaNode::Enum {
                name: Str::from_static("Result"),
                variants: vec![
                    VariantNode {
                        name: Str::from_static("Ok"),
                        selector: 0,
                        fields: FieldsNode::Unnamed(vec![ok_idx]),
                    },
                    VariantNode {
                        name: Str::from_static("Err"),
                        selector: 1,
                        fields: FieldsNode::Unnamed(vec![err_idx]),
                    },
                ],
            }
        }
        Type::Struct(id) => {
            let def = &structs[id.0];
            if let Some(existing) = &def.schema {
                return merge_schema_nodes(existing, nodes);
            }
            let mut field_nodes = Vec::with_capacity(def.fields.len());
            for field in &def.fields {
                let shape = intern_schema_node(&field.ty, structs, enums, nodes)?;
                field_nodes.push(FieldNode { name: Str::copy_str(&field.name), shape });
            }
            SchemaNode::Struct { name: Str::copy_str(&def.name), fields: field_nodes }
        }
        Type::Enum(id) => {
            let def = &enums[id.0];
            if let Some(existing) = &def.schema {
                return merge_schema_nodes(existing, nodes);
            }
            let mut variant_nodes = Vec::with_capacity(def.variants.len());
            for variant in &def.variants {
                let fields = if variant.is_named {
                    let mut named = Vec::with_capacity(variant.fields.len());
                    for field in &variant.fields {
                        let shape = intern_schema_node(&field.ty, structs, enums, nodes)?;
                        named.push(FieldNode { name: Str::copy_str(&field.name), shape });
                    }
                    FieldsNode::Named(named)
                } else {
                    let mut unnamed = Vec::with_capacity(variant.fields.len());
                    for field in &variant.fields {
                        unnamed.push(intern_schema_node(&field.ty, structs, enums, nodes)?);
                    }
                    FieldsNode::Unnamed(unnamed)
                };
                variant_nodes.push(VariantNode {
                    name: Str::copy_str(&variant.name),
                    selector: variant.selector,
                    fields,
                });
            }
            SchemaNode::Enum { name: Str::copy_str(&def.name), variants: variant_nodes }
        }
        Type::Time => {
            let nanos = push_unique(nodes, SchemaNode::Integer(Integer::U64));
            SchemaNode::Struct {
                name: Str::from_static("Time"),
                fields: vec![FieldNode { name: Str::from_static("nanos"), shape: nanos }],
            }
        }
        Type::WallTime => {
            let millis = push_unique(nodes, SchemaNode::Integer(Integer::U64));
            SchemaNode::Struct {
                name: Str::from_static("WallTime"),
                fields: vec![FieldNode { name: Str::from_static("millis"), shape: millis }],
            }
        }
        Type::ActorRef => {
            let u64_idx = push_unique(nodes, SchemaNode::Integer(Integer::U64));
            let id_idx = push_unique(
                nodes,
                SchemaNode::Struct {
                    name: Str::from_static("ActorId"),
                    fields: vec![FieldNode { name: Str::from_static("0"), shape: u64_idx }],
                },
            );
            let seat_idx = push_unique(
                nodes,
                SchemaNode::Struct {
                    name: Str::from_static("SeatNumber"),
                    fields: vec![FieldNode { name: Str::from_static("0"), shape: u64_idx }],
                },
            );
            SchemaNode::Struct {
                name: Str::from_static("Seated"),
                fields: vec![
                    FieldNode { name: Str::from_static("id"), shape: id_idx },
                    FieldNode { name: Str::from_static("seat"), shape: seat_idx },
                ],
            }
        }
        Type::Held(_) => {
            let u64_idx = push_unique(nodes, SchemaNode::Integer(Integer::U64));
            let time_idx = push_unique(
                nodes,
                SchemaNode::Struct {
                    name: Str::from_static("Time"),
                    fields: vec![FieldNode { name: Str::from_static("nanos"), shape: u64_idx }],
                },
            );
            let due_idx = push_unique(
                nodes,
                SchemaNode::Enum {
                    name: Str::from_static("Due"),
                    variants: vec![
                        VariantNode {
                            name: Str::from_static("Never"),
                            selector: 0,
                            fields: FieldsNode::Unnamed(Vec::new()),
                        },
                        VariantNode {
                            name: Str::from_static("Before"),
                            selector: 1,
                            fields: FieldsNode::Unnamed(vec![time_idx]),
                        },
                    ],
                },
            );
            SchemaNode::Struct {
                name: Str::from_static("Held"),
                fields: vec![
                    FieldNode { name: Str::from_static("holder"), shape: u64_idx },
                    FieldNode { name: Str::from_static("holder_seat"), shape: u64_idx },
                    FieldNode { name: Str::from_static("asker"), shape: u64_idx },
                    FieldNode { name: Str::from_static("asker_seat"), shape: u64_idx },
                    FieldNode { name: Str::from_static("request"), shape: u64_idx },
                    FieldNode { name: Str::from_static("due"), shape: due_idx },
                ],
            }
        }
        other => return Err(format!("type `{other:?}` cannot be serialized as ADR-0002 wire data")),
    };
    Ok(push_unique(nodes, node))
}

fn merge_schema_nodes(src: &SchemaNodes, dst: &mut Vec<SchemaNode>) -> Result<u32, String> {
    let count = src.count();
    let mut remap = Vec::with_capacity(count as usize);
    for idx in 0..count {
        let Some(node) = src.node(idx) else {
            return Err(format!("invalid schema node index {idx}"));
        };
        let mapped = remap_node(node, &remap);
        remap.push(push_unique(dst, mapped));
    }
    remap.last().copied().ok_or_else(|| String::from("empty schema nodes"))
}

fn remap_node(node: &SchemaNode, remap: &[u32]) -> SchemaNode {
    match node {
        SchemaNode::Boolean => SchemaNode::Boolean,
        SchemaNode::Integer(int) => SchemaNode::Integer(*int),
        SchemaNode::Float(float) => SchemaNode::Float(*float),
        SchemaNode::String => SchemaNode::String,
        SchemaNode::Bytes => SchemaNode::Bytes,
        SchemaNode::Json => SchemaNode::Json,
        SchemaNode::Option(child) => SchemaNode::Option(remap[*child as usize]),
        SchemaNode::Sequence(child) => SchemaNode::Sequence(remap[*child as usize]),
        SchemaNode::Set(child) => SchemaNode::Set(remap[*child as usize]),
        SchemaNode::Array { element, length } => {
            SchemaNode::Array { element: remap[*element as usize], length: *length }
        }
        SchemaNode::Map { key, value } => SchemaNode::Map { key: remap[*key as usize], value: remap[*value as usize] },
        SchemaNode::Struct { name, fields } => SchemaNode::Struct {
            name: name.clone(),
            fields: fields
                .iter()
                .map(|field| FieldNode { name: field.name.clone(), shape: remap[field.shape as usize] })
                .collect(),
        },
        SchemaNode::Tuple { elements } => {
            SchemaNode::Tuple { elements: elements.iter().map(|elem| remap[*elem as usize]).collect() }
        }
        SchemaNode::Enum { name, variants } => SchemaNode::Enum {
            name: name.clone(),
            variants: variants
                .iter()
                .map(|variant| VariantNode {
                    name: variant.name.clone(),
                    selector: variant.selector,
                    fields: match &variant.fields {
                        FieldsNode::Named(named) => FieldsNode::Named(
                            named
                                .iter()
                                .map(|field| FieldNode { name: field.name.clone(), shape: remap[field.shape as usize] })
                                .collect(),
                        ),
                        FieldsNode::Unnamed(elems) => {
                            FieldsNode::Unnamed(elems.iter().map(|elem| remap[*elem as usize]).collect())
                        }
                    },
                })
                .collect(),
        },
        SchemaNode::Reference { written, protocol } => {
            SchemaNode::Reference { written: remap[*written as usize], protocol: protocol.clone() }
        }
    }
}
