//! Pattern matching, `match` dispatch, and `?` early-return emitters (ADR-0066).

use super::{Dest, FnEmitter, LocalStorage, wasm_i32, wasm_i64};
use crate::check::types::{
    answered_payload_offset, enum_layout, option_payload_offset, result_payload_offset, scalar_val_type, struct_layout,
    tuple_layout, type_layout,
};
use crate::emit::layout::{ScratchLocals, emit_load_scalar, mem_arg};
use crate::ir::{Expr, IntType, MatchArm, Pattern, TryKind, Type};
use wasm_encoder::{BlockType, Instruction as Ins, ValType};

impl FnEmitter<'_, '_> {
    pub(super) fn emit_match(
        &mut self,
        scrutinee: &Expr,
        scrutinee_ty: &Type,
        arms: &[MatchArm],
        match_ty: &Type,
        dest: Dest,
    ) {
        let structs = &self.ctx.module.structs;
        let enums = &self.ctx.module.enums;
        let scrut_lay = type_layout(scrutinee_ty, structs, enums);
        let scrut_off = if scrut_lay.size > 0 {
            let off = self.alloc_frame(scrut_lay.size, scrut_lay.align);
            let fp = self.fp_local;
            self.emit_expr(scrutinee, scrutinee_ty, Dest::Ptr { base_local: fp, offset: off });
            off
        } else {
            self.emit_expr(scrutinee, scrutinee_ty, Dest::Discard);
            0
        };

        let result_slot = match dest {
            Dest::Stack if scalar_val_type(match_ty).is_some() => {
                let lay = type_layout(match_ty, structs, enums);
                let off = self.alloc_frame(lay.size, lay.align);
                Some(off)
            }
            _ => None,
        };
        let arm_dest = if let Some(off) = result_slot {
            Dest::Ptr { base_local: self.fp_local, offset: off }
        } else {
            dest
        };

        self.ins.push(Ins::Block(BlockType::Empty));
        self.block_depth += 1;
        let done_depth = self.block_depth;

        for arm in arms {
            let fp = self.fp_local;
            self.emit_pattern_match(&arm.pattern, scrutinee_ty, fp, scrut_off);
            self.ins.push(Ins::If(BlockType::Empty));
            self.block_depth += 1;
            if let Some(guard) = &arm.guard {
                self.emit_expr(guard, &Type::Bool, Dest::Stack);
                self.ins.push(Ins::If(BlockType::Empty));
                self.block_depth += 1;
                self.emit_expr(&arm.body, match_ty, arm_dest);
                self.ins.push(Ins::Br(self.block_depth - done_depth));
                self.ins.push(Ins::End);
                self.block_depth -= 1;
            } else {
                self.emit_expr(&arm.body, match_ty, arm_dest);
                self.ins.push(Ins::Br(self.block_depth - done_depth));
            }
            self.ins.push(Ins::End);
            self.block_depth -= 1;
        }
        self.ins.push(Ins::Unreachable);
        self.ins.push(Ins::End);
        self.block_depth -= 1;

        if let Some(off) = result_slot {
            self.ins.push(Ins::LocalGet(self.fp_local));
            emit_load_scalar(&mut self.ins, match_ty, off);
        }
    }

