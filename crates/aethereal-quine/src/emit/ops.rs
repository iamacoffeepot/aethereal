//! Exhaustive integer and floating-point operator and inherent-method WASM emitters (ADR-0066 §4).
//!
//! All standard integer arithmetic emits explicit overflow, div-by-zero, `MIN / -1`, and shift-width traps
//! (`unreachable`) matching `rustc` with `overflow-checks = true`. Float methods whose Rust semantics differ from raw
//! WASM opcodes (`round`, `min`, `max`, `sin`, `cos`, `hypot`, `exp`, `log2`, `mul_add`) route through
//! `quine_runtime.wasm` (`std`).

use crate::emit::layout::ScratchLocals;
use crate::ir::{BinOp, FloatMethod, FloatType, IntMethod, IntType, Type, UnOp};
use crate::splice::RuntimeExports;
use wasm_encoder::{BlockType, Instruction as Ins, ValType};

#[allow(clippy::cast_possible_truncation, reason = "checked Quine integer bounds fit in i32 WASM immediates")]
const fn wasm_i32(value: i128) -> i32 {
    value as i32
}

#[allow(clippy::cast_possible_truncation, reason = "checked Quine integer bounds fit in i64 WASM immediates")]
const fn wasm_i64(value: i128) -> i64 {
    value as i64
}

#[allow(clippy::cast_precision_loss, reason = "narrow i8/u8/i16/u16 bounds fit exactly in f32")]
const fn wasm_f32_bound(value: i128) -> f32 {
    value as f32
}

#[allow(clippy::cast_precision_loss, reason = "narrow i8/u8/i16/u16 bounds fit exactly in f64")]
const fn wasm_f64_bound(value: i128) -> f64 {
    value as f64
}

/// Masks or sign-extends an `i32` WASM value to canonical `int_ty` representation.
pub fn emit_canonicalize_narrow(ins: &mut Vec<Ins<'static>>, int_ty: IntType) {
    match int_ty {
        IntType::I8 => ins.push(Ins::I32Extend8S),
        IntType::U8 => {
            ins.push(Ins::I32Const(0xFF));
            ins.push(Ins::I32And);
        }
        IntType::I16 => ins.push(Ins::I32Extend16S),
        IntType::U16 => {
            ins.push(Ins::I32Const(0xFFFF));
            ins.push(Ins::I32And);
        }
        IntType::I32 | IntType::U32 | IntType::I64 | IntType::U64 => {}
    }
}

/// Emits a unary operation (`Neg` or `Not`) with operand already on the WASM stack.
pub fn emit_unary<S: ScratchLocals>(ins: &mut Vec<Ins<'static>>, scratch: &mut S, op: UnOp, ty: &Type) {
    match (op, ty) {
        (UnOp::Not, Type::Bool) => {
            ins.push(Ins::I32Eqz);
        }
        (UnOp::Not, Type::Int(int_ty)) => match int_ty {
            IntType::I8 | IntType::U8 | IntType::I16 | IntType::U16 | IntType::I32 | IntType::U32 => {
                ins.push(Ins::I32Const(-1));
                ins.push(Ins::I32Xor);
                emit_canonicalize_narrow(ins, *int_ty);
            }
            IntType::I64 | IntType::U64 => {
                ins.push(Ins::I64Const(-1));
                ins.push(Ins::I64Xor);
            }
        },
        (UnOp::Neg, Type::Int(int_ty)) => {
            emit_checked_neg(ins, scratch, *int_ty);
        }
        (UnOp::Neg, Type::Float(FloatType::F32)) => ins.push(Ins::F32Neg),
        (UnOp::Neg, Type::Float(FloatType::F64)) => ins.push(Ins::F64Neg),
        (
            UnOp::Neg | UnOp::Not,
            Type::Unit
            | Type::Never
            | Type::Char
            | Type::Struct(_)
            | Type::Enum(_)
            | Type::Tuple(_)
            | Type::Option(_)
            | Type::Result { .. }
            | Type::Time
            | Type::WallTime
            | Type::Level
            | Type::Upgrade
            | Type::Why
            | Type::Fault
            | Type::TakeOverError
            | Type::ActorRef
            | Type::Held(_)
            | Type::Answered(_)
            | Type::Ended
            | Type::Portable(_)
            | Type::Ref { .. }
            | Type::TurnCtx
            | Type::BeginningCtx
            | Type::EndingCtx
            | Type::StaticStr,
        )
        | (UnOp::Neg, Type::Bool)
        | (UnOp::Not, Type::Float(_)) => ins.push(Ins::Unreachable),
    }
}

fn emit_checked_neg<S: ScratchLocals>(ins: &mut Vec<Ins<'static>>, scratch: &mut S, int_ty: IntType) {
    match int_ty {
        IntType::I8 | IntType::I16 | IntType::I32 => {
            let x = scratch.alloc_i32();
            ins.push(Ins::LocalTee(x));
            ins.push(Ins::I32Const(wasm_i32(int_ty.min_value())));
            ins.push(Ins::I32Eq);
            ins.push(Ins::If(BlockType::Empty));
            ins.push(Ins::Unreachable);
            ins.push(Ins::End);
            ins.push(Ins::I32Const(0));
            ins.push(Ins::LocalGet(x));
            ins.push(Ins::I32Sub);
            emit_canonicalize_narrow(ins, int_ty);
        }
        IntType::I64 => {
            let x = scratch.alloc_i64();
            ins.push(Ins::LocalTee(x));
            ins.push(Ins::I64Const(i64::MIN));
            ins.push(Ins::I64Eq);
            ins.push(Ins::If(BlockType::Empty));
            ins.push(Ins::Unreachable);
            ins.push(Ins::End);
            ins.push(Ins::I64Const(0));
            ins.push(Ins::LocalGet(x));
            ins.push(Ins::I64Sub);
        }
        IntType::U8 | IntType::U16 | IntType::U32 | IntType::U64 => ins.push(Ins::Unreachable),
    }
}

/// Emits a non-short-circuiting binary operation with `[lhs, rhs]` already on the WASM stack.
pub fn emit_binary<S: ScratchLocals>(
    ins: &mut Vec<Ins<'static>>,
    scratch: &mut S,
    op: BinOp,
    operand_ty: &Type,
    rhs_ty: &Type,
) {
    match operand_ty {
        Type::Int(int_ty) => emit_int_binary(ins, scratch, op, *int_ty, rhs_ty),
        Type::Float(float_ty) => emit_float_binary(ins, op, *float_ty),
        Type::Bool => match op {
            BinOp::BitAnd => ins.push(Ins::I32And),
            BinOp::BitOr => ins.push(Ins::I32Or),
            BinOp::BitXor => ins.push(Ins::I32Xor),
            BinOp::Eq => ins.push(Ins::I32Eq),
            BinOp::Ne => ins.push(Ins::I32Ne),
            BinOp::Lt => ins.push(Ins::I32LtU),
            BinOp::Le => ins.push(Ins::I32LeU),
            BinOp::Gt => ins.push(Ins::I32GtU),
            BinOp::Ge => ins.push(Ins::I32GeU),
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem | BinOp::Shl | BinOp::Shr => {
                ins.push(Ins::Unreachable);
            }
        },
        Type::Char | Type::Level | Type::Upgrade | Type::Why => match op {
            BinOp::Eq => ins.push(Ins::I32Eq),
            BinOp::Ne => ins.push(Ins::I32Ne),
            BinOp::Lt => ins.push(Ins::I32LtU),
            BinOp::Le => ins.push(Ins::I32LeU),
            BinOp::Gt => ins.push(Ins::I32GtU),
            BinOp::Ge => ins.push(Ins::I32GeU),
            BinOp::Add
            | BinOp::Sub
            | BinOp::Mul
            | BinOp::Div
            | BinOp::Rem
            | BinOp::BitAnd
            | BinOp::BitOr
            | BinOp::BitXor
            | BinOp::Shl
            | BinOp::Shr => ins.push(Ins::Unreachable),
        },
        Type::Time | Type::WallTime => match op {
            BinOp::Eq => ins.push(Ins::I64Eq),
            BinOp::Ne => ins.push(Ins::I64Ne),
            BinOp::Lt => ins.push(Ins::I64LtU),
            BinOp::Le => ins.push(Ins::I64LeU),
            BinOp::Gt => ins.push(Ins::I64GtU),
            BinOp::Ge => ins.push(Ins::I64GeU),
            BinOp::Add
            | BinOp::Sub
            | BinOp::Mul
            | BinOp::Div
            | BinOp::Rem
            | BinOp::BitAnd
            | BinOp::BitOr
            | BinOp::BitXor
            | BinOp::Shl
            | BinOp::Shr => ins.push(Ins::Unreachable),
        },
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
        | Type::Portable(_)
        | Type::Ref { .. }
        | Type::TurnCtx
        | Type::BeginningCtx
        | Type::EndingCtx
        | Type::StaticStr => ins.push(Ins::Unreachable),
    }
}

