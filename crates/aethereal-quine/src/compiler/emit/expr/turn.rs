//! Actor runtime effect (`TurnOp`) and schema-evolving `quine_rt_old_field` emitters (ADR-0066).

use super::{Dest, FnEmitter};
use crate::check::types::{option_payload_offset, result_payload_offset, scalar_val_type, type_layout};
use crate::emit::layout::{
    ScratchLocals, emit_wire_decode_from_slice, emit_wire_encode_to_buf, mem_arg, wire_max_bytes,
};
use crate::ir::{DataBlobId, Expr, IntType, TurnOp, Type};
use std::mem;
use wasm_encoder::{BlockType, Instruction as Ins};

impl FnEmitter<'_, '_> {
    /// Materializes passive data blob `blob` into a temporary frame buffer, returning `(ptr_local, len)`.
    pub(super) fn materialize_blob(&mut self, blob: DataBlobId) -> (u32, u32) {
        let seg = self.ctx.first_user_data + u32::try_from(blob.0).unwrap_or(0);
        let len = u32::try_from(self.ctx.module.passive_data[blob.0].len()).unwrap_or(0);
        let ptr = self.alloc_i32();
        if len == 0 {
            self.ins.push(Ins::I32Const(0));
            self.ins.push(Ins::LocalSet(ptr));
            return (ptr, 0);
        }
        let off = self.alloc_frame(len, 1);
        self.ins.push(Ins::LocalGet(self.fp_local));
        if off > 0 {
            self.ins.push(Ins::I32Const(off.cast_signed()));
            self.ins.push(Ins::I32Add);
        }
        self.ins.push(Ins::LocalTee(ptr));
        self.ins.push(Ins::I32Const(0));
        self.ins.push(Ins::I32Const(len.cast_signed()));
        self.ins.push(Ins::MemoryInit { mem: 0, data_index: seg });
        (ptr, len)
    }

