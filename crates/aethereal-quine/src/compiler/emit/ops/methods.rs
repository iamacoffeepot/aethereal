//! Built-in integer and `std`-backed floating-point method emitters (ADR-0066).

use super::{emit_canonicalize_narrow, wasm_i32, wasm_i64};
use crate::emit::layout::ScratchLocals;
use crate::ir::{FloatMethod, FloatType, IntMethod, IntType};
use crate::splice::RuntimeExports;
use wasm_encoder::{BlockType, Instruction as Ins, ValType};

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