fn emit_float_binary(ins: &mut Vec<Ins<'static>>, op: BinOp, float_ty: FloatType) {
    match (float_ty, op) {
        (FloatType::F32, BinOp::Add) => ins.push(Ins::F32Add),
        (FloatType::F32, BinOp::Sub) => ins.push(Ins::F32Sub),
        (FloatType::F32, BinOp::Mul) => ins.push(Ins::F32Mul),
        (FloatType::F32, BinOp::Div) => ins.push(Ins::F32Div),
        (FloatType::F32, BinOp::Eq) => ins.push(Ins::F32Eq),
        (FloatType::F32, BinOp::Ne) => ins.push(Ins::F32Ne),
        (FloatType::F32, BinOp::Lt) => ins.push(Ins::F32Lt),
        (FloatType::F32, BinOp::Le) => ins.push(Ins::F32Le),
        (FloatType::F32, BinOp::Gt) => ins.push(Ins::F32Gt),
        (FloatType::F32, BinOp::Ge) => ins.push(Ins::F32Ge),
        (FloatType::F64, BinOp::Add) => ins.push(Ins::F64Add),
        (FloatType::F64, BinOp::Sub) => ins.push(Ins::F64Sub),
        (FloatType::F64, BinOp::Mul) => ins.push(Ins::F64Mul),
        (FloatType::F64, BinOp::Div) => ins.push(Ins::F64Div),
        (FloatType::F64, BinOp::Eq) => ins.push(Ins::F64Eq),
        (FloatType::F64, BinOp::Ne) => ins.push(Ins::F64Ne),
        (FloatType::F64, BinOp::Lt) => ins.push(Ins::F64Lt),
        (FloatType::F64, BinOp::Le) => ins.push(Ins::F64Le),
        (FloatType::F64, BinOp::Gt) => ins.push(Ins::F64Gt),
        (FloatType::F64, BinOp::Ge) => ins.push(Ins::F64Ge),
        (
            FloatType::F32 | FloatType::F64,
            BinOp::Rem | BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr,
        ) => ins.push(Ins::Unreachable),
    }
}

fn emit_int_binary<S: ScratchLocals>(
    ins: &mut Vec<Ins<'static>>,
    scratch: &mut S,
    op: BinOp,
    int_ty: IntType,
    rhs_ty: &Type,
) {
    let is_64 = matches!(int_ty, IntType::I64 | IntType::U64);
    let signed = int_ty.is_signed();

    match op {
        BinOp::BitAnd => ins.push(if is_64 {
            Ins::I64And
        } else {
            Ins::I32And
        }),
        BinOp::BitOr => ins.push(if is_64 {
            Ins::I64Or
        } else {
            Ins::I32Or
        }),
        BinOp::BitXor => ins.push(if is_64 {
            Ins::I64Xor
        } else {
            Ins::I32Xor
        }),
        BinOp::Eq => ins.push(if is_64 {
            Ins::I64Eq
        } else {
            Ins::I32Eq
        }),
        BinOp::Ne => ins.push(if is_64 {
            Ins::I64Ne
        } else {
            Ins::I32Ne
        }),
        BinOp::Lt => ins.push(match (is_64, signed) {
            (false, true) => Ins::I32LtS,
            (false, false) => Ins::I32LtU,
            (true, true) => Ins::I64LtS,
            (true, false) => Ins::I64LtU,
        }),
        BinOp::Le => ins.push(match (is_64, signed) {
            (false, true) => Ins::I32LeS,
            (false, false) => Ins::I32LeU,
            (true, true) => Ins::I64LeS,
            (true, false) => Ins::I64LeU,
        }),
        BinOp::Gt => ins.push(match (is_64, signed) {
            (false, true) => Ins::I32GtS,
            (false, false) => Ins::I32GtU,
            (true, true) => Ins::I64GtS,
            (true, false) => Ins::I64GtU,
        }),
        BinOp::Ge => ins.push(match (is_64, signed) {
            (false, true) => Ins::I32GeS,
            (false, false) => Ins::I32GeU,
            (true, true) => Ins::I64GeS,
            (true, false) => Ins::I64GeU,
        }),
        BinOp::Add => emit_checked_add(ins, scratch, int_ty),
        BinOp::Sub => emit_checked_sub(ins, scratch, int_ty),
        BinOp::Mul => emit_checked_mul(ins, scratch, int_ty),
        BinOp::Div => emit_checked_div_rem(ins, scratch, int_ty, false),
        BinOp::Rem => emit_checked_div_rem(ins, scratch, int_ty, true),
        BinOp::Shl => emit_checked_shift(ins, scratch, int_ty, rhs_ty, false),
        BinOp::Shr => emit_checked_shift(ins, scratch, int_ty, rhs_ty, true),
    }
}

fn emit_checked_add<S: ScratchLocals>(ins: &mut Vec<Ins<'static>>, scratch: &mut S, int_ty: IntType) {
    match int_ty {
        IntType::U8 | IntType::U16 => {
            let res = scratch.alloc_i32();
            ins.push(Ins::I32Add);
            ins.push(Ins::LocalTee(res));
            ins.push(Ins::I32Const(wasm_i32(int_ty.max_value())));
            ins.push(Ins::I32GtU);
            ins.push(Ins::If(BlockType::Empty));
            ins.push(Ins::Unreachable);
            ins.push(Ins::End);
            ins.push(Ins::LocalGet(res));
        }
        IntType::U32 => {
            let b = scratch.alloc_i32();
            let a = scratch.alloc_i32();
            let res = scratch.alloc_i32();
            ins.push(Ins::LocalSet(b));
            ins.push(Ins::LocalTee(a));
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I32Add);
            ins.push(Ins::LocalTee(res));
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::I32LtU);
            ins.push(Ins::If(BlockType::Empty));
            ins.push(Ins::Unreachable);
            ins.push(Ins::End);
            ins.push(Ins::LocalGet(res));
        }
        IntType::U64 => {
            let b = scratch.alloc_i64();
            let a = scratch.alloc_i64();
            let res = scratch.alloc_i64();
            ins.push(Ins::LocalSet(b));
            ins.push(Ins::LocalTee(a));
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64Add);
            ins.push(Ins::LocalTee(res));
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::I64LtU);
            ins.push(Ins::If(BlockType::Empty));
            ins.push(Ins::Unreachable);
            ins.push(Ins::End);
            ins.push(Ins::LocalGet(res));
        }
        IntType::I8 | IntType::I16 | IntType::I32 => {
            let b = scratch.alloc_i32();
            let a = scratch.alloc_i32();
            let wide = scratch.alloc_i64();
            ins.push(Ins::LocalSet(b));
            ins.push(Ins::LocalSet(a));
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::I64ExtendI32S);
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64ExtendI32S);
            ins.push(Ins::I64Add);
            ins.push(Ins::LocalTee(wide));
            ins.push(Ins::I64Const(wasm_i64(int_ty.min_value())));
            ins.push(Ins::I64LtS);
            ins.push(Ins::LocalGet(wide));
            ins.push(Ins::I64Const(wasm_i64(int_ty.max_value())));
            ins.push(Ins::I64GtS);
            ins.push(Ins::I32Or);
            ins.push(Ins::If(BlockType::Empty));
            ins.push(Ins::Unreachable);
            ins.push(Ins::End);
            ins.push(Ins::LocalGet(wide));
            ins.push(Ins::I32WrapI64);
        }
        IntType::I64 => {
            let b = scratch.alloc_i64();
            let a = scratch.alloc_i64();
            let res = scratch.alloc_i64();
            ins.push(Ins::LocalSet(b));
            ins.push(Ins::LocalTee(a));
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64Add);
            ins.push(Ins::LocalTee(res));
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::I64Xor);
            ins.push(Ins::LocalGet(res));
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64Xor);
            ins.push(Ins::I64And);
            ins.push(Ins::I64Const(0));
            ins.push(Ins::I64LtS);
            ins.push(Ins::If(BlockType::Empty));
            ins.push(Ins::Unreachable);
            ins.push(Ins::End);
            ins.push(Ins::LocalGet(res));
        }
    }
}

