//! Exhaustive integer and floating-point operator and inherent-method WASM emitters (ADR-0066 §4).
//!
//! All standard integer arithmetic emits explicit overflow, div-by-zero, `MIN / -1`, and shift-width traps
//! (`unreachable`) matching `rustc` with `overflow-checks = true`. Float methods whose Rust semantics differ from raw
//! WASM opcodes (`round`, `min`, `max`, `sin`, `cos`, `hypot`, `exp`, `log2`, `mul_add`) route through
//! `quine_runtime.wasm` (`std`).

mod checked;
mod methods;

pub use methods::{emit_float_method, emit_int_method};

use crate::emit::layout::ScratchLocals;
use crate::ir::{BinOp, FloatType, IntType, Type, UnOp};
use checked::{
    emit_checked_add, emit_checked_div_rem, emit_checked_mul, emit_checked_neg, emit_checked_shift, emit_checked_sub,
};
use wasm_encoder::Instruction as Ins;

#[allow(clippy::cast_possible_truncation, reason = "checked Quine integer bounds fit in i32 WASM immediates")]
pub(super) const fn wasm_i32(value: i128) -> i32 {
    value as i32
}

#[allow(clippy::cast_possible_truncation, reason = "checked Quine integer bounds fit in i64 WASM immediates")]
pub(super) const fn wasm_i64(value: i128) -> i64 {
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