    #[allow(clippy::too_many_lines, reason = "exhaustive emission across all Core IR TurnOp variants")]
    pub(super) fn emit_turn_op(&mut self, op: &TurnOp, dest: Dest) {
        let rt = self.ctx.rt;
        let structs = &self.ctx.module.structs;
        let enums = &self.ctx.module.enums;
        match op {
            TurnOp::Log { level, msg } => {
                self.emit_expr(level, &Type::Level, Dest::Stack);
                let lvl = self.alloc_i32();
                self.ins.push(Ins::LocalSet(lvl));
                let Expr::StaticStr(blob) = &**msg else {
                    self.ins.push(Ins::Unreachable);
                    return;
                };
                let (ptr, len) = self.materialize_blob(*blob);
                self.ins.push(Ins::LocalGet(lvl));
                self.ins.push(Ins::LocalGet(ptr));
                self.ins.push(Ins::I32Const(len.cast_signed()));
                self.ins.push(Ins::Call(rt.log));
            }
            TurnOp::Now => {
                self.ins.push(Ins::Call(rt.now));
                if matches!(dest, Dest::Discard) {
                    self.ins.push(Ins::Drop);
                }
            }
            TurnOp::WallTime => {
                self.ins.push(Ins::Call(rt.wall_time));
                if matches!(dest, Dest::Discard) {
                    self.ins.push(Ins::Drop);
                }
            }
            TurnOp::Me => {
                if let Dest::Ptr { base_local, offset } = dest {
                    self.ins.push(Ins::LocalGet(base_local));
                    if offset > 0 {
                        self.ins.push(Ins::I32Const(offset.cast_signed()));
                        self.ins.push(Ins::I32Add);
                    }
                    self.ins.push(Ins::Call(rt.me));
                }
            }
            TurnOp::Source => {
                if let Dest::Ptr { base_local, offset } = dest {
                    self.ins.push(Ins::LocalGet(base_local));
                    if offset > 0 {
                        self.ins.push(Ins::I32Const(offset.cast_signed()));
                        self.ins.push(Ins::I32Add);
                    }
                    self.ins.push(Ins::Call(rt.source));
                }
            }
            TurnOp::Close => self.ins.push(Ins::Call(rt.close)),
            TurnOp::Watch { target } => {
                let off = self.alloc_frame(16, 8);
                let fp = self.fp_local;
                self.emit_expr(target, &Type::ActorRef, Dest::Ptr { base_local: fp, offset: off });
                self.ins.push(Ins::LocalGet(fp));
                self.ins.push(Ins::I64Load(mem_arg(off, 3)));
                self.ins.push(Ins::LocalGet(fp));
                self.ins.push(Ins::I64Load(mem_arg(off + 8, 3)));
                self.ins.push(Ins::Call(rt.watch));
            }
            TurnOp::Subscribe { stage_kind_id } => {
                self.ins.push(Ins::I64Const(stage_kind_id.cast_signed()));
                self.ins.push(Ins::Call(rt.subscribe_raw));
            }
            TurnOp::Unsubscribe { stage_kind_id } => {
                self.ins.push(Ins::I64Const(stage_kind_id.cast_signed()));
                self.ins.push(Ins::Call(rt.unsubscribe_raw));
            }
            TurnOp::Resolve { path } => {
                let Expr::StaticStr(blob) = &**path else {
                    self.ins.push(Ins::Unreachable);
                    return;
                };
                let (ptr, len) = self.materialize_blob(*blob);
                let out_off = self.alloc_frame(16, 8);
                let fp = self.fp_local;
                self.ins.push(Ins::LocalGet(ptr));
                self.ins.push(Ins::I32Const(len.cast_signed()));
                self.ins.push(Ins::LocalGet(fp));
                if out_off > 0 {
                    self.ins.push(Ins::I32Const(out_off.cast_signed()));
                    self.ins.push(Ins::I32Add);
                }
                self.ins.push(Ins::Call(rt.resolve));
                let found = self.alloc_i32();
                self.ins.push(Ins::LocalSet(found));
                if let Dest::Ptr { base_local, offset } = dest {
                    let payload_off = option_payload_offset(&Type::ActorRef, structs, enums);
                    self.ins.push(Ins::LocalGet(base_local));
                    self.ins.push(Ins::LocalGet(found));
                    self.ins.push(Ins::I32Store8(mem_arg(offset, 0)));
                    self.ins.push(Ins::LocalGet(found));
                    self.ins.push(Ins::If(BlockType::Empty));
                    self.ins.push(Ins::LocalGet(base_local));
                    self.ins.push(Ins::I32Const((offset + payload_off).cast_signed()));
                    self.ins.push(Ins::I32Add);
                    self.ins.push(Ins::LocalGet(fp));
                    if out_off > 0 {
                        self.ins.push(Ins::I32Const(out_off.cast_signed()));
                        self.ins.push(Ins::I32Add);
                    }
                    self.ins.push(Ins::I32Const(16));
                    self.ins.push(Ins::MemoryCopy { src_mem: 0, dst_mem: 0 });
                    self.ins.push(Ins::End);
                }
            }
            TurnOp::Send { target, kind_id, msg, msg_ty } => {
                let target_off = self.alloc_frame(16, 8);
                let fp = self.fp_local;
                self.emit_expr(target, &Type::ActorRef, Dest::Ptr { base_local: fp, offset: target_off });
                let (buf_ptr, buf_len) = self.encode_expr_to_frame(msg, msg_ty);
                self.ins.push(Ins::LocalGet(fp));
                self.ins.push(Ins::I64Load(mem_arg(target_off, 3)));
                self.ins.push(Ins::LocalGet(fp));
                self.ins.push(Ins::I64Load(mem_arg(target_off + 8, 3)));
                self.ins.push(Ins::I64Const(kind_id.cast_signed()));
                self.ins.push(Ins::LocalGet(buf_ptr));
                self.ins.push(Ins::LocalGet(buf_len));
                self.ins.push(Ins::Call(rt.send_raw));
                self.store_unit_result_from_status(dest);
            }
            TurnOp::Ask { target, kind_id, req, req_ty, answer_kind_id, ctx, ctx_ty, due_nanos } => {
                let target_off = self.alloc_frame(16, 8);
                let fp = self.fp_local;
                self.emit_expr(target, &Type::ActorRef, Dest::Ptr { base_local: fp, offset: target_off });
                let (req_ptr, req_len) = self.encode_expr_to_frame(req, req_ty);
                let (ctx_ptr, ctx_len) = self.encode_expr_to_frame(ctx, ctx_ty);
                let due_loc = self.alloc_i64();
                if let Some(due_expr) = due_nanos {
                    self.emit_expr(due_expr, &Type::Int(IntType::U64), Dest::Stack);
                } else {
                    self.ins.push(Ins::I64Const(0));
                }
                self.ins.push(Ins::LocalSet(due_loc));
                self.ins.push(Ins::LocalGet(fp));
                self.ins.push(Ins::I64Load(mem_arg(target_off, 3)));
                self.ins.push(Ins::LocalGet(fp));
                self.ins.push(Ins::I64Load(mem_arg(target_off + 8, 3)));
                self.ins.push(Ins::I64Const(kind_id.cast_signed()));
                self.ins.push(Ins::LocalGet(req_ptr));
                self.ins.push(Ins::LocalGet(req_len));
                self.ins.push(Ins::I64Const(answer_kind_id.cast_signed()));
                self.ins.push(Ins::LocalGet(ctx_ptr));
                self.ins.push(Ins::LocalGet(ctx_len));
                self.ins.push(Ins::LocalGet(due_loc));
                self.ins.push(Ins::Call(rt.ask_raw));
                self.store_unit_result_from_status(dest);
            }
            TurnOp::Hold { answer_kind_id, .. } => {
                if let Dest::Ptr { base_local, offset } = dest {
                    self.ins.push(Ins::I64Const(answer_kind_id.cast_signed()));
                    self.ins.push(Ins::LocalGet(base_local));
                    if offset > 0 {
                        self.ins.push(Ins::I32Const(offset.cast_signed()));
                        self.ins.push(Ins::I32Add);
                    }
                    self.ins.push(Ins::Call(rt.hold_raw));
                    self.ins.push(Ins::Drop);
                }
            }
            TurnOp::Answer { held, answer_kind_id, reply, reply_ty } => {
                let held_off = self.alloc_frame(40, 8);
                let fp = self.fp_local;
                self.emit_expr(
                    held,
                    &Type::Held(Box::new(reply_ty.clone())),
                    Dest::Ptr { base_local: fp, offset: held_off },
                );
                let (rep_ptr, rep_len) = self.encode_expr_to_frame(reply, reply_ty);
                for delta in [0u32, 8, 16, 24, 32] {
                    self.ins.push(Ins::LocalGet(fp));
                    self.ins.push(Ins::I64Load(mem_arg(held_off + delta, 3)));
                }
                self.ins.push(Ins::I64Const(answer_kind_id.cast_signed()));
                self.ins.push(Ins::LocalGet(rep_ptr));
                self.ins.push(Ins::LocalGet(rep_len));
                self.ins.push(Ins::Call(rt.answer_raw));
                self.store_unit_result_from_status(dest);
            }
            TurnOp::FaultBare { kind_id } => {
                if let Dest::Ptr { base_local, offset } = dest {
                    self.ins.push(Ins::LocalGet(base_local));
                    self.ins.push(Ins::I64Const(kind_id.cast_signed()));
                    self.ins.push(Ins::I64Store(mem_arg(offset, 3)));
                    self.ins.push(Ins::LocalGet(base_local));
                    self.ins.push(Ins::I32Const(0));
                    self.ins.push(Ins::I32Store(mem_arg(offset + 8, 2)));
                    self.ins.push(Ins::LocalGet(base_local));
                    self.ins.push(Ins::I32Const(0));
                    self.ins.push(Ins::I32Store(mem_arg(offset + 12, 2)));
                }
            }
            TurnOp::FaultOf { kind_id, payload, payload_ty } => {
                let (buf_ptr, buf_len) = self.encode_expr_to_frame(payload, payload_ty);
                // Record immediately into LAST_FAULT via quine_rt_set_fault? No, copy into heap so Fault can return
                // past frame dealloc, OR record kind_id + heap ptr!
                let heap_ptr = self.alloc_i32();
                self.ins.push(Ins::LocalGet(buf_len));
                self.ins.push(Ins::If(BlockType::Empty));
                self.ins.push(Ins::LocalGet(buf_len));
                self.ins.push(Ins::I32Const(1));
                self.ins.push(Ins::Call(rt.alloc));
                self.ins.push(Ins::LocalTee(heap_ptr));
                self.ins.push(Ins::LocalGet(buf_ptr));
                self.ins.push(Ins::LocalGet(buf_len));
                self.ins.push(Ins::MemoryCopy { src_mem: 0, dst_mem: 0 });
                self.ins.push(Ins::Else);
                self.ins.push(Ins::I32Const(0));
                self.ins.push(Ins::LocalSet(heap_ptr));
                self.ins.push(Ins::End);
                if let Dest::Ptr { base_local, offset } = dest {
                    self.ins.push(Ins::LocalGet(base_local));
                    self.ins.push(Ins::I64Const(kind_id.cast_signed()));
                    self.ins.push(Ins::I64Store(mem_arg(offset, 3)));
                    self.ins.push(Ins::LocalGet(base_local));
                    self.ins.push(Ins::LocalGet(heap_ptr));
                    self.ins.push(Ins::I32Store(mem_arg(offset + 8, 2)));
                    self.ins.push(Ins::LocalGet(base_local));
                    self.ins.push(Ins::LocalGet(buf_len));
                    self.ins.push(Ins::I32Store(mem_arg(offset + 12, 2)));
                }
            }
            TurnOp::TakeOverErrorMissing { blob } => {
                let seg = self.ctx.first_user_data + u32::try_from(blob.0).unwrap_or(0);
                let len = u32::try_from(self.ctx.module.passive_data[blob.0].len()).unwrap_or(0);
                if let Dest::Ptr { base_local, offset } = dest {
                    self.ins.push(Ins::LocalGet(base_local));
                    self.ins.push(Ins::I32Const(seg.cast_signed()));
                    self.ins.push(Ins::I32Store(mem_arg(offset, 2)));
                    self.ins.push(Ins::LocalGet(base_local));
                    self.ins.push(Ins::I32Const(len.cast_signed()));
                    self.ins.push(Ins::I32Store(mem_arg(offset + 4, 2)));
                }
            }
            TurnOp::TakeOverErrorUnwritten => {
                if let Dest::Ptr { base_local, offset } = dest {
                    self.ins.push(Ins::LocalGet(base_local));
                    self.ins.push(Ins::I32Const(0));
                    self.ins.push(Ins::I32Store(mem_arg(offset, 2)));
                    self.ins.push(Ins::LocalGet(base_local));
                    self.ins.push(Ins::I32Const(0));
                    self.ins.push(Ins::I32Store(mem_arg(offset + 4, 2)));
                }
            }
            TurnOp::OldField { name_blob, field_ty, .. } => {
                self.emit_old_field(*name_blob, field_ty, dest);
            }
            TurnOp::TimeNanos(inner) => {
                self.emit_expr(inner, &Type::Time, dest);
            }
            TurnOp::WallTimeMillis(inner) => {
                self.emit_expr(inner, &Type::WallTime, dest);
            }
            TurnOp::EndedActor(inner) => {
                let off = self.alloc_frame(24, 8);
                let fp = self.fp_local;
                self.emit_expr(inner, &Type::Ended, Dest::Ptr { base_local: fp, offset: off });
                self.copy_frame_value_to_dest(off, &Type::ActorRef, dest);
            }
            TurnOp::EndedIsClosed(inner) => self.emit_ended_how_eq(inner, 0, dest),
            TurnOp::EndedIsFailed(inner) => self.emit_ended_how_eq(inner, 1, dest),
            TurnOp::EndedIsEarlier(inner) => self.emit_ended_how_eq(inner, 2, dest),
            TurnOp::OptionIsSome { opt, inner_ty } => {
                let opt_ty = Type::Option(Box::new(inner_ty.clone()));
                let lay = type_layout(&opt_ty, structs, enums);
                let off = self.alloc_frame(lay.size, lay.align);
                let fp = self.fp_local;
                self.emit_expr(opt, &opt_ty, Dest::Ptr { base_local: fp, offset: off });
                if !matches!(dest, Dest::Discard) {
                    self.ins.push(Ins::LocalGet(fp));
                    self.ins.push(Ins::I32Load8U(mem_arg(off, 0)));
                    self.ins.push(Ins::I32Const(0));
                    self.ins.push(Ins::I32Ne);
                }
            }
            TurnOp::OptionIsNone { opt, inner_ty } => {
                let opt_ty = Type::Option(Box::new(inner_ty.clone()));
                let lay = type_layout(&opt_ty, structs, enums);
                let off = self.alloc_frame(lay.size, lay.align);
                let fp = self.fp_local;
                self.emit_expr(opt, &opt_ty, Dest::Ptr { base_local: fp, offset: off });
                if !matches!(dest, Dest::Discard) {
                    self.ins.push(Ins::LocalGet(fp));
                    self.ins.push(Ins::I32Load8U(mem_arg(off, 0)));
                    self.ins.push(Ins::I32Eqz);
                }
            }
            TurnOp::OptionUnwrapOr { opt, default, inner_ty } => {
                let opt_ty = Type::Option(Box::new(inner_ty.clone()));
                let lay = type_layout(&opt_ty, structs, enums);
                let off = self.alloc_frame(lay.size, lay.align);
                let fp = self.fp_local;
                self.emit_expr(opt, &opt_ty, Dest::Ptr { base_local: fp, offset: off });
                let payload_off = option_payload_offset(inner_ty, structs, enums);
                let result_vt = match dest {
                    Dest::Stack => scalar_val_type(inner_ty),
                    Dest::Discard | Dest::Ptr { .. } => None,
                };
                self.ins.push(Ins::LocalGet(fp));
                self.ins.push(Ins::I32Load8U(mem_arg(off, 0)));
                self.ins.push(Ins::If(result_vt.map_or(BlockType::Empty, BlockType::Result)));
                self.block_depth += 1;
                self.copy_frame_value_to_dest(off + payload_off, inner_ty, dest);
                self.ins.push(Ins::Else);
                self.emit_expr(default, inner_ty, dest);
                self.ins.push(Ins::End);
                self.block_depth -= 1;
            }
            TurnOp::ResultIsOk { res, ok_ty, err_ty } => {
                let res_ty = Type::Result { ok: Box::new(ok_ty.clone()), err: Box::new(err_ty.clone()) };
                let lay = type_layout(&res_ty, structs, enums);
                let off = self.alloc_frame(lay.size, lay.align);
                let fp = self.fp_local;
                self.emit_expr(res, &res_ty, Dest::Ptr { base_local: fp, offset: off });
                if !matches!(dest, Dest::Discard) {
                    self.ins.push(Ins::LocalGet(fp));
                    self.ins.push(Ins::I32Load(mem_arg(off, 2)));
                    self.ins.push(Ins::I32Eqz);
                }
            }
            TurnOp::ResultIsErr { res, ok_ty, err_ty } => {
                let res_ty = Type::Result { ok: Box::new(ok_ty.clone()), err: Box::new(err_ty.clone()) };
                let lay = type_layout(&res_ty, structs, enums);
                let off = self.alloc_frame(lay.size, lay.align);
                let fp = self.fp_local;
                self.emit_expr(res, &res_ty, Dest::Ptr { base_local: fp, offset: off });
                if !matches!(dest, Dest::Discard) {
                    self.ins.push(Ins::LocalGet(fp));
                    self.ins.push(Ins::I32Load(mem_arg(off, 2)));
                    self.ins.push(Ins::I32Const(0));
                    self.ins.push(Ins::I32Ne);
                }
            }
            TurnOp::ResultUnwrapOr { res, default, ok_ty, err_ty } => {
                let res_ty = Type::Result { ok: Box::new(ok_ty.clone()), err: Box::new(err_ty.clone()) };
                let lay = type_layout(&res_ty, structs, enums);
                let off = self.alloc_frame(lay.size, lay.align);
                let fp = self.fp_local;
                self.emit_expr(res, &res_ty, Dest::Ptr { base_local: fp, offset: off });
                let payload_off = result_payload_offset(ok_ty, err_ty, structs, enums);
                let result_vt = match dest {
                    Dest::Stack => scalar_val_type(ok_ty),
                    Dest::Discard | Dest::Ptr { .. } => None,
                };
                self.ins.push(Ins::LocalGet(fp));
                self.ins.push(Ins::I32Load(mem_arg(off, 2)));
                self.ins.push(Ins::I32Eqz);
                self.ins.push(Ins::If(result_vt.map_or(BlockType::Empty, BlockType::Result)));
                self.block_depth += 1;
                self.copy_frame_value_to_dest(off + payload_off, ok_ty, dest);
                self.ins.push(Ins::Else);
                self.emit_expr(default, ok_ty, dest);
                self.ins.push(Ins::End);
                self.block_depth -= 1;
            }
            TurnOp::EnumConst { value, .. } => {
                if !matches!(dest, Dest::Discard) {
                    self.ins.push(Ins::I32Const(value.cast_signed()));
                }
            }
        }
    }