fn emit_checked_sub<S: ScratchLocals>(ins: &mut Vec<Ins<'static>>, scratch: &mut S, int_ty: IntType) {
    match int_ty {
        IntType::U8 | IntType::U16 | IntType::U32 => {
            let b = scratch.alloc_i32();
            let a = scratch.alloc_i32();
            ins.push(Ins::LocalSet(b));
            ins.push(Ins::LocalTee(a));
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I32LtU);
            ins.push(Ins::If(BlockType::Empty));
            ins.push(Ins::Unreachable);
            ins.push(Ins::End);
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I32Sub);
        }
        IntType::U64 => {
            let b = scratch.alloc_i64();
            let a = scratch.alloc_i64();
            ins.push(Ins::LocalSet(b));
            ins.push(Ins::LocalTee(a));
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64LtU);
            ins.push(Ins::If(BlockType::Empty));
            ins.push(Ins::Unreachable);
            ins.push(Ins::End);
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64Sub);
        }
        IntType::I8 | IntType::I16 | IntType::I32 => {
            let b = scratch.alloc_i32();
            let a = scratch.alloc_i32();
            let wide = scratch.alloc_i64();
            ins.push(Ins::LocalSet(b));
            ins.push(Ins::LocalSet(a));
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::I64ExtendI32S);
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64ExtendI32S);
            ins.push(Ins::I64Sub);
            ins.push(Ins::LocalTee(wide));
            ins.push(Ins::I64Const(wasm_i64(int_ty.min_value())));
            ins.push(Ins::I64LtS);
            ins.push(Ins::LocalGet(wide));
            ins.push(Ins::I64Const(wasm_i64(int_ty.max_value())));
            ins.push(Ins::I64GtS);
            ins.push(Ins::I32Or);
            ins.push(Ins::If(BlockType::Empty));
            ins.push(Ins::Unreachable);
            ins.push(Ins::End);
            ins.push(Ins::LocalGet(wide));
            ins.push(Ins::I32WrapI64);
        }
        IntType::I64 => {
            let b = scratch.alloc_i64();
            let a = scratch.alloc_i64();
            let res = scratch.alloc_i64();
            ins.push(Ins::LocalSet(b));
            ins.push(Ins::LocalTee(a));
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64Sub);
            ins.push(Ins::LocalSet(res));
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64Xor);
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::LocalGet(res));
            ins.push(Ins::I64Xor);
            ins.push(Ins::I64And);
            ins.push(Ins::I64Const(0));
            ins.push(Ins::I64LtS);
            ins.push(Ins::If(BlockType::Empty));
            ins.push(Ins::Unreachable);
            ins.push(Ins::End);
            ins.push(Ins::LocalGet(res));
        }
    }
}

#[allow(clippy::too_many_lines, reason = "checked multiplication overflow detection across all 8 integer widths")]
fn emit_checked_mul<S: ScratchLocals>(ins: &mut Vec<Ins<'static>>, scratch: &mut S, int_ty: IntType) {
    match int_ty {
        IntType::U8 | IntType::U16 | IntType::U32 => {
            let b = scratch.alloc_i32();
            let a = scratch.alloc_i32();
            let wide = scratch.alloc_i64();
            ins.push(Ins::LocalSet(b));
            ins.push(Ins::LocalSet(a));
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::I64ExtendI32U);
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64ExtendI32U);
            ins.push(Ins::I64Mul);
            ins.push(Ins::LocalTee(wide));
            ins.push(Ins::I64Const(wasm_i64(int_ty.max_value())));
            ins.push(Ins::I64GtU);
            ins.push(Ins::If(BlockType::Empty));
            ins.push(Ins::Unreachable);
            ins.push(Ins::End);
            ins.push(Ins::LocalGet(wide));
            ins.push(Ins::I32WrapI64);
        }
        IntType::I8 | IntType::I16 | IntType::I32 => {
            let b = scratch.alloc_i32();
            let a = scratch.alloc_i32();
            let wide = scratch.alloc_i64();
            ins.push(Ins::LocalSet(b));
            ins.push(Ins::LocalSet(a));
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::I64ExtendI32S);
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64ExtendI32S);
            ins.push(Ins::I64Mul);
            ins.push(Ins::LocalTee(wide));
            ins.push(Ins::I64Const(wasm_i64(int_ty.min_value())));
            ins.push(Ins::I64LtS);
            ins.push(Ins::LocalGet(wide));
            ins.push(Ins::I64Const(wasm_i64(int_ty.max_value())));
            ins.push(Ins::I64GtS);
            ins.push(Ins::I32Or);
            ins.push(Ins::If(BlockType::Empty));
            ins.push(Ins::Unreachable);
            ins.push(Ins::End);
            ins.push(Ins::LocalGet(wide));
            ins.push(Ins::I32WrapI64);
        }
        IntType::U64 => {
            let b = scratch.alloc_i64();
            let a = scratch.alloc_i64();
            let res = scratch.alloc_i64();
            ins.push(Ins::LocalSet(b));
            ins.push(Ins::LocalTee(a));
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64Mul);
            ins.push(Ins::LocalSet(res));
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::I64Const(0));
            ins.push(Ins::I64Ne);
            ins.push(Ins::If(BlockType::Empty));
            ins.push(Ins::LocalGet(res));
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::I64DivU);
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64Ne);
            ins.push(Ins::If(BlockType::Empty));
            ins.push(Ins::Unreachable);
            ins.push(Ins::End);
            ins.push(Ins::End);
            ins.push(Ins::LocalGet(res));
        }
        IntType::I64 => {
            let b = scratch.alloc_i64();
            let a = scratch.alloc_i64();
            let res = scratch.alloc_i64();
            ins.push(Ins::LocalSet(b));
            ins.push(Ins::LocalSet(a));
            // Trap on MIN * -1 or -1 * MIN before division check.
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::I64Const(i64::MIN));
            ins.push(Ins::I64Eq);
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64Const(-1));
            ins.push(Ins::I64Eq);
            ins.push(Ins::I32And);
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64Const(i64::MIN));
            ins.push(Ins::I64Eq);
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::I64Const(-1));
            ins.push(Ins::I64Eq);
            ins.push(Ins::I32And);
            ins.push(Ins::I32Or);
            ins.push(Ins::If(BlockType::Empty));
            ins.push(Ins::Unreachable);
            ins.push(Ins::End);

            ins.push(Ins::LocalGet(a));
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64Mul);
            ins.push(Ins::LocalSet(res));
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::I64Const(0));
            ins.push(Ins::I64Ne);
            ins.push(Ins::If(BlockType::Empty));
            ins.push(Ins::LocalGet(res));
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::I64DivS);
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64Ne);
            ins.push(Ins::If(BlockType::Empty));
            ins.push(Ins::Unreachable);
            ins.push(Ins::End);
            ins.push(Ins::End);
            ins.push(Ins::LocalGet(res));
        }
    }
}

