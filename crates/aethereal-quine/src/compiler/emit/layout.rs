//! Linear-memory load/store/copy and ADR-0002 wire codec emitters for Quine (ADR-0066).
//!
//! Every match over [`Type`] here is exhaustive with zero wildcard catch-alls.

use crate::check::types::{
    answered_payload_offset, enum_layout, option_payload_offset, result_payload_offset, struct_layout, tuple_layout,
};
use crate::ir::{EnumDef, FloatType, IntType, StructDef, Type};
use crate::splice::RuntimeExports;
use wasm_encoder::{BlockType, Instruction as Ins, MemArg};

/// Helper trait for allocating typed scratch WASM locals during code emission.
pub trait ScratchLocals {
    fn alloc_i32(&mut self) -> u32;
    fn alloc_i64(&mut self) -> u32;
}

/// Computes an exact upper bound on ADR-0002 wire byte length for any Slice 1 plain [`Type`].
#[must_use]
pub fn wire_max_bytes(ty: &Type, structs: &[StructDef], enums: &[EnumDef]) -> u32 {
    match ty {
        Type::Unit
        | Type::Never
        | Type::TurnCtx
        | Type::BeginningCtx
        | Type::EndingCtx
        | Type::Portable(_)
        | Type::Fault
        | Type::TakeOverError
        | Type::StaticStr
        | Type::Ref { .. } => 0,
        Type::Bool => 1,
        Type::Char | Type::Level | Type::Upgrade | Type::Why => 4,
        Type::Int(int) => int.bytes(),
        Type::Float(float) => float.bytes(),
        Type::Time | Type::WallTime => 8,
        Type::ActorRef => 16,
        Type::Held(_) => 52,
        Type::Ended => 20,
        Type::Struct(id) => structs[id.0].fields.iter().map(|f| wire_max_bytes(&f.ty, structs, enums)).sum(),
        Type::Tuple(elems) => elems.iter().map(|e| wire_max_bytes(e, structs, enums)).sum(),
        Type::Option(inner) => 1 + wire_max_bytes(inner, structs, enums),
        Type::Result { ok, err } => 4 + wire_max_bytes(ok, structs, enums).max(wire_max_bytes(err, structs, enums)),
        Type::Answered(inner) => 4 + wire_max_bytes(inner, structs, enums),
        Type::Enum(id) => {
            let max_variant = enums[id.0]
                .variants
                .iter()
                .map(|v| v.fields.iter().map(|f| wire_max_bytes(&f.ty, structs, enums)).sum::<u32>())
                .max()
                .unwrap_or(0);
            4 + max_variant
        }
    }
}

/// Emits a `MemArg` at byte offset `offset` with natural alignment log2 `align`.
#[must_use]
pub const fn mem_arg(offset: u32, align: u32) -> MemArg {
    MemArg { offset: offset as u64, align, memory_index: 0 }
}

/// Loads a scalar [`Type`] from address on top of stack + `offset`, pushing its canonical WASM scalar.
pub fn emit_load_scalar(ins: &mut Vec<Ins<'static>>, ty: &Type, offset: u32) {
    match ty {
        Type::Bool | Type::Int(IntType::U8) => ins.push(Ins::I32Load8U(mem_arg(offset, 0))),
        Type::Int(IntType::I8) => ins.push(Ins::I32Load8S(mem_arg(offset, 0))),
        Type::Int(IntType::U16) => ins.push(Ins::I32Load16U(mem_arg(offset, 1))),
        Type::Int(IntType::I16) => ins.push(Ins::I32Load16S(mem_arg(offset, 1))),
        Type::Char
        | Type::Int(IntType::I32 | IntType::U32)
        | Type::Level
        | Type::Upgrade
        | Type::Why
        | Type::Ref { .. } => ins.push(Ins::I32Load(mem_arg(offset, 2))),
        Type::Int(IntType::I64 | IntType::U64) | Type::Time | Type::WallTime => {
            ins.push(Ins::I64Load(mem_arg(offset, 3)));
        }
        Type::Float(FloatType::F32) => ins.push(Ins::F32Load(mem_arg(offset, 2))),
        Type::Float(FloatType::F64) => ins.push(Ins::F64Load(mem_arg(offset, 3))),
        Type::Unit | Type::Never | Type::TurnCtx | Type::BeginningCtx | Type::EndingCtx | Type::Portable(_) => {
            ins.push(Ins::Drop);
        }
        Type::Struct(_)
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
        | Type::StaticStr => {
            ins.push(Ins::Unreachable);
        }
    }
}