    pub(super) fn emit_ended_how_eq(&mut self, inner: &Expr, expected_how: i32, dest: Dest) {
        let off = self.alloc_frame(24, 8);
        let fp = self.fp_local;
        self.emit_expr(inner, &Type::Ended, Dest::Ptr { base_local: fp, offset: off });
        if !matches!(dest, Dest::Discard) {
            self.ins.push(Ins::LocalGet(fp));
            self.ins.push(Ins::I32Load(mem_arg(off + 16, 2)));
            self.ins.push(Ins::I32Const(expected_how));
            self.ins.push(Ins::I32Eq);
        }
    }

    pub(super) fn store_unit_result_from_status(&mut self, dest: Dest) {
        let status = self.alloc_i32();
        self.ins.push(Ins::LocalSet(status));
        if let Dest::Ptr { base_local, offset } = dest {
            self.ins.push(Ins::LocalGet(base_local));
            self.ins.push(Ins::LocalGet(status));
            self.ins.push(Ins::I32Const(0));
            self.ins.push(Ins::I32Ne);
            self.ins.push(Ins::I32Store(mem_arg(offset, 2)));
            self.ins.push(Ins::LocalGet(status));
            self.ins.push(Ins::If(BlockType::Empty));
            let payload_off =
                result_payload_offset(&Type::Unit, &Type::Fault, &self.ctx.module.structs, &self.ctx.module.enums);
            self.ins.push(Ins::LocalGet(base_local));
            self.ins.push(Ins::I64Const(0));
            self.ins.push(Ins::I64Store(mem_arg(offset + payload_off, 3)));
            self.ins.push(Ins::LocalGet(base_local));
            self.ins.push(Ins::I32Const(0));
            self.ins.push(Ins::I32Store(mem_arg(offset + payload_off + 8, 2)));
            self.ins.push(Ins::LocalGet(base_local));
            self.ins.push(Ins::I32Const(0));
            self.ins.push(Ins::I32Store(mem_arg(offset + payload_off + 12, 2)));
            self.ins.push(Ins::End);
        }
    }

