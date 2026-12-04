//! Checked integer arithmetic, division/remainder, and shift emitters that trap on overflow or invalid shifts (ADR-0066).

use super::{emit_canonicalize_narrow, wasm_i32, wasm_i64};
use crate::emit::layout::ScratchLocals;
use crate::ir::{IntType, Type};
use wasm_encoder::{BlockType, Instruction as Ins};

pub(super) fn emit_checked_neg<S: ScratchLocals>(ins: &mut Vec<Ins<'static>>, scratch: &mut S, int_ty: IntType) {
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

pub(super) fn emit_checked_add<S: ScratchLocals>(ins: &mut Vec<Ins<'static>>, scratch: &mut S, int_ty: IntType) {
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

pub(super) fn emit_checked_sub<S: ScratchLocals>(ins: &mut Vec<Ins<'static>>, scratch: &mut S, int_ty: IntType) {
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
pub(super) fn emit_checked_mul<S: ScratchLocals>(ins: &mut Vec<Ins<'static>>, scratch: &mut S, int_ty: IntType) {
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

pub(super) fn emit_checked_div_rem<S: ScratchLocals>(
    ins: &mut Vec<Ins<'static>>,
    scratch: &mut S,
    int_ty: IntType,
    is_rem: bool,
) {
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

pub(super) fn emit_checked_shift<S: ScratchLocals>(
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