/// Stores a scalar [`Type`] given `[addr, value]` on the WASM stack at `addr + offset`.
pub fn emit_store_scalar(ins: &mut Vec<Ins<'static>>, ty: &Type, offset: u32) {
    match ty {
        Type::Bool | Type::Int(IntType::I8 | IntType::U8) => ins.push(Ins::I32Store8(mem_arg(offset, 0))),
        Type::Int(IntType::I16 | IntType::U16) => ins.push(Ins::I32Store16(mem_arg(offset, 1))),
        Type::Char
        | Type::Int(IntType::I32 | IntType::U32)
        | Type::Level
        | Type::Upgrade
        | Type::Why
        | Type::Ref { .. } => ins.push(Ins::I32Store(mem_arg(offset, 2))),
        Type::Int(IntType::I64 | IntType::U64) | Type::Time | Type::WallTime => {
            ins.push(Ins::I64Store(mem_arg(offset, 3)));
        }
        Type::Float(FloatType::F32) => ins.push(Ins::F32Store(mem_arg(offset, 2))),
        Type::Float(FloatType::F64) => ins.push(Ins::F64Store(mem_arg(offset, 3))),
        Type::Unit | Type::Never | Type::TurnCtx | Type::BeginningCtx | Type::EndingCtx | Type::Portable(_) => {
            ins.push(Ins::Drop);
        }
        Type::Struct(_)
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
        | Type::StaticStr => {
            ins.push(Ins::Unreachable);
        }
    }
}