fn emit_checked_div_rem<S: ScratchLocals>(ins: &mut Vec<Ins<'static>>, scratch: &mut S, int_ty: IntType, is_rem: bool) {
    match int_ty {
        IntType::U8 | IntType::U16 | IntType::U32 => {
            ins.push(if is_rem {
                Ins::I32RemU
            } else {
                Ins::I32DivU
            });
        }
        IntType::U64 => {
            ins.push(if is_rem {
                Ins::I64RemU
            } else {
                Ins::I64DivU
            });
        }
        IntType::I8 | IntType::I16 | IntType::I32 => {
            let b = scratch.alloc_i32();
            let a = scratch.alloc_i32();
            ins.push(Ins::LocalSet(b));
            ins.push(Ins::LocalSet(a));
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I32Eqz);
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::I32Const(wasm_i32(int_ty.min_value())));
            ins.push(Ins::I32Eq);
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I32Const(-1));
            ins.push(Ins::I32Eq);
            ins.push(Ins::I32And);
            ins.push(Ins::I32Or);
            ins.push(Ins::If(BlockType::Empty));
            ins.push(Ins::Unreachable);
            ins.push(Ins::End);
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::LocalGet(b));
            ins.push(if is_rem {
                Ins::I32RemS
            } else {
                Ins::I32DivS
            });
        }
        IntType::I64 => {
            let b = scratch.alloc_i64();
            let a = scratch.alloc_i64();
            ins.push(Ins::LocalSet(b));
            ins.push(Ins::LocalSet(a));
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64Eqz);
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::I64Const(i64::MIN));
            ins.push(Ins::I64Eq);
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64Const(-1));
            ins.push(Ins::I64Eq);
            ins.push(Ins::I32And);
            ins.push(Ins::I32Or);
            ins.push(Ins::If(BlockType::Empty));
            ins.push(Ins::Unreachable);
            ins.push(Ins::End);
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::LocalGet(b));
            ins.push(if is_rem {
                Ins::I64RemS
            } else {
                Ins::I64DivS
            });
        }
    }
}

fn emit_checked_shift<S: ScratchLocals>(
    ins: &mut Vec<Ins<'static>>,
    scratch: &mut S,
    int_ty: IntType,
    rhs_ty: &Type,
    is_shr: bool,
) {
    let bits = int_ty.bits();
    let rhs_is_64 = matches!(rhs_ty, Type::Int(IntType::I64 | IntType::U64));
    let amt_i32 = scratch.alloc_i32();
    if rhs_is_64 {
        let r64 = scratch.alloc_i64();
        ins.push(Ins::LocalTee(r64));
        ins.push(Ins::I64Const(i64::from(bits)));
        ins.push(Ins::I64GeU);
        ins.push(Ins::If(BlockType::Empty));
        ins.push(Ins::Unreachable);
        ins.push(Ins::End);
        ins.push(Ins::LocalGet(r64));
        ins.push(Ins::I32WrapI64);
        ins.push(Ins::LocalSet(amt_i32));
    } else {
        ins.push(Ins::LocalTee(amt_i32));
        ins.push(Ins::I32Const(bits.cast_signed()));
        ins.push(Ins::I32GeU);
        ins.push(Ins::If(BlockType::Empty));
        ins.push(Ins::Unreachable);
        ins.push(Ins::End);
    }

    match (int_ty, is_shr) {
        (IntType::I64 | IntType::U64, false) => {
            ins.push(Ins::LocalGet(amt_i32));
            ins.push(Ins::I64ExtendI32U);
            ins.push(Ins::I64Shl);
        }
        (IntType::I64, true) => {
            ins.push(Ins::LocalGet(amt_i32));
            ins.push(Ins::I64ExtendI32U);
            ins.push(Ins::I64ShrS);
        }
        (IntType::U64, true) => {
            ins.push(Ins::LocalGet(amt_i32));
            ins.push(Ins::I64ExtendI32U);
            ins.push(Ins::I64ShrU);
        }
        (IntType::I8 | IntType::U8 | IntType::I16 | IntType::U16 | IntType::I32 | IntType::U32, false) => {
            ins.push(Ins::LocalGet(amt_i32));
            ins.push(Ins::I32Shl);
            emit_canonicalize_narrow(ins, int_ty);
        }
        (IntType::I8 | IntType::I16 | IntType::I32, true) => {
            ins.push(Ins::LocalGet(amt_i32));
            ins.push(Ins::I32ShrS);
        }
        (IntType::U8 | IntType::U16 | IntType::U32, true) => {
            ins.push(Ins::LocalGet(amt_i32));
            ins.push(Ins::I32ShrU);
        }
    }
}

/// Emits a cast from `from` to `to` with source value already on the WASM stack.
pub fn emit_cast(ins: &mut Vec<Ins<'static>>, from: &Type, to: &Type) {
    if from == to {
        return;
    }
    match (from, to) {
        (Type::Bool, Type::Int(dst)) => match dst {
            IntType::I64 | IntType::U64 => ins.push(Ins::I64ExtendI32U),
            IntType::I8 | IntType::U8 | IntType::I16 | IntType::U16 | IntType::I32 | IntType::U32 => {}
        },
        (Type::Char, Type::Int(dst)) => match dst {
            IntType::I64 | IntType::U64 => ins.push(Ins::I64ExtendI32U),
            IntType::I32 | IntType::U32 => {}
            IntType::I8 | IntType::U8 | IntType::I16 | IntType::U16 => emit_canonicalize_narrow(ins, *dst),
        },
        (Type::Int(IntType::U8), Type::Char) => {}
        (Type::Int(src), Type::Int(dst)) => {
            let src_64 = matches!(src, IntType::I64 | IntType::U64);
            let dst_64 = matches!(dst, IntType::I64 | IntType::U64);
            match (src_64, dst_64) {
                (false, true) => ins.push(if src.is_signed() {
                    Ins::I64ExtendI32S
                } else {
                    Ins::I64ExtendI32U
                }),
                (true, false) => {
                    ins.push(Ins::I32WrapI64);
                    emit_canonicalize_narrow(ins, *dst);
                }
                (false, false) => emit_canonicalize_narrow(ins, *dst),
                (true, true) => {}
            }
        }
        (Type::Int(src), Type::Float(dst)) => match (src, dst) {
            (IntType::I8 | IntType::I16 | IntType::I32, FloatType::F32) => ins.push(Ins::F32ConvertI32S),
            (IntType::U8 | IntType::U16 | IntType::U32, FloatType::F32) => ins.push(Ins::F32ConvertI32U),
            (IntType::I64, FloatType::F32) => ins.push(Ins::F32ConvertI64S),
            (IntType::U64, FloatType::F32) => ins.push(Ins::F32ConvertI64U),
            (IntType::I8 | IntType::I16 | IntType::I32, FloatType::F64) => ins.push(Ins::F64ConvertI32S),
            (IntType::U8 | IntType::U16 | IntType::U32, FloatType::F64) => ins.push(Ins::F64ConvertI32U),
            (IntType::I64, FloatType::F64) => ins.push(Ins::F64ConvertI64S),
            (IntType::U64, FloatType::F64) => ins.push(Ins::F64ConvertI64U),
        },
        (Type::Float(FloatType::F32), Type::Float(FloatType::F64)) => ins.push(Ins::F64PromoteF32),
        (Type::Float(FloatType::F64), Type::Float(FloatType::F32)) => ins.push(Ins::F32DemoteF64),
        (Type::Float(src), Type::Int(dst)) => {
            // Rust `as` from float to integer saturates (matching WASM trunc_sat + narrow clamp).
            match (src, dst) {
                (FloatType::F32, IntType::I32) => ins.push(Ins::I32TruncSatF32S),
                (FloatType::F32, IntType::U32) => ins.push(Ins::I32TruncSatF32U),
                (FloatType::F32, IntType::I64) => ins.push(Ins::I64TruncSatF32S),
                (FloatType::F32, IntType::U64) => ins.push(Ins::I64TruncSatF32U),
                (FloatType::F64, IntType::I32) => ins.push(Ins::I32TruncSatF64S),
                (FloatType::F64, IntType::U32) => ins.push(Ins::I32TruncSatF64U),
                (FloatType::F64, IntType::I64) => ins.push(Ins::I64TruncSatF64S),
                (FloatType::F64, IntType::U64) => ins.push(Ins::I64TruncSatF64U),
                (FloatType::F32, IntType::I8 | IntType::I16) => {
                    ins.push(Ins::F32Const((wasm_f32_bound(dst.min_value())).into()));
                    ins.push(Ins::F32Max);
                    ins.push(Ins::F32Const((wasm_f32_bound(dst.max_value())).into()));
                    ins.push(Ins::F32Min);
                    ins.push(Ins::I32TruncSatF32S);
                    emit_canonicalize_narrow(ins, *dst);
                }
                (FloatType::F32, IntType::U8 | IntType::U16) => {
                    ins.push(Ins::F32Const(0.0f32.into()));
                    ins.push(Ins::F32Max);
                    ins.push(Ins::F32Const((wasm_f32_bound(dst.max_value())).into()));
                    ins.push(Ins::F32Min);
                    ins.push(Ins::I32TruncSatF32U);
                    emit_canonicalize_narrow(ins, *dst);
                }
                (FloatType::F64, IntType::I8 | IntType::I16) => {
                    ins.push(Ins::F64Const((wasm_f64_bound(dst.min_value())).into()));
                    ins.push(Ins::F64Max);
                    ins.push(Ins::F64Const((wasm_f64_bound(dst.max_value())).into()));
                    ins.push(Ins::F64Min);
                    ins.push(Ins::I32TruncSatF64S);
                    emit_canonicalize_narrow(ins, *dst);
                }
                (FloatType::F64, IntType::U8 | IntType::U16) => {
                    ins.push(Ins::F64Const(0.0f64.into()));
                    ins.push(Ins::F64Max);
                    ins.push(Ins::F64Const((wasm_f64_bound(dst.max_value())).into()));
                    ins.push(Ins::F64Min);
                    ins.push(Ins::I32TruncSatF64U);
                    emit_canonicalize_narrow(ins, *dst);
                }
            }
        }
        _ => ins.push(Ins::Unreachable),
    }
}