    /// Evaluates whether `pat` matches the value stored at `base_ptr + base_offset`, binding any pattern variables
    /// and pushing an `i32` (`1` = matched, `0` = not matched) onto the WASM stack.
    #[allow(clippy::too_many_lines, reason = "exhaustive pattern matching emitter across all Core IR Pattern variants")]
    pub(super) fn emit_pattern_match(&mut self, pat: &Pattern, ty: &Type, base_ptr: u32, base_offset: u32) {
        let structs = &self.ctx.module.structs;
        let enums = &self.ctx.module.enums;
        match pat {
            Pattern::Wild => self.ins.push(Ins::I32Const(1)),
            Pattern::Binding { local, ty: bind_ty } => {
                match self.local_storage[local.0] {
                    LocalStorage::Zst => {}
                    LocalStorage::WasmLocal(wl) => {
                        self.ins.push(Ins::LocalGet(base_ptr));
                        emit_load_scalar(&mut self.ins, bind_ty, base_offset);
                        self.ins.push(Ins::LocalSet(wl));
                    }
                    LocalStorage::FrameOffset(dst_off) => {
                        let size = type_layout(bind_ty, structs, enums).size;
                        if size > 0 {
                            self.ins.push(Ins::LocalGet(self.fp_local));
                            if dst_off > 0 {
                                self.ins.push(Ins::I32Const(dst_off.cast_signed()));
                                self.ins.push(Ins::I32Add);
                            }
                            self.ins.push(Ins::LocalGet(base_ptr));
                            if base_offset > 0 {
                                self.ins.push(Ins::I32Const(base_offset.cast_signed()));
                                self.ins.push(Ins::I32Add);
                            }
                            self.ins.push(Ins::I32Const(size.cast_signed()));
                            self.ins.push(Ins::MemoryCopy { src_mem: 0, dst_mem: 0 });
                        }
                    }
                }
                self.ins.push(Ins::I32Const(1));
            }
            Pattern::Bool(expected) => {
                self.ins.push(Ins::LocalGet(base_ptr));
                emit_load_scalar(&mut self.ins, &Type::Bool, base_offset);
                self.ins.push(Ins::I32Const(i32::from(*expected)));
                self.ins.push(Ins::I32Eq);
            }
            Pattern::Char(expected) => {
                self.ins.push(Ins::LocalGet(base_ptr));
                emit_load_scalar(&mut self.ins, &Type::Char, base_offset);
                self.ins.push(Ins::I32Const((*expected as u32).cast_signed()));
                self.ins.push(Ins::I32Eq);
            }
            Pattern::Int { ty: int_ty, value } => {
                self.ins.push(Ins::LocalGet(base_ptr));
                emit_load_scalar(&mut self.ins, ty, base_offset);
                match int_ty {
                    IntType::I64 | IntType::U64 => {
                        self.ins.push(Ins::I64Const(wasm_i64(*value)));
                        self.ins.push(Ins::I64Eq);
                    }
                    IntType::I8 | IntType::U8 | IntType::I16 | IntType::U16 | IntType::I32 | IntType::U32 => {
                        self.ins.push(Ins::I32Const(wasm_i32(*value)));
                        self.ins.push(Ins::I32Eq);
                    }
                }
            }
            Pattern::IntRange { ty: int_ty, start, end, inclusive } => {
                let signed = int_ty.is_signed();
                let is_64 = matches!(int_ty, IntType::I64 | IntType::U64);
                if is_64 {
                    let v = self.alloc_i64();
                    self.ins.push(Ins::LocalGet(base_ptr));
                    emit_load_scalar(&mut self.ins, &Type::Int(*int_ty), base_offset);
                    self.ins.push(Ins::LocalTee(v));
                    self.ins.push(Ins::I64Const(wasm_i64(*start)));
                    self.ins.push(if signed {
                        Ins::I64GeS
                    } else {
                        Ins::I64GeU
                    });
                    self.ins.push(Ins::LocalGet(v));
                    self.ins.push(Ins::I64Const(wasm_i64(*end)));
                    self.ins.push(match (signed, *inclusive) {
                        (true, true) => Ins::I64LeS,
                        (true, false) => Ins::I64LtS,
                        (false, true) => Ins::I64LeU,
                        (false, false) => Ins::I64LtU,
                    });
                } else {
                    let v = self.alloc_i32();
                    self.ins.push(Ins::LocalGet(base_ptr));
                    emit_load_scalar(&mut self.ins, &Type::Int(*int_ty), base_offset);
                    self.ins.push(Ins::LocalTee(v));
                    self.ins.push(Ins::I32Const(wasm_i32(*start)));
                    self.ins.push(if signed {
                        Ins::I32GeS
                    } else {
                        Ins::I32GeU
                    });
                    self.ins.push(Ins::LocalGet(v));
                    self.ins.push(Ins::I32Const(wasm_i32(*end)));
                    self.ins.push(match (signed, *inclusive) {
                        (true, true) => Ins::I32LeS,
                        (true, false) => Ins::I32LtS,
                        (false, true) => Ins::I32LeU,
                        (false, false) => Ins::I32LtU,
                    });
                }
                self.ins.push(Ins::I32And);
            }
            Pattern::OptionNone => {
                self.ins.push(Ins::LocalGet(base_ptr));
                self.ins.push(Ins::I32Load8U(mem_arg(base_offset, 0)));
                self.ins.push(Ins::I32Eqz);
            }
            Pattern::OptionSome { inner, inner_ty } => {
                let payload_off = option_payload_offset(inner_ty, structs, enums);
                self.ins.push(Ins::LocalGet(base_ptr));
                self.ins.push(Ins::I32Load8U(mem_arg(base_offset, 0)));
                self.ins.push(Ins::If(BlockType::Result(ValType::I32)));
                self.block_depth += 1;
                self.emit_pattern_match(inner, inner_ty, base_ptr, base_offset + payload_off);
                self.ins.push(Ins::Else);
                self.ins.push(Ins::I32Const(0));
                self.ins.push(Ins::End);
                self.block_depth -= 1;
            }
            Pattern::ResultOk { inner, ok_ty, err_ty } => {
                let payload_off = result_payload_offset(ok_ty, err_ty, structs, enums);
                self.ins.push(Ins::LocalGet(base_ptr));
                self.ins.push(Ins::I32Load(mem_arg(base_offset, 2)));
                self.ins.push(Ins::I32Eqz);
                self.ins.push(Ins::If(BlockType::Result(ValType::I32)));
                self.block_depth += 1;
                self.emit_pattern_match(inner, ok_ty, base_ptr, base_offset + payload_off);
                self.ins.push(Ins::Else);
                self.ins.push(Ins::I32Const(0));
                self.ins.push(Ins::End);
                self.block_depth -= 1;
            }
            Pattern::ResultErr { inner, ok_ty, err_ty } => {
                let payload_off = result_payload_offset(ok_ty, err_ty, structs, enums);
                self.ins.push(Ins::LocalGet(base_ptr));
                self.ins.push(Ins::I32Load(mem_arg(base_offset, 2)));
                self.ins.push(Ins::I32Const(1));
                self.ins.push(Ins::I32Eq);
                self.ins.push(Ins::If(BlockType::Result(ValType::I32)));
                self.block_depth += 1;
                self.emit_pattern_match(inner, err_ty, base_ptr, base_offset + payload_off);
                self.ins.push(Ins::Else);
                self.ins.push(Ins::I32Const(0));
                self.ins.push(Ins::End);
                self.block_depth -= 1;
            }
            Pattern::AnsweredYes { inner, inner_ty } => {
                let payload_off = answered_payload_offset(inner_ty, structs, enums);
                self.ins.push(Ins::LocalGet(base_ptr));
                self.ins.push(Ins::I32Load(mem_arg(base_offset, 2)));
                self.ins.push(Ins::I32Eqz);
                self.ins.push(Ins::If(BlockType::Result(ValType::I32)));
                self.block_depth += 1;
                self.emit_pattern_match(inner, inner_ty, base_ptr, base_offset + payload_off);
                self.ins.push(Ins::Else);
                self.ins.push(Ins::I32Const(0));
                self.ins.push(Ins::End);
                self.block_depth -= 1;
            }
            Pattern::AnsweredNo => {
                self.ins.push(Ins::LocalGet(base_ptr));
                self.ins.push(Ins::I32Load(mem_arg(base_offset, 2)));
                self.ins.push(Ins::I32Const(1));
                self.ins.push(Ins::I32Eq);
            }
            Pattern::EnumVariant { enum_id, variant, fields } => {
                let layout = enum_layout(*enum_id, structs, enums);
                let vdef = &enums[enum_id.0].variants[*variant];
                self.ins.push(Ins::LocalGet(base_ptr));
                self.ins.push(Ins::I32Load(mem_arg(base_offset, 2)));
                self.ins.push(Ins::I32Const(i32::try_from(*variant).unwrap_or(0)));
                self.ins.push(Ins::I32Eq);
                if !fields.is_empty() {
                    self.ins.push(Ins::If(BlockType::Result(ValType::I32)));
                    self.block_depth += 1;
                    self.ins.push(Ins::I32Const(1));
                    for (fidx, fpat) in fields {
                        let foff = layout.variant_field_offsets[*variant][*fidx];
                        let fty = &vdef.fields[*fidx].ty;
                        self.ins.push(Ins::If(BlockType::Result(ValType::I32)));
                        self.block_depth += 1;
                        self.emit_pattern_match(fpat, fty, base_ptr, base_offset + foff);
                        self.ins.push(Ins::Else);
                        self.ins.push(Ins::I32Const(0));
                        self.ins.push(Ins::End);
                        self.block_depth -= 1;
                    }
                    self.ins.push(Ins::Else);
                    self.ins.push(Ins::I32Const(0));
                    self.ins.push(Ins::End);
                    self.block_depth -= 1;
                }
            }
            Pattern::Struct { struct_id, fields } => {
                let layout = struct_layout(*struct_id, structs, enums);
                let sdef = &structs[struct_id.0];
                self.ins.push(Ins::I32Const(1));
                for (fidx, fpat) in fields {
                    let foff = layout.field_offsets[*fidx];
                    let fty = &sdef.fields[*fidx].ty;
                    self.ins.push(Ins::If(BlockType::Result(ValType::I32)));
                    self.block_depth += 1;
                    self.emit_pattern_match(fpat, fty, base_ptr, base_offset + foff);
                    self.ins.push(Ins::Else);
                    self.ins.push(Ins::I32Const(0));
                    self.ins.push(Ins::End);
                    self.block_depth -= 1;
                }
            }
            Pattern::Tuple { elems, elem_tys } => {
                let layout = tuple_layout(elem_tys, structs, enums);
                self.ins.push(Ins::I32Const(1));
                for ((epat, ety), &eoff) in elems.iter().zip(elem_tys).zip(&layout.field_offsets) {
                    self.ins.push(Ins::If(BlockType::Result(ValType::I32)));
                    self.block_depth += 1;
                    self.emit_pattern_match(epat, ety, base_ptr, base_offset + eoff);
                    self.ins.push(Ins::Else);
                    self.ins.push(Ins::I32Const(0));
                    self.ins.push(Ins::End);
                    self.block_depth -= 1;
                }
            }
            Pattern::Or(cases) => {
                self.ins.push(Ins::I32Const(0));
                for case in cases {
                    self.ins.push(Ins::If(BlockType::Result(ValType::I32)));
                    self.block_depth += 1;
                    self.ins.push(Ins::I32Const(1));
                    self.ins.push(Ins::Else);
                    self.emit_pattern_match(case, ty, base_ptr, base_offset);
                    self.ins.push(Ins::End);
                    self.block_depth -= 1;
                }
            }
        }
    }