    pub(super) fn encode_expr_to_frame(&mut self, expr: &Expr, ty: &Type) -> (u32, u32) {
        let structs = &self.ctx.module.structs;
        let enums = &self.ctx.module.enums;
        let val_lay = type_layout(ty, structs, enums);
        let max_wire = wire_max_bytes(ty, structs, enums);
        let ptr = self.alloc_i32();
        let len = self.alloc_i32();
        if max_wire == 0 {
            self.emit_expr(expr, ty, Dest::Discard);
            self.ins.push(Ins::I32Const(0));
            self.ins.push(Ins::LocalSet(ptr));
            self.ins.push(Ins::I32Const(0));
            self.ins.push(Ins::LocalSet(len));
            return (ptr, len);
        }
        let val_off = self.alloc_frame(val_lay.size, val_lay.align);
        let fp = self.fp_local;
        self.emit_expr(expr, ty, Dest::Ptr { base_local: fp, offset: val_off });

        let wire_off = self.alloc_frame(max_wire, 1);
        let cur = self.alloc_i32();
        self.ins.push(Ins::LocalGet(fp));
        if wire_off > 0 {
            self.ins.push(Ins::I32Const(wire_off.cast_signed()));
            self.ins.push(Ins::I32Add);
        }
        self.ins.push(Ins::LocalTee(ptr));
        self.ins.push(Ins::LocalSet(cur));

        let mut ins = mem::take(&mut self.ins);
        emit_wire_encode_to_buf(&mut ins, self, ty, fp, val_off, cur, structs, enums);
        self.ins = ins;

        self.ins.push(Ins::LocalGet(cur));
        self.ins.push(Ins::LocalGet(ptr));
        self.ins.push(Ins::I32Sub);
        self.ins.push(Ins::LocalSet(len));
        (ptr, len)
    }