/// Emits a built-in integer method with `[receiver, args...]` already on the WASM stack.
#[allow(clippy::too_many_lines, reason = "exhaustive dispatch across all built-in IntMethod variants")]
pub fn emit_int_method<S: ScratchLocals>(
    ins: &mut Vec<Ins<'static>>,
    scratch: &mut S,
    method: IntMethod,
    int_ty: IntType,
) {
    let is_64 = matches!(int_ty, IntType::I64 | IntType::U64);
    let signed = int_ty.is_signed();

    match method {
        IntMethod::WrappingAdd => {
            ins.push(if is_64 {
                Ins::I64Add
            } else {
                Ins::I32Add
            });
            emit_canonicalize_narrow(ins, int_ty);
        }
        IntMethod::WrappingSub => {
            ins.push(if is_64 {
                Ins::I64Sub
            } else {
                Ins::I32Sub
            });
            emit_canonicalize_narrow(ins, int_ty);
        }
        IntMethod::WrappingMul => {
            ins.push(if is_64 {
                Ins::I64Mul
            } else {
                Ins::I32Mul
            });
            emit_canonicalize_narrow(ins, int_ty);
        }
        IntMethod::WrappingNeg => {
            if is_64 {
                let x = scratch.alloc_i64();
                ins.push(Ins::LocalSet(x));
                ins.push(Ins::I64Const(0));
                ins.push(Ins::LocalGet(x));
                ins.push(Ins::I64Sub);
            } else {
                let x = scratch.alloc_i32();
                ins.push(Ins::LocalSet(x));
                ins.push(Ins::I32Const(0));
                ins.push(Ins::LocalGet(x));
                ins.push(Ins::I32Sub);
                emit_canonicalize_narrow(ins, int_ty);
            }
        }
        IntMethod::WrappingShl => {
            let mask = int_ty.bits() - 1;
            ins.push(Ins::I32Const(mask.cast_signed()));
            ins.push(Ins::I32And);
            if is_64 {
                ins.push(Ins::I64ExtendI32U);
                ins.push(Ins::I64Shl);
            } else {
                ins.push(Ins::I32Shl);
                emit_canonicalize_narrow(ins, int_ty);
            }
        }
        IntMethod::WrappingShr => {
            let mask = int_ty.bits() - 1;
            ins.push(Ins::I32Const(mask.cast_signed()));
            ins.push(Ins::I32And);
            match (is_64, signed) {
                (true, true) => {
                    ins.push(Ins::I64ExtendI32U);
                    ins.push(Ins::I64ShrS);
                }
                (true, false) => {
                    ins.push(Ins::I64ExtendI32U);
                    ins.push(Ins::I64ShrU);
                }
                (false, true) => ins.push(Ins::I32ShrS),
                (false, false) => ins.push(Ins::I32ShrU),
            }
        }
        IntMethod::SaturatingAdd => emit_saturating_add(ins, scratch, int_ty),
        IntMethod::SaturatingSub => emit_saturating_sub(ins, scratch, int_ty),
        IntMethod::SaturatingMul => emit_saturating_mul(ins, scratch, int_ty),
        IntMethod::Abs => {
            if is_64 {
                let x = scratch.alloc_i64();
                ins.push(Ins::LocalTee(x));
                ins.push(Ins::I64Const(i64::MIN));
                ins.push(Ins::I64Eq);
                ins.push(Ins::If(BlockType::Empty));
                ins.push(Ins::Unreachable);
                ins.push(Ins::End);
                ins.push(Ins::LocalGet(x));
                ins.push(Ins::I64Const(0));
                ins.push(Ins::I64LtS);
                ins.push(Ins::If(BlockType::Result(ValType::I64)));
                ins.push(Ins::I64Const(0));
                ins.push(Ins::LocalGet(x));
                ins.push(Ins::I64Sub);
                ins.push(Ins::Else);
                ins.push(Ins::LocalGet(x));
            } else {
                let x = scratch.alloc_i32();
                ins.push(Ins::LocalTee(x));
                ins.push(Ins::I32Const(wasm_i32(int_ty.min_value())));
                ins.push(Ins::I32Eq);
                ins.push(Ins::If(BlockType::Empty));
                ins.push(Ins::Unreachable);
                ins.push(Ins::End);
                ins.push(Ins::LocalGet(x));
                ins.push(Ins::I32Const(0));
                ins.push(Ins::I32LtS);
                ins.push(Ins::If(BlockType::Result(ValType::I32)));
                ins.push(Ins::I32Const(0));
                ins.push(Ins::LocalGet(x));
                ins.push(Ins::I32Sub);
                ins.push(Ins::Else);
                ins.push(Ins::LocalGet(x));
            }
            ins.push(Ins::End);
        }
        IntMethod::Min => emit_int_min_max(ins, scratch, int_ty, true),
        IntMethod::Max => emit_int_min_max(ins, scratch, int_ty, false),
        IntMethod::Clamp => emit_int_clamp(ins, scratch, int_ty),
        IntMethod::CountOnes => match int_ty {
            IntType::I8 | IntType::U8 => {
                ins.push(Ins::I32Const(0xFF));
                ins.push(Ins::I32And);
                ins.push(Ins::I32Popcnt);
            }
            IntType::I16 | IntType::U16 => {
                ins.push(Ins::I32Const(0xFFFF));
                ins.push(Ins::I32And);
                ins.push(Ins::I32Popcnt);
            }
            IntType::I32 | IntType::U32 => ins.push(Ins::I32Popcnt),
            IntType::I64 | IntType::U64 => {
                ins.push(Ins::I64Popcnt);
                ins.push(Ins::I32WrapI64);
            }
        },
        IntMethod::LeadingZeros => match int_ty {
            IntType::I8 | IntType::U8 => {
                ins.push(Ins::I32Const(0xFF));
                ins.push(Ins::I32And);
                ins.push(Ins::I32Clz);
                ins.push(Ins::I32Const(24));
                ins.push(Ins::I32Sub);
            }
            IntType::I16 | IntType::U16 => {
                ins.push(Ins::I32Const(0xFFFF));
                ins.push(Ins::I32And);
                ins.push(Ins::I32Clz);
                ins.push(Ins::I32Const(16));
                ins.push(Ins::I32Sub);
            }
            IntType::I32 | IntType::U32 => ins.push(Ins::I32Clz),
            IntType::I64 | IntType::U64 => {
                ins.push(Ins::I64Clz);
                ins.push(Ins::I32WrapI64);
            }
        },
        IntMethod::TrailingZeros => match int_ty {
            IntType::I8 | IntType::U8 => {
                ins.push(Ins::I32Const(0x100));
                ins.push(Ins::I32Or);
                ins.push(Ins::I32Ctz);
            }
            IntType::I16 | IntType::U16 => {
                ins.push(Ins::I32Const(0x1_0000));
                ins.push(Ins::I32Or);
                ins.push(Ins::I32Ctz);
            }
            IntType::I32 | IntType::U32 => ins.push(Ins::I32Ctz),
            IntType::I64 | IntType::U64 => {
                ins.push(Ins::I64Ctz);
                ins.push(Ins::I32WrapI64);
            }
        },
    }
}

