//! Core IR value expression emitter: literals, operators, calls, aggregates, and control flow (ADR-0066).

use super::{Dest, FnEmitter, LocalStorage, LoopFrame, wasm_f32, wasm_i32, wasm_i64};
use crate::check::types::{
    enum_layout, is_wasm_scalar, option_payload_offset, result_payload_offset, scalar_val_type, struct_layout,
    tuple_layout, type_layout,
};
use crate::emit::layout::{ScratchLocals, emit_load_scalar, emit_store_scalar, mem_arg};
use crate::emit::ops::{emit_binary, emit_cast, emit_float_method, emit_int_method, emit_unary};
use crate::ir::{BinOp, Expr, FloatType, IntMethod, IntType, LogicalOp, Type};
use std::mem;
use wasm_encoder::{BlockType, Instruction as Ins, ValType};

impl FnEmitter<'_, '_> {
    #[allow(clippy::too_many_lines, reason = "exhaustive emission across all Core IR Expr variants")]
    pub(super) fn emit_expr(&mut self, expr: &Expr, ty: &Type, dest: Dest) {
        let structs = &self.ctx.module.structs;
        let enums = &self.ctx.module.enums;
        let is_scalar = scalar_val_type(ty).is_some();

        // For scalar expressions targeting Ptr, emit onto Stack and store into Ptr.
        if is_scalar
            && let Dest::Ptr { base_local, offset } = dest
            && !matches!(expr, Expr::Block(_) | Expr::If { .. } | Expr::Match { .. } | Expr::LoopExpr { .. })
        {
            self.ins.push(Ins::LocalGet(base_local));
            self.emit_expr(expr, ty, Dest::Stack);
            emit_store_scalar(&mut self.ins, ty, offset);
            return;
        }

        match expr {
            Expr::Unit => {}
            Expr::Bool(b) => {
                if !matches!(dest, Dest::Discard) {
                    self.ins.push(Ins::I32Const(i32::from(*b)));
                }
            }
            Expr::Char(c) => {
                if !matches!(dest, Dest::Discard) {
                    self.ins.push(Ins::I32Const((*c as u32).cast_signed()));
                }
            }
            Expr::Int { ty: int_ty, value } => {
                if !matches!(dest, Dest::Discard) {
                    match int_ty {
                        IntType::I64 | IntType::U64 => self.ins.push(Ins::I64Const(wasm_i64(*value))),
                        IntType::I8 | IntType::U8 | IntType::I16 | IntType::U16 | IntType::I32 | IntType::U32 => {
                            self.ins.push(Ins::I32Const(wasm_i32(*value)));
                        }
                    }
                }
            }
            Expr::Float { ty: float_ty, value } => {
                if !matches!(dest, Dest::Discard) {
                    match float_ty {
                        FloatType::F32 => self.ins.push(Ins::F32Const(wasm_f32(*value).into())),
                        FloatType::F64 => self.ins.push(Ins::F64Const((*value).into())),
                    }
                }
            }
            Expr::StaticStr(blob) => {
                if let Dest::Ptr { base_local, offset } = dest {
                    let seg = self.ctx.first_user_data + u32::try_from(blob.0).unwrap_or(0);
                    let len = u32::try_from(self.ctx.module.passive_data[blob.0].len()).unwrap_or(0);
                    self.ins.push(Ins::LocalGet(base_local));
                    self.ins.push(Ins::I32Const(seg.cast_signed()));
                    self.ins.push(Ins::I32Store(mem_arg(offset, 2)));
                    self.ins.push(Ins::LocalGet(base_local));
                    self.ins.push(Ins::I32Const(len.cast_signed()));
                    self.ins.push(Ins::I32Store(mem_arg(offset + 4, 2)));
                }
            }
            Expr::Load(place) => {
                if matches!(dest, Dest::Discard) {
                    return;
                }
                if place.projections.is_empty() {
                    match self.local_storage[place.base.0] {
                        LocalStorage::Zst => {}
                        LocalStorage::WasmLocal(wl) => {
                            self.ins.push(Ins::LocalGet(wl));
                        }
                        LocalStorage::FrameOffset(off) => {
                            if is_scalar {
                                self.ins.push(Ins::LocalGet(self.fp_local));
                                emit_load_scalar(&mut self.ins, &place.ty, off);
                            } else if let Dest::Ptr { base_local, offset } = dest {
                                let size = type_layout(&place.ty, structs, enums).size;
                                if size > 0 {
                                    self.ins.push(Ins::LocalGet(base_local));
                                    if offset > 0 {
                                        self.ins.push(Ins::I32Const(offset.cast_signed()));
                                        self.ins.push(Ins::I32Add);
                                    }
                                    self.ins.push(Ins::LocalGet(self.fp_local));
                                    if off > 0 {
                                        self.ins.push(Ins::I32Const(off.cast_signed()));
                                        self.ins.push(Ins::I32Add);
                                    }
                                    self.ins.push(Ins::I32Const(size.cast_signed()));
                                    self.ins.push(Ins::MemoryCopy { src_mem: 0, dst_mem: 0 });
                                }
                            }
                        }
                    }
                } else {
                    let addr = self.emit_place_addr(place);
                    if is_scalar {
                        self.ins.push(Ins::LocalGet(addr));
                        emit_load_scalar(&mut self.ins, &place.ty, 0);
                    } else if let Dest::Ptr { base_local, offset } = dest {
                        let size = type_layout(&place.ty, structs, enums).size;
                        if size > 0 {
                            self.ins.push(Ins::LocalGet(base_local));
                            if offset > 0 {
                                self.ins.push(Ins::I32Const(offset.cast_signed()));
                                self.ins.push(Ins::I32Add);
                            }
                            self.ins.push(Ins::LocalGet(addr));
                            self.ins.push(Ins::I32Const(size.cast_signed()));
                            self.ins.push(Ins::MemoryCopy { src_mem: 0, dst_mem: 0 });
                        }
                    }
                }
            }
            Expr::AddrOf { place, .. } => {
                if !matches!(dest, Dest::Discard) {
                    let addr = self.emit_place_addr(place);
                    self.ins.push(Ins::LocalGet(addr));
                }
            }
            Expr::Unary { op, expr: inner, ty: op_ty } => {
                self.emit_expr(inner, op_ty, Dest::Stack);
                let mut ins = mem::take(&mut self.ins);
                emit_unary(&mut ins, self, *op, op_ty);
                self.ins = ins;
                if matches!(dest, Dest::Discard) {
                    self.ins.push(Ins::Drop);
                }
            }
            Expr::Binary { op, lhs, rhs, operand_ty, rhs_ty, .. } => {
                if *operand_ty == Type::ActorRef && matches!(op, BinOp::Eq | BinOp::Ne) {
                    let a_off = self.alloc_frame(16, 8);
                    let b_off = self.alloc_frame(16, 8);
                    let fp = self.fp_local;
                    self.emit_expr(lhs, &Type::ActorRef, Dest::Ptr { base_local: fp, offset: a_off });
                    self.emit_expr(rhs, &Type::ActorRef, Dest::Ptr { base_local: fp, offset: b_off });
                    self.ins.push(Ins::LocalGet(fp));
                    self.ins.push(Ins::I64Load(mem_arg(a_off, 3)));
                    self.ins.push(Ins::LocalGet(fp));
                    self.ins.push(Ins::I64Load(mem_arg(b_off, 3)));
                    self.ins.push(Ins::I64Eq);
                    self.ins.push(Ins::LocalGet(fp));
                    self.ins.push(Ins::I64Load(mem_arg(a_off + 8, 3)));
                    self.ins.push(Ins::LocalGet(fp));
                    self.ins.push(Ins::I64Load(mem_arg(b_off + 8, 3)));
                    self.ins.push(Ins::I64Eq);
                    self.ins.push(Ins::I32And);
                    if matches!(op, BinOp::Ne) {
                        self.ins.push(Ins::I32Eqz);
                    }
                    if matches!(dest, Dest::Discard) {
                        self.ins.push(Ins::Drop);
                    }
                    return;
                }
                self.emit_expr(lhs, operand_ty, Dest::Stack);
                self.emit_expr(rhs, rhs_ty, Dest::Stack);
                let mut ins = mem::take(&mut self.ins);
                emit_binary(&mut ins, self, *op, operand_ty, rhs_ty);
                self.ins = ins;
                if matches!(dest, Dest::Discard) {
                    self.ins.push(Ins::Drop);
                }
            }
            Expr::Logical { op, lhs, rhs } => {
                self.emit_expr(lhs, &Type::Bool, Dest::Stack);
                match op {
                    LogicalOp::And => {
                        self.ins.push(Ins::If(BlockType::Result(ValType::I32)));
                        self.block_depth += 1;
                        self.emit_expr(rhs, &Type::Bool, Dest::Stack);
                        self.ins.push(Ins::Else);
                        self.ins.push(Ins::I32Const(0));
                        self.ins.push(Ins::End);
                        self.block_depth -= 1;
                    }
                    LogicalOp::Or => {
                        self.ins.push(Ins::If(BlockType::Result(ValType::I32)));
                        self.block_depth += 1;
                        self.ins.push(Ins::I32Const(1));
                        self.ins.push(Ins::Else);
                        self.emit_expr(rhs, &Type::Bool, Dest::Stack);
                        self.ins.push(Ins::End);
                        self.block_depth -= 1;
                    }
                }
                if matches!(dest, Dest::Discard) {
                    self.ins.push(Ins::Drop);
                }
            }
            Expr::Cast { expr: inner, from, to } => {
                self.emit_expr(inner, from, Dest::Stack);
                emit_cast(&mut self.ins, from, to);
                if matches!(dest, Dest::Discard) {
                    self.ins.push(Ins::Drop);
                }
            }
            Expr::IntMethod { method, receiver, args, ty: int_ty, .. } => {
                let it = Type::Int(*int_ty);
                self.emit_expr(receiver, &it, Dest::Stack);
                for arg in args {
                    let arg_ty = if matches!(method, IntMethod::WrappingShl | IntMethod::WrappingShr) {
                        Type::Int(IntType::U32)
                    } else {
                        it.clone()
                    };
                    self.emit_expr(arg, &arg_ty, Dest::Stack);
                }
                let mut ins = mem::take(&mut self.ins);
                emit_int_method(&mut ins, self, *method, *int_ty);
                self.ins = ins;
                if matches!(dest, Dest::Discard) {
                    self.ins.push(Ins::Drop);
                }
            }
            Expr::FloatMethod { method, receiver, args, ty: float_ty, .. } => {
                let ft = Type::Float(*float_ty);
                self.emit_expr(receiver, &ft, Dest::Stack);
                for arg in args {
                    self.emit_expr(arg, &ft, Dest::Stack);
                }
                let rt = self.ctx.rt;
                let mut ins = mem::take(&mut self.ins);
                let param_cnt = self.param_wasm_count;
                let extra = &mut self.extra_locals;
                let mut alloc_val = |vt: ValType| {
                    let idx = param_cnt + u32::try_from(extra.len()).unwrap_or(0);
                    extra.push(vt);
                    idx
                };
                emit_float_method(&mut ins, &mut alloc_val, rt, *method, *float_ty);
                self.ins = ins;
                if matches!(dest, Dest::Discard) {
                    self.ins.push(Ins::Drop);
                }
            }
            Expr::StructLit { struct_id, fields } => {
                let layout = struct_layout(*struct_id, structs, enums);
                let field_defs = &structs[struct_id.0].fields;
                for ((fexpr, fdef), &foff) in fields.iter().zip(field_defs).zip(&layout.field_offsets) {
                    let fdest = match dest {
                        Dest::Ptr { base_local, offset } => Dest::Ptr { base_local, offset: offset + foff },
                        Dest::Discard | Dest::Stack => Dest::Discard,
                    };
                    self.emit_expr(fexpr, &fdef.ty, fdest);
                }
            }
            Expr::TupleLit { elems, ty: tup_ty } => {
                let Type::Tuple(elem_tys) = tup_ty else {
                    self.ins.push(Ins::Unreachable);
                    return;
                };
                let layout = tuple_layout(elem_tys, structs, enums);
                for ((eexpr, ety), &eoff) in elems.iter().zip(elem_tys).zip(&layout.field_offsets) {
                    let edest = match dest {
                        Dest::Ptr { base_local, offset } => Dest::Ptr { base_local, offset: offset + eoff },
                        Dest::Discard | Dest::Stack => Dest::Discard,
                    };
                    self.emit_expr(eexpr, ety, edest);
                }
            }
            Expr::EnumLit { enum_id, variant, fields } => {
                let layout = enum_layout(*enum_id, structs, enums);
                let vdef = &enums[enum_id.0].variants[*variant];
                if let Dest::Ptr { base_local, offset } = dest {
                    self.ins.push(Ins::LocalGet(base_local));
                    self.ins.push(Ins::I32Const(i32::try_from(*variant).unwrap_or(0)));
                    self.ins.push(Ins::I32Store(mem_arg(offset, 2)));
                }
                for ((fexpr, fdef), &foff) in
                    fields.iter().zip(&vdef.fields).zip(&layout.variant_field_offsets[*variant])
                {
                    let fdest = match dest {
                        Dest::Ptr { base_local, offset } => Dest::Ptr { base_local, offset: offset + foff },
                        Dest::Discard | Dest::Stack => Dest::Discard,
                    };
                    self.emit_expr(fexpr, &fdef.ty, fdest);
                }
            }
            Expr::OptionNone { .. } => {
                if let Dest::Ptr { base_local, offset } = dest {
                    self.ins.push(Ins::LocalGet(base_local));
                    self.ins.push(Ins::I32Const(0));
                    self.ins.push(Ins::I32Store8(mem_arg(offset, 0)));
                }
            }
            Expr::OptionSome { value, inner_ty } => {
                let payload_off = option_payload_offset(inner_ty, structs, enums);
                if let Dest::Ptr { base_local, offset } = dest {
                    self.ins.push(Ins::LocalGet(base_local));
                    self.ins.push(Ins::I32Const(1));
                    self.ins.push(Ins::I32Store8(mem_arg(offset, 0)));
                    self.emit_expr(value, inner_ty, Dest::Ptr { base_local, offset: offset + payload_off });
                } else {
                    self.emit_expr(value, inner_ty, Dest::Discard);
                }
            }
            Expr::ResultOk { value, ok_ty, err_ty } => {
                let payload_off = result_payload_offset(ok_ty, err_ty, structs, enums);
                if let Dest::Ptr { base_local, offset } = dest {
                    self.ins.push(Ins::LocalGet(base_local));
                    self.ins.push(Ins::I32Const(0));
                    self.ins.push(Ins::I32Store(mem_arg(offset, 2)));
                    self.emit_expr(value, ok_ty, Dest::Ptr { base_local, offset: offset + payload_off });
                } else {
                    self.emit_expr(value, ok_ty, Dest::Discard);
                }
            }
            Expr::ResultErr { error, ok_ty, err_ty } => {
                let payload_off = result_payload_offset(ok_ty, err_ty, structs, enums);
                if let Dest::Ptr { base_local, offset } = dest {
                    self.ins.push(Ins::LocalGet(base_local));
                    self.ins.push(Ins::I32Const(1));
                    self.ins.push(Ins::I32Store(mem_arg(offset, 2)));
                    self.emit_expr(error, err_ty, Dest::Ptr { base_local, offset: offset + payload_off });
                } else {
                    self.emit_expr(error, err_ty, Dest::Discard);
                }
            }
            Expr::Call { func: callee_id, args, ret_ty } => {
                let callee = &self.ctx.module.functions[callee_id.0];
                let ret_lay = type_layout(ret_ty, structs, enums);
                let ret_is_sret = !is_wasm_scalar(ret_ty) && ret_lay.size > 0;

                // Evaluate aggregate args into frame slots first so nested calls never clobber the stack.
                let mut arg_locals: Vec<Option<u32>> = Vec::with_capacity(args.len());
                for (arg_expr, param_decl) in args.iter().zip(callee.locals.iter().take(callee.param_count)) {
                    let pty = &param_decl.ty;
                    if let Some(vt) = scalar_val_type(pty) {
                        let tmp = self.alloc_wasm_local(vt);
                        self.emit_expr(arg_expr, pty, Dest::Stack);
                        self.ins.push(Ins::LocalSet(tmp));
                        arg_locals.push(Some(tmp));
                    } else {
                        let play = type_layout(pty, structs, enums);
                        if play.size > 0 {
                            let off = self.alloc_frame(play.size, play.align);
                            let fp = self.fp_local;
                            self.emit_expr(arg_expr, pty, Dest::Ptr { base_local: fp, offset: off });
                            let ptr_tmp = self.alloc_i32();
                            self.ins.push(Ins::LocalGet(fp));
                            if off > 0 {
                                self.ins.push(Ins::I32Const(off.cast_signed()));
                                self.ins.push(Ins::I32Add);
                            }
                            self.ins.push(Ins::LocalSet(ptr_tmp));
                            arg_locals.push(Some(ptr_tmp));
                        } else {
                            self.emit_expr(arg_expr, pty, Dest::Discard);
                            arg_locals.push(None);
                        }
                    }
                }

                if ret_is_sret {
                    match dest {
                        Dest::Ptr { base_local, offset } => {
                            self.ins.push(Ins::LocalGet(base_local));
                            if offset > 0 {
                                self.ins.push(Ins::I32Const(offset.cast_signed()));
                                self.ins.push(Ins::I32Add);
                            }
                        }
                        Dest::Discard | Dest::Stack => {
                            let off = self.alloc_frame(ret_lay.size, ret_lay.align);
                            self.ins.push(Ins::LocalGet(self.fp_local));
                            if off > 0 {
                                self.ins.push(Ins::I32Const(off.cast_signed()));
                                self.ins.push(Ins::I32Add);
                            }
                        }
                    }
                }
                for loc in arg_locals.into_iter().flatten() {
                    self.ins.push(Ins::LocalGet(loc));
                }
                self.ins.push(Ins::Call(self.ctx.wasm_func_index(*callee_id)));
                if !ret_is_sret && scalar_val_type(ret_ty).is_some() && matches!(dest, Dest::Discard) {
                    self.ins.push(Ins::Drop);
                }
            }
            Expr::Block(block) => self.emit_block(block, dest),
            Expr::If { cond, then_branch, else_branch, ty: if_ty } => {
                self.emit_expr(cond, &Type::Bool, Dest::Stack);
                let result_vt = match dest {
                    Dest::Stack => scalar_val_type(if_ty),
                    Dest::Discard | Dest::Ptr { .. } => None,
                };
                let btype = result_vt.map_or(BlockType::Empty, BlockType::Result);
                self.ins.push(Ins::If(btype));
                self.block_depth += 1;
                self.emit_block(then_branch, dest);
                if let Some(else_blk) = else_branch {
                    self.ins.push(Ins::Else);
                    self.emit_block(else_blk, dest);
                }
                self.ins.push(Ins::End);
                self.block_depth -= 1;
            }
            Expr::Match { scrutinee, scrutinee_ty, arms, ty: match_ty } => {
                self.emit_match(scrutinee, scrutinee_ty, arms, match_ty, dest);
            }
            Expr::Try { expr: inner, kind, ok_ty } => {
                self.emit_try(inner, kind, ok_ty, dest);
            }
            Expr::LoopExpr { label, body, ty: loop_ty } => {
                let (res_local, inner_dest) = match dest {
                    Dest::Stack => {
                        if let Some(vt) = scalar_val_type(loop_ty) {
                            let lay = type_layout(loop_ty, structs, enums);
                            let off = self.alloc_frame(lay.size, lay.align);
                            let fp = self.fp_local;
                            (Some((vt, off)), Dest::Ptr { base_local: fp, offset: off })
                        } else {
                            (None, Dest::Discard)
                        }
                    }
                    other => (None, other),
                };

                self.ins.push(Ins::Block(BlockType::Empty));
                self.block_depth += 1;
                let break_depth = self.block_depth;
                self.ins.push(Ins::Loop(BlockType::Empty));
                self.block_depth += 1;
                let continue_depth = self.block_depth;

                self.loops.push(LoopFrame {
                    id: *label,
                    break_depth,
                    continue_depth,
                    break_dest: inner_dest,
                    break_ty: loop_ty.clone(),
                });
                self.emit_block(body, Dest::Discard);
                self.loops.pop();

                self.ins.push(Ins::Br(0));
                self.ins.push(Ins::End);
                self.block_depth -= 1;
                self.ins.push(Ins::End);
                self.block_depth -= 1;

                if let Some((_, off)) = res_local {
                    self.ins.push(Ins::LocalGet(self.fp_local));
                    emit_load_scalar(&mut self.ins, loop_ty, off);
                }
            }
            Expr::TurnCall(op) => self.emit_turn_op(op, dest),
        }
    }
}