    pub(super) fn emit_try(&mut self, inner: &Expr, kind: &TryKind, ok_ty: &Type, dest: Dest) {
        let structs = &self.ctx.module.structs;
        let enums = &self.ctx.module.enums;
        match kind {
            TryKind::Option { inner_ty } => {
                let opt_ty = Type::Option(Box::new(inner_ty.clone()));
                let lay = type_layout(&opt_ty, structs, enums);
                let off = self.alloc_frame(lay.size, lay.align);
                let fp = self.fp_local;
                self.emit_expr(inner, &opt_ty, Dest::Ptr { base_local: fp, offset: off });
                self.ins.push(Ins::LocalGet(fp));
                self.ins.push(Ins::I32Load8U(mem_arg(off, 0)));
                self.ins.push(Ins::I32Eqz);
                self.ins.push(Ins::If(BlockType::Empty));
                self.block_depth += 1;
                if let Some(sret) = self.sret_param {
                    self.ins.push(Ins::LocalGet(sret));
                    self.ins.push(Ins::I32Const(0));
                    self.ins.push(Ins::I32Store8(mem_arg(0, 0)));
                }
                self.ins.push(Ins::Br(self.block_depth));
                self.ins.push(Ins::End);
                self.block_depth -= 1;

                let payload_off = option_payload_offset(inner_ty, structs, enums);
                self.copy_frame_value_to_dest(off + payload_off, ok_ty, dest);
            }
            TryKind::ResultSameErr { ok_ty: res_ok, err_ty } => {
                let res_ty = Type::Result { ok: Box::new(res_ok.clone()), err: Box::new(err_ty.clone()) };
                let lay = type_layout(&res_ty, structs, enums);
                let off = self.alloc_frame(lay.size, lay.align);
                let fp = self.fp_local;
                self.emit_expr(inner, &res_ty, Dest::Ptr { base_local: fp, offset: off });
                let payload_off = result_payload_offset(res_ok, err_ty, structs, enums);

                self.ins.push(Ins::LocalGet(fp));
                self.ins.push(Ins::I32Load(mem_arg(off, 2)));
                self.ins.push(Ins::If(BlockType::Empty));
                self.block_depth += 1;
                if let Some(sret) = self.sret_param {
                    let Type::Result { ok: fn_ok, err: fn_err } = &self.func.ret_ty else {
                        self.ins.push(Ins::Unreachable);
                        return;
                    };
                    let ret_payload_off = result_payload_offset(fn_ok, fn_err, structs, enums);
                    let err_size = type_layout(err_ty, structs, enums).size;
                    self.ins.push(Ins::LocalGet(sret));
                    self.ins.push(Ins::I32Const(1));
                    self.ins.push(Ins::I32Store(mem_arg(0, 2)));
                    if err_size > 0 {
                        self.ins.push(Ins::LocalGet(sret));
                        self.ins.push(Ins::I32Const(ret_payload_off.cast_signed()));
                        self.ins.push(Ins::I32Add);
                        self.ins.push(Ins::LocalGet(fp));
                        self.ins.push(Ins::I32Const((off + payload_off).cast_signed()));
                        self.ins.push(Ins::I32Add);
                        self.ins.push(Ins::I32Const(err_size.cast_signed()));
                        self.ins.push(Ins::MemoryCopy { src_mem: 0, dst_mem: 0 });
                    }
                }
                self.ins.push(Ins::Br(self.block_depth));
                self.ins.push(Ins::End);
                self.block_depth -= 1;

                self.copy_frame_value_to_dest(off + payload_off, ok_ty, dest);
            }
        }
    }

    pub(super) fn copy_frame_value_to_dest(&mut self, src_off: u32, ty: &Type, dest: Dest) {
        let structs = &self.ctx.module.structs;
        let enums = &self.ctx.module.enums;
        match dest {
            Dest::Discard => {}
            Dest::Stack => {
                if scalar_val_type(ty).is_some() {
                    self.ins.push(Ins::LocalGet(self.fp_local));
                    emit_load_scalar(&mut self.ins, ty, src_off);
                }
            }
            Dest::Ptr { base_local, offset } => {
                let size = type_layout(ty, structs, enums).size;
                if size > 0 {
                    self.ins.push(Ins::LocalGet(base_local));
                    if offset > 0 {
                        self.ins.push(Ins::I32Const(offset.cast_signed()));
                        self.ins.push(Ins::I32Add);
                    }
                    self.ins.push(Ins::LocalGet(self.fp_local));
                    if src_off > 0 {
                        self.ins.push(Ins::I32Const(src_off.cast_signed()));
                        self.ins.push(Ins::I32Add);
                    }
                    self.ins.push(Ins::I32Const(size.cast_signed()));
                    self.ins.push(Ins::MemoryCopy { src_mem: 0, dst_mem: 0 });
                }
            }
        }
    }
}