fn emit_int_min_max<S: ScratchLocals>(ins: &mut Vec<Ins<'static>>, scratch: &mut S, int_ty: IntType, is_min: bool) {
    let is_64 = matches!(int_ty, IntType::I64 | IntType::U64);
    let signed = int_ty.is_signed();
    if is_64 {
        let b = scratch.alloc_i64();
        let a = scratch.alloc_i64();
        ins.push(Ins::LocalSet(b));
        ins.push(Ins::LocalTee(a));
        ins.push(Ins::LocalGet(b));
        ins.push(Ins::LocalGet(a));
        ins.push(Ins::LocalGet(b));
        ins.push(match (is_min, signed) {
            (true, true) => Ins::I64LtS,
            (true, false) => Ins::I64LtU,
            (false, true) => Ins::I64GtS,
            (false, false) => Ins::I64GtU,
        });
    } else {
        let b = scratch.alloc_i32();
        let a = scratch.alloc_i32();
        ins.push(Ins::LocalSet(b));
        ins.push(Ins::LocalTee(a));
        ins.push(Ins::LocalGet(b));
        ins.push(Ins::LocalGet(a));
        ins.push(Ins::LocalGet(b));
        ins.push(match (is_min, signed) {
            (true, true) => Ins::I32LtS,
            (true, false) => Ins::I32LtU,
            (false, true) => Ins::I32GtS,
            (false, false) => Ins::I32GtU,
        });
    }
    ins.push(Ins::Select);
}

#[allow(clippy::branches_sharing_code, reason = "i64 and i32 clamp allocate distinct local types before clamping")]
fn emit_int_clamp<S: ScratchLocals>(ins: &mut Vec<Ins<'static>>, scratch: &mut S, int_ty: IntType) {
    let is_64 = matches!(int_ty, IntType::I64 | IntType::U64);
    let signed = int_ty.is_signed();
    if is_64 {
        let hi = scratch.alloc_i64();
        let lo = scratch.alloc_i64();
        let x = scratch.alloc_i64();
        ins.push(Ins::LocalSet(hi));
        ins.push(Ins::LocalSet(lo));
        ins.push(Ins::LocalSet(x));
        ins.push(Ins::LocalGet(lo));
        ins.push(Ins::LocalGet(hi));
        ins.push(if signed {
            Ins::I64GtS
        } else {
            Ins::I64GtU
        });
        ins.push(Ins::If(BlockType::Empty));
        ins.push(Ins::Unreachable);
        ins.push(Ins::End);
        ins.push(Ins::LocalGet(x));
        ins.push(Ins::LocalGet(lo));
        emit_int_min_max(ins, scratch, int_ty, false);
        ins.push(Ins::LocalGet(hi));
        emit_int_min_max(ins, scratch, int_ty, true);
    } else {
        let hi = scratch.alloc_i32();
        let lo = scratch.alloc_i32();
        let x = scratch.alloc_i32();
        ins.push(Ins::LocalSet(hi));
        ins.push(Ins::LocalSet(lo));
        ins.push(Ins::LocalSet(x));
        ins.push(Ins::LocalGet(lo));
        ins.push(Ins::LocalGet(hi));
        ins.push(if signed {
            Ins::I32GtS
        } else {
            Ins::I32GtU
        });
        ins.push(Ins::If(BlockType::Empty));
        ins.push(Ins::Unreachable);
        ins.push(Ins::End);
        ins.push(Ins::LocalGet(x));
        ins.push(Ins::LocalGet(lo));
        emit_int_min_max(ins, scratch, int_ty, false);
        ins.push(Ins::LocalGet(hi));
        emit_int_min_max(ins, scratch, int_ty, true);
    }
}

fn emit_saturating_add<S: ScratchLocals>(ins: &mut Vec<Ins<'static>>, scratch: &mut S, int_ty: IntType) {
    match int_ty {
        IntType::U8 | IntType::U16 | IntType::U32 => {
            let b = scratch.alloc_i32();
            let a = scratch.alloc_i32();
            let wide = scratch.alloc_i64();
            ins.push(Ins::LocalSet(b));
            ins.push(Ins::LocalSet(a));
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::I64ExtendI32U);
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64ExtendI32U);
            ins.push(Ins::I64Add);
            ins.push(Ins::LocalTee(wide));
            ins.push(Ins::I64Const(wasm_i64(int_ty.max_value())));
            ins.push(Ins::I64GtU);
            ins.push(Ins::If(BlockType::Result(ValType::I32)));
            ins.push(Ins::I32Const(wasm_i32(int_ty.max_value())));
            ins.push(Ins::Else);
            ins.push(Ins::LocalGet(wide));
            ins.push(Ins::I32WrapI64);
            ins.push(Ins::End);
        }
        IntType::I8 | IntType::I16 | IntType::I32 => {
            let b = scratch.alloc_i32();
            let a = scratch.alloc_i32();
            let wide = scratch.alloc_i64();
            ins.push(Ins::LocalSet(b));
            ins.push(Ins::LocalSet(a));
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::I64ExtendI32S);
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64ExtendI32S);
            ins.push(Ins::I64Add);
            ins.push(Ins::LocalTee(wide));
            ins.push(Ins::I64Const(wasm_i64(int_ty.min_value())));
            ins.push(Ins::I64LtS);
            ins.push(Ins::If(BlockType::Result(ValType::I32)));
            ins.push(Ins::I32Const(wasm_i32(int_ty.min_value())));
            ins.push(Ins::Else);
            ins.push(Ins::LocalGet(wide));
            ins.push(Ins::I64Const(wasm_i64(int_ty.max_value())));
            ins.push(Ins::I64GtS);
            ins.push(Ins::If(BlockType::Result(ValType::I32)));
            ins.push(Ins::I32Const(wasm_i32(int_ty.max_value())));
            ins.push(Ins::Else);
            ins.push(Ins::LocalGet(wide));
            ins.push(Ins::I32WrapI64);
            ins.push(Ins::End);
            ins.push(Ins::End);
        }
        IntType::U64 => {
            let b = scratch.alloc_i64();
            let a = scratch.alloc_i64();
            let res = scratch.alloc_i64();
            ins.push(Ins::LocalSet(b));
            ins.push(Ins::LocalTee(a));
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64Add);
            ins.push(Ins::LocalTee(res));
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::I64LtU);
            ins.push(Ins::If(BlockType::Result(ValType::I64)));
            ins.push(Ins::I64Const(-1));
            ins.push(Ins::Else);
            ins.push(Ins::LocalGet(res));
            ins.push(Ins::End);
        }
        IntType::I64 => {
            let b = scratch.alloc_i64();
            let a = scratch.alloc_i64();
            let res = scratch.alloc_i64();
            ins.push(Ins::LocalSet(b));
            ins.push(Ins::LocalTee(a));
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64Add);
            ins.push(Ins::LocalTee(res));
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::I64Xor);
            ins.push(Ins::LocalGet(res));
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64Xor);
            ins.push(Ins::I64And);
            ins.push(Ins::I64Const(0));
            ins.push(Ins::I64LtS);
            ins.push(Ins::If(BlockType::Result(ValType::I64)));
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::I64Const(0));
            ins.push(Ins::I64LtS);
            ins.push(Ins::If(BlockType::Result(ValType::I64)));
            ins.push(Ins::I64Const(i64::MIN));
            ins.push(Ins::Else);
            ins.push(Ins::I64Const(i64::MAX));
            ins.push(Ins::End);
            ins.push(Ins::Else);
            ins.push(Ins::LocalGet(res));
            ins.push(Ins::End);
        }
    }
}