/// Encodes an in-memory value of `ty` at `src_ptr + base_offset` into ADR-0002 wire bytes starting at `dst_cursor`,
/// advancing `dst_cursor` by the exact number of bytes written.
#[allow(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "exhaustive recursive ADR-0002 wire encoder passing immutable type tables and cursor local"
)]
pub fn emit_wire_encode_to_buf<S: ScratchLocals>(
    ins: &mut Vec<Ins<'static>>,
    scratch: &mut S,
    ty: &Type,
    src_ptr: u32,
    base_offset: u32,
    dst_cursor: u32,
    structs: &[StructDef],
    enums: &[EnumDef],
) {
    match ty {
        Type::Unit | Type::Never | Type::TurnCtx | Type::BeginningCtx | Type::EndingCtx | Type::Portable(_) => {}
        Type::Bool | Type::Int(IntType::I8 | IntType::U8) => {
            ins.push(Ins::LocalGet(dst_cursor));
            ins.push(Ins::LocalGet(src_ptr));
            ins.push(Ins::I32Load8U(mem_arg(base_offset, 0)));
            ins.push(Ins::I32Store8(mem_arg(0, 0)));
            advance_local(ins, dst_cursor, 1);
        }
        Type::Int(IntType::I16 | IntType::U16) => {
            ins.push(Ins::LocalGet(dst_cursor));
            ins.push(Ins::LocalGet(src_ptr));
            ins.push(Ins::I32Load16U(mem_arg(base_offset, 1)));
            ins.push(Ins::I32Store16(mem_arg(0, 0)));
            advance_local(ins, dst_cursor, 2);
        }
        Type::Char | Type::Int(IntType::I32 | IntType::U32) | Type::Level | Type::Upgrade | Type::Why => {
            ins.push(Ins::LocalGet(dst_cursor));
            ins.push(Ins::LocalGet(src_ptr));
            ins.push(Ins::I32Load(mem_arg(base_offset, 2)));
            ins.push(Ins::I32Store(mem_arg(0, 0)));
            advance_local(ins, dst_cursor, 4);
        }
        Type::Int(IntType::I64 | IntType::U64) | Type::Time | Type::WallTime => {
            ins.push(Ins::LocalGet(dst_cursor));
            ins.push(Ins::LocalGet(src_ptr));
            ins.push(Ins::I64Load(mem_arg(base_offset, 3)));
            ins.push(Ins::I64Store(mem_arg(0, 0)));
            advance_local(ins, dst_cursor, 8);
        }
        Type::Float(FloatType::F32) => {
            ins.push(Ins::LocalGet(dst_cursor));
            ins.push(Ins::LocalGet(src_ptr));
            ins.push(Ins::F32Load(mem_arg(base_offset, 2)));
            ins.push(Ins::F32Store(mem_arg(0, 0)));
            advance_local(ins, dst_cursor, 4);
        }
        Type::Float(FloatType::F64) => {
            ins.push(Ins::LocalGet(dst_cursor));
            ins.push(Ins::LocalGet(src_ptr));
            ins.push(Ins::F64Load(mem_arg(base_offset, 3)));
            ins.push(Ins::F64Store(mem_arg(0, 0)));
            advance_local(ins, dst_cursor, 8);
        }
        Type::ActorRef => {
            ins.push(Ins::LocalGet(dst_cursor));
            ins.push(Ins::LocalGet(src_ptr));
            ins.push(Ins::I32Const(base_offset.cast_signed()));
            ins.push(Ins::I32Add);
            ins.push(Ins::I32Const(16));
            ins.push(Ins::MemoryCopy { src_mem: 0, dst_mem: 0 });
            advance_local(ins, dst_cursor, 16);
        }
        Type::Held(_) => {
            ins.push(Ins::LocalGet(dst_cursor));
            ins.push(Ins::LocalGet(src_ptr));
            ins.push(Ins::I32Const(base_offset.cast_signed()));
            ins.push(Ins::I32Add);
            ins.push(Ins::I32Const(40));
            ins.push(Ins::MemoryCopy { src_mem: 0, dst_mem: 0 });
            advance_local(ins, dst_cursor, 40);
            // Encode `Due::Never` (selector 0u32) to match `aethereal_actor::Held<A>::encode`.
            ins.push(Ins::LocalGet(dst_cursor));
            ins.push(Ins::I32Const(0));
            ins.push(Ins::I32Store(mem_arg(0, 0)));
            advance_local(ins, dst_cursor, 4);
        }
        Type::Struct(id) => {
            let layout = struct_layout(*id, structs, enums);
            for (field, &offset) in structs[id.0].fields.iter().zip(&layout.field_offsets) {
                emit_wire_encode_to_buf(
                    ins,
                    scratch,
                    &field.ty,
                    src_ptr,
                    base_offset + offset,
                    dst_cursor,
                    structs,
                    enums,
                );
            }
        }
        Type::Tuple(elems) => {
            let layout = tuple_layout(elems, structs, enums);
            for (elem, &offset) in elems.iter().zip(&layout.field_offsets) {
                emit_wire_encode_to_buf(ins, scratch, elem, src_ptr, base_offset + offset, dst_cursor, structs, enums);
            }
        }
        Type::Option(inner) => {
            let tag_local = scratch.alloc_i32();
            ins.push(Ins::LocalGet(src_ptr));
            ins.push(Ins::I32Load8U(mem_arg(base_offset, 0)));
            ins.push(Ins::LocalTee(tag_local));
            ins.push(Ins::LocalGet(dst_cursor));
            ins.push(Ins::LocalGet(tag_local));
            ins.push(Ins::I32Store8(mem_arg(0, 0)));
            advance_local(ins, dst_cursor, 1);
            ins.push(Ins::If(BlockType::Empty));
            let payload_off = option_payload_offset(inner, structs, enums);
            emit_wire_encode_to_buf(
                ins,
                scratch,
                inner,
                src_ptr,
                base_offset + payload_off,
                dst_cursor,
                structs,
                enums,
            );
            ins.push(Ins::End);
        }
        Type::Result { ok, err } => {
            let tag_local = scratch.alloc_i32();
            let payload_off = result_payload_offset(ok, err, structs, enums);
            ins.push(Ins::LocalGet(src_ptr));
            ins.push(Ins::I32Load(mem_arg(base_offset, 2)));
            ins.push(Ins::LocalSet(tag_local));
            ins.push(Ins::LocalGet(dst_cursor));
            ins.push(Ins::LocalGet(tag_local));
            ins.push(Ins::I32Store(mem_arg(0, 0)));
            advance_local(ins, dst_cursor, 4);
            ins.push(Ins::LocalGet(tag_local));
            ins.push(Ins::I32Eqz);
            ins.push(Ins::If(BlockType::Empty));
            emit_wire_encode_to_buf(ins, scratch, ok, src_ptr, base_offset + payload_off, dst_cursor, structs, enums);
            ins.push(Ins::Else);
            emit_wire_encode_to_buf(ins, scratch, err, src_ptr, base_offset + payload_off, dst_cursor, structs, enums);
            ins.push(Ins::End);
        }
        Type::Enum(id) => {
            let def = &enums[id.0];
            let layout = enum_layout(*id, structs, enums);
            let tag_local = scratch.alloc_i32();
            ins.push(Ins::LocalGet(src_ptr));
            ins.push(Ins::I32Load(mem_arg(base_offset, 2)));
            ins.push(Ins::LocalSet(tag_local));
            for (vidx, (variant, field_offsets)) in def.variants.iter().zip(&layout.variant_field_offsets).enumerate() {
                ins.push(Ins::LocalGet(tag_local));
                ins.push(Ins::I32Const(i32::try_from(vidx).unwrap_or(0)));
                ins.push(Ins::I32Eq);
                ins.push(Ins::If(BlockType::Empty));
                ins.push(Ins::LocalGet(dst_cursor));
                ins.push(Ins::I32Const(variant.selector.cast_signed()));
                ins.push(Ins::I32Store(mem_arg(0, 0)));
                advance_local(ins, dst_cursor, 4);
                for (field, &foff) in variant.fields.iter().zip(field_offsets) {
                    emit_wire_encode_to_buf(
                        ins,
                        scratch,
                        &field.ty,
                        src_ptr,
                        base_offset + foff,
                        dst_cursor,
                        structs,
                        enums,
                    );
                }
                ins.push(Ins::End);
            }
        }
        Type::Answered(_) | Type::Ended | Type::Fault | Type::TakeOverError | Type::StaticStr | Type::Ref { .. } => {
            ins.push(Ins::Unreachable);
        }
    }
}