    #[allow(
        clippy::too_many_lines,
        reason = "emits quine_rt_old_field lookup, decode, and Result<Option<T>, TakeOverError> packing"
    )]
    pub(super) fn emit_old_field(&mut self, name_blob: DataBlobId, field_ty: &Type, dest: Dest) {
        let rt = self.ctx.rt;
        let structs = &self.ctx.module.structs;
        let enums = &self.ctx.module.enums;
        let (name_ptr, name_len) = self.materialize_blob(name_blob);
        let max_wire = wire_max_bytes(field_ty, structs, enums).max(1);
        let buf_off = self.alloc_frame(max_wire, 1);
        let fp = self.fp_local;
        let buf_ptr = self.alloc_i32();
        self.ins.push(Ins::LocalGet(fp));
        if buf_off > 0 {
            self.ins.push(Ins::I32Const(buf_off.cast_signed()));
            self.ins.push(Ins::I32Add);
        }
        self.ins.push(Ins::LocalSet(buf_ptr));

        let rc = self.alloc_i32();
        self.ins.push(Ins::LocalGet(name_ptr));
        self.ins.push(Ins::I32Const(name_len.cast_signed()));
        self.ins.push(Ins::LocalGet(buf_ptr));
        self.ins.push(Ins::I32Const(max_wire.cast_signed()));
        self.ins.push(Ins::Call(rt.old_field));
        self.ins.push(Ins::LocalSet(rc));

        let Dest::Ptr { base_local, offset } = dest else {
            return;
        };
        let opt_ty = Type::Option(Box::new(field_ty.clone()));
        let res_payload_off = result_payload_offset(&opt_ty, &Type::TakeOverError, structs, enums);
        let opt_payload_off = option_payload_offset(field_ty, structs, enums);

        // rc >= 0 -> Ok(Some(decoded)); rc == -1 -> Ok(None); rc < -1 -> Err(TakeOverError)
        self.ins.push(Ins::LocalGet(rc));
        self.ins.push(Ins::I32Const(0));
        self.ins.push(Ins::I32GeS);
        self.ins.push(Ins::If(BlockType::Empty));
        self.block_depth += 1;

        let cur = self.alloc_i32();
        let end = self.alloc_i32();
        self.ins.push(Ins::LocalGet(buf_ptr));
        self.ins.push(Ins::LocalSet(cur));
        self.ins.push(Ins::LocalGet(buf_ptr));
        self.ins.push(Ins::LocalGet(rc));
        self.ins.push(Ins::I32Add);
        self.ins.push(Ins::LocalSet(end));

        // Decode into Ok(Some(field)); on decode failure fall into Err(TakeOverError).
        self.ins.push(Ins::Block(BlockType::Empty));
        self.block_depth += 1;
        self.ins.push(Ins::Block(BlockType::Empty));
        self.block_depth += 1;
        let mut ins = mem::take(&mut self.ins);
        emit_wire_decode_from_slice(
            &mut ins,
            self,
            field_ty,
            base_local,
            offset + res_payload_off + opt_payload_off,
            cur,
            end,
            structs,
            enums,
            0,
        );
        self.ins = ins;
        self.ins.push(Ins::LocalGet(cur));
        self.ins.push(Ins::LocalGet(end));
        self.ins.push(Ins::I32Ne);
        self.ins.push(Ins::BrIf(0));
        // Success: Result::Ok (0) + Option::Some (1)
        self.ins.push(Ins::LocalGet(base_local));
        self.ins.push(Ins::I32Const(0));
        self.ins.push(Ins::I32Store(mem_arg(offset, 2)));
        self.ins.push(Ins::LocalGet(base_local));
        self.ins.push(Ins::I32Const(1));
        self.ins.push(Ins::I32Store8(mem_arg(offset + res_payload_off, 0)));
        self.ins.push(Ins::Br(1));
        self.ins.push(Ins::End);
        self.block_depth -= 1;
        // Decode failed: Result::Err (1) + zero TakeOverError
        self.ins.push(Ins::LocalGet(base_local));
        self.ins.push(Ins::I32Const(1));
        self.ins.push(Ins::I32Store(mem_arg(offset, 2)));
        self.ins.push(Ins::LocalGet(base_local));
        self.ins.push(Ins::I32Const(0));
        self.ins.push(Ins::I32Store(mem_arg(offset + res_payload_off, 2)));
        self.ins.push(Ins::LocalGet(base_local));
        self.ins.push(Ins::I32Const(0));
        self.ins.push(Ins::I32Store(mem_arg(offset + res_payload_off + 4, 2)));
        self.ins.push(Ins::End);
        self.block_depth -= 1;

        self.ins.push(Ins::Else);
        self.ins.push(Ins::LocalGet(rc));
        self.ins.push(Ins::I32Const(-1));
        self.ins.push(Ins::I32Eq);
        self.ins.push(Ins::If(BlockType::Empty));
        // Absent -> Ok(None)
        self.ins.push(Ins::LocalGet(base_local));
        self.ins.push(Ins::I32Const(0));
        self.ins.push(Ins::I32Store(mem_arg(offset, 2)));
        self.ins.push(Ins::LocalGet(base_local));
        self.ins.push(Ins::I32Const(0));
        self.ins.push(Ins::I32Store8(mem_arg(offset + res_payload_off, 0)));
        self.ins.push(Ins::Else);
        // Mismatch / TooSmall -> Err(TakeOverError)
        self.ins.push(Ins::LocalGet(base_local));
        self.ins.push(Ins::I32Const(1));
        self.ins.push(Ins::I32Store(mem_arg(offset, 2)));
        self.ins.push(Ins::LocalGet(base_local));
        self.ins.push(Ins::I32Const(0));
        self.ins.push(Ins::I32Store(mem_arg(offset + res_payload_off, 2)));
        self.ins.push(Ins::LocalGet(base_local));
        self.ins.push(Ins::I32Const(0));
        self.ins.push(Ins::I32Store(mem_arg(offset + res_payload_off + 4, 2)));
        self.ins.push(Ins::End);

        self.ins.push(Ins::End);
        self.block_depth -= 1;
    }
}