fn emit_saturating_sub<S: ScratchLocals>(ins: &mut Vec<Ins<'static>>, scratch: &mut S, int_ty: IntType) {
    match int_ty {
        IntType::U8 | IntType::U16 | IntType::U32 => {
            let b = scratch.alloc_i32();
            let a = scratch.alloc_i32();
            ins.push(Ins::LocalSet(b));
            ins.push(Ins::LocalTee(a));
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I32LtU);
            ins.push(Ins::If(BlockType::Result(ValType::I32)));
            ins.push(Ins::I32Const(0));
            ins.push(Ins::Else);
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I32Sub);
            ins.push(Ins::End);
        }
        IntType::U64 => {
            let b = scratch.alloc_i64();
            let a = scratch.alloc_i64();
            ins.push(Ins::LocalSet(b));
            ins.push(Ins::LocalTee(a));
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64LtU);
            ins.push(Ins::If(BlockType::Result(ValType::I64)));
            ins.push(Ins::I64Const(0));
            ins.push(Ins::Else);
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64Sub);
            ins.push(Ins::End);
        }
        IntType::I8 | IntType::I16 | IntType::I32 => {
            let b = scratch.alloc_i32();
            let a = scratch.alloc_i32();
            let wide = scratch.alloc_i64();
            ins.push(Ins::LocalSet(b));
            ins.push(Ins::LocalSet(a));
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::I64ExtendI32S);
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64ExtendI32S);
            ins.push(Ins::I64Sub);
            ins.push(Ins::LocalTee(wide));
            ins.push(Ins::I64Const(wasm_i64(int_ty.min_value())));
            ins.push(Ins::I64LtS);
            ins.push(Ins::If(BlockType::Result(ValType::I32)));
            ins.push(Ins::I32Const(wasm_i32(int_ty.min_value())));
            ins.push(Ins::Else);
            ins.push(Ins::LocalGet(wide));
            ins.push(Ins::I64Const(wasm_i64(int_ty.max_value())));
            ins.push(Ins::I64GtS);
            ins.push(Ins::If(BlockType::Result(ValType::I32)));
            ins.push(Ins::I32Const(wasm_i32(int_ty.max_value())));
            ins.push(Ins::Else);
            ins.push(Ins::LocalGet(wide));
            ins.push(Ins::I32WrapI64);
            ins.push(Ins::End);
            ins.push(Ins::End);
        }
        IntType::I64 => {
            let b = scratch.alloc_i64();
            let a = scratch.alloc_i64();
            let res = scratch.alloc_i64();
            ins.push(Ins::LocalSet(b));
            ins.push(Ins::LocalTee(a));
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64Sub);
            ins.push(Ins::LocalSet(res));
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64Xor);
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::LocalGet(res));
            ins.push(Ins::I64Xor);
            ins.push(Ins::I64And);
            ins.push(Ins::I64Const(0));
            ins.push(Ins::I64LtS);
            ins.push(Ins::If(BlockType::Result(ValType::I64)));
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::I64Const(0));
            ins.push(Ins::I64LtS);
            ins.push(Ins::If(BlockType::Result(ValType::I64)));
            ins.push(Ins::I64Const(i64::MIN));
            ins.push(Ins::Else);
            ins.push(Ins::I64Const(i64::MAX));
            ins.push(Ins::End);
            ins.push(Ins::Else);
            ins.push(Ins::LocalGet(res));
            ins.push(Ins::End);
        }
    }
}

#[allow(clippy::too_many_lines, reason = "saturating multiplication across all 8 integer widths")]
fn emit_saturating_mul<S: ScratchLocals>(ins: &mut Vec<Ins<'static>>, scratch: &mut S, int_ty: IntType) {
    match int_ty {
        IntType::U8 | IntType::U16 | IntType::U32 => {
            let b = scratch.alloc_i32();
            let a = scratch.alloc_i32();
            let wide = scratch.alloc_i64();
            ins.push(Ins::LocalSet(b));
            ins.push(Ins::LocalSet(a));
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::I64ExtendI32U);
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64ExtendI32U);
            ins.push(Ins::I64Mul);
            ins.push(Ins::LocalTee(wide));
            ins.push(Ins::I64Const(wasm_i64(int_ty.max_value())));
            ins.push(Ins::I64GtU);
            ins.push(Ins::If(BlockType::Result(ValType::I32)));
            ins.push(Ins::I32Const(wasm_i32(int_ty.max_value())));
            ins.push(Ins::Else);
            ins.push(Ins::LocalGet(wide));
            ins.push(Ins::I32WrapI64);
            ins.push(Ins::End);
        }
        IntType::I8 | IntType::I16 | IntType::I32 => {
            let b = scratch.alloc_i32();
            let a = scratch.alloc_i32();
            let wide = scratch.alloc_i64();
            ins.push(Ins::LocalSet(b));
            ins.push(Ins::LocalSet(a));
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::I64ExtendI32S);
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64ExtendI32S);
            ins.push(Ins::I64Mul);
            ins.push(Ins::LocalTee(wide));
            ins.push(Ins::I64Const(wasm_i64(int_ty.min_value())));
            ins.push(Ins::I64LtS);
            ins.push(Ins::If(BlockType::Result(ValType::I32)));
            ins.push(Ins::I32Const(wasm_i32(int_ty.min_value())));
            ins.push(Ins::Else);
            ins.push(Ins::LocalGet(wide));
            ins.push(Ins::I64Const(wasm_i64(int_ty.max_value())));
            ins.push(Ins::I64GtS);
            ins.push(Ins::If(BlockType::Result(ValType::I32)));
            ins.push(Ins::I32Const(wasm_i32(int_ty.max_value())));
            ins.push(Ins::Else);
            ins.push(Ins::LocalGet(wide));
            ins.push(Ins::I32WrapI64);
            ins.push(Ins::End);
            ins.push(Ins::End);
        }
        IntType::U64 => {
            let b = scratch.alloc_i64();
            let a = scratch.alloc_i64();
            let res = scratch.alloc_i64();
            ins.push(Ins::LocalSet(b));
            ins.push(Ins::LocalTee(a));
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64Mul);
            ins.push(Ins::LocalSet(res));
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::I64Const(0));
            ins.push(Ins::I64Ne);
            ins.push(Ins::If(BlockType::Result(ValType::I64)));
            ins.push(Ins::LocalGet(res));
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::I64DivU);
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64Ne);
            ins.push(Ins::If(BlockType::Result(ValType::I64)));
            ins.push(Ins::I64Const(-1));
            ins.push(Ins::Else);
            ins.push(Ins::LocalGet(res));
            ins.push(Ins::End);
            ins.push(Ins::Else);
            ins.push(Ins::I64Const(0));
            ins.push(Ins::End);
        }
        IntType::I64 => {
            let b = scratch.alloc_i64();
            let a = scratch.alloc_i64();
            let res = scratch.alloc_i64();
            let overflow = scratch.alloc_i32();
            ins.push(Ins::LocalSet(b));
            ins.push(Ins::LocalSet(a));
            ins.push(Ins::I32Const(0));
            ins.push(Ins::LocalSet(overflow));
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::I64Const(i64::MIN));
            ins.push(Ins::I64Eq);
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64Const(-1));
            ins.push(Ins::I64Eq);
            ins.push(Ins::I32And);
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64Const(i64::MIN));
            ins.push(Ins::I64Eq);
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::I64Const(-1));
            ins.push(Ins::I64Eq);
            ins.push(Ins::I32And);
            ins.push(Ins::I32Or);
            ins.push(Ins::If(BlockType::Empty));
            ins.push(Ins::I32Const(1));
            ins.push(Ins::LocalSet(overflow));
            ins.push(Ins::Else);
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64Mul);
            ins.push(Ins::LocalSet(res));
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::I64Const(0));
            ins.push(Ins::I64Ne);
            ins.push(Ins::If(BlockType::Empty));
            ins.push(Ins::LocalGet(res));
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::I64DivS);
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64Ne);
            ins.push(Ins::LocalSet(overflow));
            ins.push(Ins::End);
            ins.push(Ins::End);

            ins.push(Ins::LocalGet(overflow));
            ins.push(Ins::If(BlockType::Result(ValType::I64)));
            ins.push(Ins::LocalGet(a));
            ins.push(Ins::LocalGet(b));
            ins.push(Ins::I64Xor);
            ins.push(Ins::I64Const(0));
            ins.push(Ins::I64LtS);
            ins.push(Ins::If(BlockType::Result(ValType::I64)));
            ins.push(Ins::I64Const(i64::MIN));
            ins.push(Ins::Else);
            ins.push(Ins::I64Const(i64::MAX));
            ins.push(Ins::End);
            ins.push(Ins::Else);
            ins.push(Ins::LocalGet(res));
            ins.push(Ins::End);
        }
    }
}