/// Decodes ADR-0002 wire bytes from `[cur_ptr..end_ptr)` into in-memory layout at `dst_ptr + base_offset`, advancing
/// `cur_ptr`. Branches to `fail_depth` (relative block depth) if input is truncated or contains an invalid marker /
/// selector / char.
#[allow(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "exhaustive recursive ADR-0002 wire decoder carrying cursor, end, and fail branch depth"
)]
pub fn emit_wire_decode_from_slice<S: ScratchLocals>(
    ins: &mut Vec<Ins<'static>>,
    scratch: &mut S,
    ty: &Type,
    dst_ptr: u32,
    base_offset: u32,
    cur_ptr: u32,
    end_ptr: u32,
    structs: &[StructDef],
    enums: &[EnumDef],
    fail_depth: u32,
) {
    match ty {
        Type::Unit | Type::Never | Type::TurnCtx | Type::BeginningCtx | Type::EndingCtx | Type::Portable(_) => {}
        Type::Bool => {
            emit_check_remaining(ins, cur_ptr, end_ptr, 1, fail_depth);
            let byte = scratch.alloc_i32();
            ins.push(Ins::LocalGet(cur_ptr));
            ins.push(Ins::I32Load8U(mem_arg(0, 0)));
            ins.push(Ins::LocalTee(byte));
            ins.push(Ins::I32Const(1));
            ins.push(Ins::I32GtU);
            ins.push(Ins::BrIf(fail_depth));
            ins.push(Ins::LocalGet(dst_ptr));
            ins.push(Ins::LocalGet(byte));
            ins.push(Ins::I32Store8(mem_arg(base_offset, 0)));
            advance_local(ins, cur_ptr, 1);
        }
        Type::Int(IntType::I8 | IntType::U8) => {
            emit_check_remaining(ins, cur_ptr, end_ptr, 1, fail_depth);
            ins.push(Ins::LocalGet(dst_ptr));
            ins.push(Ins::LocalGet(cur_ptr));
            ins.push(Ins::I32Load8U(mem_arg(0, 0)));
            ins.push(Ins::I32Store8(mem_arg(base_offset, 0)));
            advance_local(ins, cur_ptr, 1);
        }
        Type::Int(IntType::I16 | IntType::U16) => {
            emit_check_remaining(ins, cur_ptr, end_ptr, 2, fail_depth);
            ins.push(Ins::LocalGet(dst_ptr));
            ins.push(Ins::LocalGet(cur_ptr));
            ins.push(Ins::I32Load16U(mem_arg(0, 0)));
            ins.push(Ins::I32Store16(mem_arg(base_offset, 1)));
            advance_local(ins, cur_ptr, 2);
        }
        Type::Char => {
            emit_check_remaining(ins, cur_ptr, end_ptr, 4, fail_depth);
            let val = scratch.alloc_i32();
            ins.push(Ins::LocalGet(cur_ptr));
            ins.push(Ins::I32Load(mem_arg(0, 0)));
            ins.push(Ins::LocalTee(val));
            ins.push(Ins::I32Const(0x10_FFFF));
            ins.push(Ins::I32GtU);
            ins.push(Ins::BrIf(fail_depth));
            ins.push(Ins::LocalGet(val));
            ins.push(Ins::I32Const(0xD800));
            ins.push(Ins::I32GeU);
            ins.push(Ins::LocalGet(val));
            ins.push(Ins::I32Const(0xDFFF));
            ins.push(Ins::I32LeU);
            ins.push(Ins::I32And);
            ins.push(Ins::BrIf(fail_depth));
            ins.push(Ins::LocalGet(dst_ptr));
            ins.push(Ins::LocalGet(val));
            ins.push(Ins::I32Store(mem_arg(base_offset, 2)));
            advance_local(ins, cur_ptr, 4);
        }
        Type::Int(IntType::I32 | IntType::U32) | Type::Level | Type::Upgrade | Type::Why => {
            emit_check_remaining(ins, cur_ptr, end_ptr, 4, fail_depth);
            ins.push(Ins::LocalGet(dst_ptr));
            ins.push(Ins::LocalGet(cur_ptr));
            ins.push(Ins::I32Load(mem_arg(0, 0)));
            ins.push(Ins::I32Store(mem_arg(base_offset, 2)));
            advance_local(ins, cur_ptr, 4);
        }
        Type::Int(IntType::I64 | IntType::U64) | Type::Time | Type::WallTime => {
            emit_check_remaining(ins, cur_ptr, end_ptr, 8, fail_depth);
            ins.push(Ins::LocalGet(dst_ptr));
            ins.push(Ins::LocalGet(cur_ptr));
            ins.push(Ins::I64Load(mem_arg(0, 0)));
            ins.push(Ins::I64Store(mem_arg(base_offset, 3)));
            advance_local(ins, cur_ptr, 8);
        }
        Type::Float(FloatType::F32) => {
            emit_check_remaining(ins, cur_ptr, end_ptr, 4, fail_depth);
            ins.push(Ins::LocalGet(dst_ptr));
            ins.push(Ins::LocalGet(cur_ptr));
            ins.push(Ins::F32Load(mem_arg(0, 0)));
            ins.push(Ins::F32Store(mem_arg(base_offset, 2)));
            advance_local(ins, cur_ptr, 4);
        }
        Type::Float(FloatType::F64) => {
            emit_check_remaining(ins, cur_ptr, end_ptr, 8, fail_depth);
            ins.push(Ins::LocalGet(dst_ptr));
            ins.push(Ins::LocalGet(cur_ptr));
            ins.push(Ins::F64Load(mem_arg(0, 0)));
            ins.push(Ins::F64Store(mem_arg(base_offset, 3)));
            advance_local(ins, cur_ptr, 8);
        }
        Type::ActorRef => {
            emit_check_remaining(ins, cur_ptr, end_ptr, 16, fail_depth);
            ins.push(Ins::LocalGet(dst_ptr));
            ins.push(Ins::I32Const(base_offset.cast_signed()));
            ins.push(Ins::I32Add);
            ins.push(Ins::LocalGet(cur_ptr));
            ins.push(Ins::I32Const(16));
            ins.push(Ins::MemoryCopy { src_mem: 0, dst_mem: 0 });
            advance_local(ins, cur_ptr, 16);
        }
        Type::Held(_) => {
            emit_check_remaining(ins, cur_ptr, end_ptr, 44, fail_depth);
            ins.push(Ins::LocalGet(dst_ptr));
            ins.push(Ins::I32Const(base_offset.cast_signed()));
            ins.push(Ins::I32Add);
            ins.push(Ins::LocalGet(cur_ptr));
            ins.push(Ins::I32Const(40));
            ins.push(Ins::MemoryCopy { src_mem: 0, dst_mem: 0 });
            advance_local(ins, cur_ptr, 40);
            // Decode `Due` enum (`0` = `Never`, `1` = `Before(Time)`).
            let due_sel = scratch.alloc_i32();
            ins.push(Ins::LocalGet(cur_ptr));
            ins.push(Ins::I32Load(mem_arg(0, 0)));
            ins.push(Ins::LocalSet(due_sel));
            advance_local(ins, cur_ptr, 4);
            ins.push(Ins::LocalGet(due_sel));
            ins.push(Ins::I32Eqz);
            ins.push(Ins::If(BlockType::Empty));
            ins.push(Ins::Else);
            ins.push(Ins::LocalGet(due_sel));
            ins.push(Ins::I32Const(1));
            ins.push(Ins::I32Eq);
            ins.push(Ins::If(BlockType::Empty));
            emit_check_remaining(ins, cur_ptr, end_ptr, 8, fail_depth + 2);
            advance_local(ins, cur_ptr, 8);
            ins.push(Ins::Else);
            ins.push(Ins::Br(fail_depth + 2));
            ins.push(Ins::End);
            ins.push(Ins::End);
        }
        Type::Ended => {
            emit_check_remaining(ins, cur_ptr, end_ptr, 20, fail_depth);
            ins.push(Ins::LocalGet(dst_ptr));
            ins.push(Ins::I32Const(base_offset.cast_signed()));
            ins.push(Ins::I32Add);
            ins.push(Ins::LocalGet(cur_ptr));
            ins.push(Ins::I32Const(20));
            ins.push(Ins::MemoryCopy { src_mem: 0, dst_mem: 0 });
            advance_local(ins, cur_ptr, 20);
        }
        Type::Struct(id) => {
            let layout = struct_layout(*id, structs, enums);
            for (field, &offset) in structs[id.0].fields.iter().zip(&layout.field_offsets) {
                emit_wire_decode_from_slice(
                    ins,
                    scratch,
                    &field.ty,
                    dst_ptr,
                    base_offset + offset,
                    cur_ptr,
                    end_ptr,
                    structs,
                    enums,
                    fail_depth,
                );
            }
        }
        Type::Tuple(elems) => {
            let layout = tuple_layout(elems, structs, enums);
            for (elem, &offset) in elems.iter().zip(&layout.field_offsets) {
                emit_wire_decode_from_slice(
                    ins,
                    scratch,
                    elem,
                    dst_ptr,
                    base_offset + offset,
                    cur_ptr,
                    end_ptr,
                    structs,
                    enums,
                    fail_depth,
                );
            }
        }
        Type::Option(inner) => {
            emit_check_remaining(ins, cur_ptr, end_ptr, 1, fail_depth);
            let tag = scratch.alloc_i32();
            ins.push(Ins::LocalGet(cur_ptr));
            ins.push(Ins::I32Load8U(mem_arg(0, 0)));
            ins.push(Ins::LocalTee(tag));
            ins.push(Ins::I32Const(1));
            ins.push(Ins::I32GtU);
            ins.push(Ins::BrIf(fail_depth));
            advance_local(ins, cur_ptr, 1);
            ins.push(Ins::LocalGet(dst_ptr));
            ins.push(Ins::LocalGet(tag));
            ins.push(Ins::I32Store8(mem_arg(base_offset, 0)));
            ins.push(Ins::LocalGet(tag));
            ins.push(Ins::If(BlockType::Empty));
            let payload_off = option_payload_offset(inner, structs, enums);
            emit_wire_decode_from_slice(
                ins,
                scratch,
                inner,
                dst_ptr,
                base_offset + payload_off,
                cur_ptr,
                end_ptr,
                structs,
                enums,
                fail_depth + 1,
            );
            ins.push(Ins::End);
        }
        Type::Result { ok, err } => {
            emit_check_remaining(ins, cur_ptr, end_ptr, 4, fail_depth);
            let tag = scratch.alloc_i32();
            let payload_off = result_payload_offset(ok, err, structs, enums);
            ins.push(Ins::LocalGet(cur_ptr));
            ins.push(Ins::I32Load(mem_arg(0, 0)));
            ins.push(Ins::LocalTee(tag));
            ins.push(Ins::I32Const(1));
            ins.push(Ins::I32GtU);
            ins.push(Ins::BrIf(fail_depth));
            advance_local(ins, cur_ptr, 4);
            ins.push(Ins::LocalGet(dst_ptr));
            ins.push(Ins::LocalGet(tag));
            ins.push(Ins::I32Store(mem_arg(base_offset, 2)));
            ins.push(Ins::LocalGet(tag));
            ins.push(Ins::I32Eqz);
            ins.push(Ins::If(BlockType::Empty));
            emit_wire_decode_from_slice(
                ins,
                scratch,
                ok,
                dst_ptr,
                base_offset + payload_off,
                cur_ptr,
                end_ptr,
                structs,
                enums,
                fail_depth + 1,
            );
            ins.push(Ins::Else);
            emit_wire_decode_from_slice(
                ins,
                scratch,
                err,
                dst_ptr,
                base_offset + payload_off,
                cur_ptr,
                end_ptr,
                structs,
                enums,
                fail_depth + 1,
            );
            ins.push(Ins::End);
        }
        Type::Answered(inner) => {
            let payload_off = answered_payload_offset(inner, structs, enums);
            emit_wire_decode_from_slice(
                ins,
                scratch,
                inner,
                dst_ptr,
                base_offset + payload_off,
                cur_ptr,
                end_ptr,
                structs,
                enums,
                fail_depth,
            );
        }
        Type::Enum(id) => {
            emit_check_remaining(ins, cur_ptr, end_ptr, 4, fail_depth);
            let sel = scratch.alloc_i32();
            let matched = scratch.alloc_i32();
            let def = &enums[id.0];
            let layout = enum_layout(*id, structs, enums);
            ins.push(Ins::LocalGet(cur_ptr));
            ins.push(Ins::I32Load(mem_arg(0, 0)));
            ins.push(Ins::LocalSet(sel));
            advance_local(ins, cur_ptr, 4);
            ins.push(Ins::I32Const(0));
            ins.push(Ins::LocalSet(matched));
            for (vidx, (variant, field_offsets)) in def.variants.iter().zip(&layout.variant_field_offsets).enumerate() {
                ins.push(Ins::LocalGet(sel));
                ins.push(Ins::I32Const(variant.selector.cast_signed()));
                ins.push(Ins::I32Eq);
                ins.push(Ins::If(BlockType::Empty));
                ins.push(Ins::I32Const(1));
                ins.push(Ins::LocalSet(matched));
                ins.push(Ins::LocalGet(dst_ptr));
                ins.push(Ins::I32Const(i32::try_from(vidx).unwrap_or(0)));
                ins.push(Ins::I32Store(mem_arg(base_offset, 2)));
                for (field, &foff) in variant.fields.iter().zip(field_offsets) {
                    emit_wire_decode_from_slice(
                        ins,
                        scratch,
                        &field.ty,
                        dst_ptr,
                        base_offset + foff,
                        cur_ptr,
                        end_ptr,
                        structs,
                        enums,
                        fail_depth + 1,
                    );
                }
                ins.push(Ins::End);
            }
            ins.push(Ins::LocalGet(matched));
            ins.push(Ins::I32Eqz);
            ins.push(Ins::BrIf(fail_depth));
        }
        Type::Fault | Type::TakeOverError | Type::StaticStr | Type::Ref { .. } => {
            ins.push(Ins::Unreachable);
        }
    }
}

/// Emits code that reads all remaining bytes from `reader_handle` into a temporary heap buffer via
/// `quine_rt_reader_remaining` + `quine_rt_reader_read_bytes`, decodes `ty` into `dst_ptr`, checks zero trailing bytes,
/// and frees the temporary buffer. Branches to `fail_depth` on any decode error.
#[allow(clippy::too_many_arguments, reason = "bridges active Within reader into slice wire decoder")]
pub fn emit_wire_decode_from_reader<S: ScratchLocals>(
    ins: &mut Vec<Ins<'static>>,
    scratch: &mut S,
    rt: RuntimeExports,
    ty: &Type,
    dst_ptr: u32,
    reader_handle: u32,
    structs: &[StructDef],
    enums: &[EnumDef],
    fail_depth: u32,
) {
    let len = scratch.alloc_i32();
    let buf = scratch.alloc_i32();
    let cur = scratch.alloc_i32();
    let end = scratch.alloc_i32();
    let failed = scratch.alloc_i32();

    ins.push(Ins::LocalGet(reader_handle));
    ins.push(Ins::Call(rt.reader_remaining));
    ins.push(Ins::LocalSet(len));

    ins.push(Ins::LocalGet(len));
    ins.push(Ins::If(BlockType::Empty));
    ins.push(Ins::LocalGet(len));
    ins.push(Ins::I32Const(1));
    ins.push(Ins::Call(rt.alloc));
    ins.push(Ins::LocalTee(buf));
    ins.push(Ins::I32Eqz);
    ins.push(Ins::BrIf(fail_depth + 1));
    ins.push(Ins::LocalGet(reader_handle));
    ins.push(Ins::LocalGet(buf));
    ins.push(Ins::LocalGet(len));
    ins.push(Ins::Call(rt.reader_read_bytes));
    ins.push(Ins::If(BlockType::Empty));
    ins.push(Ins::LocalGet(buf));
    ins.push(Ins::LocalGet(len));
    ins.push(Ins::I32Const(1));
    ins.push(Ins::Call(rt.dealloc));
    ins.push(Ins::Br(fail_depth + 2));
    ins.push(Ins::End);
    ins.push(Ins::Else);
    ins.push(Ins::I32Const(0));
    ins.push(Ins::LocalSet(buf));
    ins.push(Ins::End);

    ins.push(Ins::LocalGet(buf));
    ins.push(Ins::LocalSet(cur));
    ins.push(Ins::LocalGet(buf));
    ins.push(Ins::LocalGet(len));
    ins.push(Ins::I32Add);
    ins.push(Ins::LocalSet(end));
    ins.push(Ins::I32Const(1));
    ins.push(Ins::LocalSet(failed));

    ins.push(Ins::Block(BlockType::Empty));
    emit_wire_decode_from_slice(ins, scratch, ty, dst_ptr, 0, cur, end, structs, enums, 0);
    ins.push(Ins::LocalGet(cur));
    ins.push(Ins::LocalGet(end));
    ins.push(Ins::I32Ne);
    ins.push(Ins::BrIf(0));
    ins.push(Ins::I32Const(0));
    ins.push(Ins::LocalSet(failed));
    ins.push(Ins::End);

    ins.push(Ins::LocalGet(len));
    ins.push(Ins::If(BlockType::Empty));
    ins.push(Ins::LocalGet(buf));
    ins.push(Ins::LocalGet(len));
    ins.push(Ins::I32Const(1));
    ins.push(Ins::Call(rt.dealloc));
    ins.push(Ins::End);

    ins.push(Ins::LocalGet(failed));
    ins.push(Ins::BrIf(fail_depth));
}