/// Emits a built-in float method with `[receiver, args...]` already on the WASM stack.
#[allow(clippy::too_many_lines, reason = "exhaustive dispatch across all built-in FloatMethod variants")]
pub fn emit_float_method(
    ins: &mut Vec<Ins<'static>>,
    alloc_val: &mut impl FnMut(ValType) -> u32,
    rt: RuntimeExports,
    method: FloatMethod,
    float_ty: FloatType,
) {
    match (float_ty, method) {
        (FloatType::F32, FloatMethod::Round) => ins.push(Ins::Call(rt.f32_round)),
        (FloatType::F64, FloatMethod::Round) => ins.push(Ins::Call(rt.f64_round)),
        (FloatType::F32, FloatMethod::Min) => ins.push(Ins::Call(rt.f32_min)),
        (FloatType::F64, FloatMethod::Min) => ins.push(Ins::Call(rt.f64_min)),
        (FloatType::F32, FloatMethod::Max) => ins.push(Ins::Call(rt.f32_max)),
        (FloatType::F64, FloatMethod::Max) => ins.push(Ins::Call(rt.f64_max)),
        (FloatType::F32, FloatMethod::Sin) => ins.push(Ins::Call(rt.f32_sin)),
        (FloatType::F64, FloatMethod::Sin) => ins.push(Ins::Call(rt.f64_sin)),
        (FloatType::F32, FloatMethod::Cos) => ins.push(Ins::Call(rt.f32_cos)),
        (FloatType::F64, FloatMethod::Cos) => ins.push(Ins::Call(rt.f64_cos)),
        (FloatType::F32, FloatMethod::Hypot) => ins.push(Ins::Call(rt.f32_hypot)),
        (FloatType::F64, FloatMethod::Hypot) => ins.push(Ins::Call(rt.f64_hypot)),
        (FloatType::F32, FloatMethod::Exp) => ins.push(Ins::Call(rt.f32_exp)),
        (FloatType::F64, FloatMethod::Exp) => ins.push(Ins::Call(rt.f64_exp)),
        (FloatType::F32, FloatMethod::Log2) => ins.push(Ins::Call(rt.f32_log2)),
        (FloatType::F64, FloatMethod::Log2) => ins.push(Ins::Call(rt.f64_log2)),
        (FloatType::F32, FloatMethod::MulAdd) => ins.push(Ins::Call(rt.f32_mul_add)),
        (FloatType::F64, FloatMethod::MulAdd) => ins.push(Ins::Call(rt.f64_mul_add)),
        (FloatType::F32, FloatMethod::Abs) => ins.push(Ins::F32Abs),
        (FloatType::F64, FloatMethod::Abs) => ins.push(Ins::F64Abs),
        (FloatType::F32, FloatMethod::Floor) => ins.push(Ins::F32Floor),
        (FloatType::F64, FloatMethod::Floor) => ins.push(Ins::F64Floor),
        (FloatType::F32, FloatMethod::Ceil) => ins.push(Ins::F32Ceil),
        (FloatType::F64, FloatMethod::Ceil) => ins.push(Ins::F64Ceil),
        (FloatType::F32, FloatMethod::Trunc) => ins.push(Ins::F32Trunc),
        (FloatType::F64, FloatMethod::Trunc) => ins.push(Ins::F64Trunc),
        (FloatType::F32, FloatMethod::Sqrt) => ins.push(Ins::F32Sqrt),
        (FloatType::F64, FloatMethod::Sqrt) => ins.push(Ins::F64Sqrt),
        (FloatType::F32, FloatMethod::ToBits) => ins.push(Ins::I32ReinterpretF32),
        (FloatType::F64, FloatMethod::ToBits) => ins.push(Ins::I64ReinterpretF64),
        (FloatType::F32, FloatMethod::IsNan) => {
            let x = alloc_val(ValType::F32);
            ins.push(Ins::LocalTee(x));
            ins.push(Ins::LocalGet(x));
            ins.push(Ins::F32Ne);
        }
        (FloatType::F64, FloatMethod::IsNan) => {
            let x = alloc_val(ValType::F64);
            ins.push(Ins::LocalTee(x));
            ins.push(Ins::LocalGet(x));
            ins.push(Ins::F64Ne);
        }
        (FloatType::F32, FloatMethod::IsInfinite) => {
            ins.push(Ins::F32Abs);
            ins.push(Ins::F32Const(f32::INFINITY.into()));
            ins.push(Ins::F32Eq);
        }
        (FloatType::F64, FloatMethod::IsInfinite) => {
            ins.push(Ins::F64Abs);
            ins.push(Ins::F64Const(f64::INFINITY.into()));
            ins.push(Ins::F64Eq);
        }
        (FloatType::F32, FloatMethod::IsFinite) => {
            ins.push(Ins::F32Abs);
            ins.push(Ins::F32Const(f32::INFINITY.into()));
            ins.push(Ins::F32Lt);
        }
        (FloatType::F64, FloatMethod::IsFinite) => {
            ins.push(Ins::F64Abs);
            ins.push(Ins::F64Const(f64::INFINITY.into()));
            ins.push(Ins::F64Lt);
        }
        (FloatType::F32, FloatMethod::Clamp) => {
            let hi = alloc_val(ValType::F32);
            let lo = alloc_val(ValType::F32);
            let x = alloc_val(ValType::F32);
            ins.push(Ins::LocalSet(hi));
            ins.push(Ins::LocalSet(lo));
            ins.push(Ins::LocalSet(x));
            ins.push(Ins::LocalGet(lo));
            ins.push(Ins::LocalGet(hi));
            ins.push(Ins::F32Le);
            ins.push(Ins::I32Eqz);
            ins.push(Ins::If(BlockType::Empty));
            ins.push(Ins::Unreachable);
            ins.push(Ins::End);
            ins.push(Ins::LocalGet(x));
            ins.push(Ins::LocalGet(x));
            ins.push(Ins::F32Ne);
            ins.push(Ins::If(BlockType::Result(ValType::F32)));
            ins.push(Ins::LocalGet(x));
            ins.push(Ins::Else);
            ins.push(Ins::LocalGet(x));
            ins.push(Ins::LocalGet(lo));
            ins.push(Ins::Call(rt.f32_max));
            ins.push(Ins::LocalGet(hi));
            ins.push(Ins::Call(rt.f32_min));
            ins.push(Ins::End);
        }
        (FloatType::F64, FloatMethod::Clamp) => {
            let hi = alloc_val(ValType::F64);
            let lo = alloc_val(ValType::F64);
            let x = alloc_val(ValType::F64);
            ins.push(Ins::LocalSet(hi));
            ins.push(Ins::LocalSet(lo));
            ins.push(Ins::LocalSet(x));
            ins.push(Ins::LocalGet(lo));
            ins.push(Ins::LocalGet(hi));
            ins.push(Ins::F64Le);
            ins.push(Ins::I32Eqz);
            ins.push(Ins::If(BlockType::Empty));
            ins.push(Ins::Unreachable);
            ins.push(Ins::End);
            ins.push(Ins::LocalGet(x));
            ins.push(Ins::LocalGet(x));
            ins.push(Ins::F64Ne);
            ins.push(Ins::If(BlockType::Result(ValType::F64)));
            ins.push(Ins::LocalGet(x));
            ins.push(Ins::Else);
            ins.push(Ins::LocalGet(x));
            ins.push(Ins::LocalGet(lo));
            ins.push(Ins::Call(rt.f64_max));
            ins.push(Ins::LocalGet(hi));
            ins.push(Ins::Call(rt.f64_min));
            ins.push(Ins::End);
        }
    }
}