/// Emits code that encodes `ty` from `src_ptr` into a heap buffer, writes it to `writer_handle` via
/// `quine_rt_writer_write_bytes`, and frees the temporary buffer.
#[allow(clippy::too_many_arguments, reason = "bridges active Within writer into buffer wire encoder")]
pub fn emit_wire_encode_to_writer<S: ScratchLocals>(
    ins: &mut Vec<Ins<'static>>,
    scratch: &mut S,
    rt: RuntimeExports,
    ty: &Type,
    src_ptr: u32,
    writer_handle: u32,
    structs: &[StructDef],
    enums: &[EnumDef],
) {
    let max_bytes = wire_max_bytes(ty, structs, enums);
    if max_bytes == 0 {
        return;
    }
    let buf = scratch.alloc_i32();
    let cur = scratch.alloc_i32();
    let written = scratch.alloc_i32();

    ins.push(Ins::I32Const(max_bytes.cast_signed()));
    ins.push(Ins::I32Const(1));
    ins.push(Ins::Call(rt.alloc));
    ins.push(Ins::LocalTee(buf));
    ins.push(Ins::LocalSet(cur));

    emit_wire_encode_to_buf(ins, scratch, ty, src_ptr, 0, cur, structs, enums);

    ins.push(Ins::LocalGet(cur));
    ins.push(Ins::LocalGet(buf));
    ins.push(Ins::I32Sub);
    ins.push(Ins::LocalSet(written));

    ins.push(Ins::LocalGet(writer_handle));
    ins.push(Ins::LocalGet(buf));
    ins.push(Ins::LocalGet(written));
    ins.push(Ins::Call(rt.writer_write_bytes));

    ins.push(Ins::LocalGet(buf));
    ins.push(Ins::I32Const(max_bytes.cast_signed()));
    ins.push(Ins::I32Const(1));
    ins.push(Ins::Call(rt.dealloc));
}

/// Ensures `end_ptr - cur_ptr >= needed`, otherwise branches to `fail_depth`.
fn emit_check_remaining(ins: &mut Vec<Ins<'static>>, cur_ptr: u32, end_ptr: u32, needed: u32, fail_depth: u32) {
    ins.push(Ins::LocalGet(end_ptr));
    ins.push(Ins::LocalGet(cur_ptr));
    ins.push(Ins::I32Sub);
    ins.push(Ins::I32Const(needed.cast_signed()));
    ins.push(Ins::I32LtU);
    ins.push(Ins::BrIf(fail_depth));
}

fn advance_local(ins: &mut Vec<Ins<'static>>, local: u32, delta: u32) {
    ins.push(Ins::LocalGet(local));
    ins.push(Ins::I32Const(delta.cast_signed()));
    ins.push(Ins::I32Add);
    ins.push(Ins::LocalSet(local));
}
