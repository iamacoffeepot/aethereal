//! Actor ABI wrapper emitters bridging `aethereal-quine-runtime` callbacks to compiled user functions (ADR-0066).

use crate::check::types::{
    answered_payload_offset, is_wasm_scalar, result_payload_offset, scalar_val_type, tuple_layout, type_layout,
};
use crate::emit::EmitContext;
use crate::emit::layout::{
    ScratchLocals, emit_load_scalar, emit_wire_decode_from_reader, emit_wire_decode_from_slice,
    emit_wire_encode_to_buf, emit_wire_encode_to_writer, mem_arg, wire_max_bytes,
};
use crate::ir::{ActorHandlerKind, ActorIr, FuncId, Type};
use crate::splice::{RuntimeExports, SplicedActor};
use std::mem;
use wasm_encoder::{BlockType, Function, Instruction as Ins, ValType};

const ITEM_MAIL: i32 = 0;
const ITEM_ENDED: i32 = 1;
const ITEM_ANSWER: i32 = 2;
const ITEM_UNANSWERED: i32 = 3;

struct WrapperBuilder {
    param_count: u32,
    extra_locals: Vec<ValType>,
    ins: Vec<Ins<'static>>,
}

impl WrapperBuilder {
    const fn new(param_count: u32) -> Self {
        Self { param_count, extra_locals: Vec::new(), ins: Vec::new() }
    }

    fn finish(self) -> Function {
        let mut f = Function::new_with_locals_types(self.extra_locals);
        for inst in &self.ins {
            f.instruction(inst);
        }
        f.instruction(&Ins::End);
        f
    }
}

impl ScratchLocals for WrapperBuilder {
    fn alloc_i32(&mut self) -> u32 {
        let idx = self.param_count + u32::try_from(self.extra_locals.len()).unwrap_or(0);
        self.extra_locals.push(ValType::I32);
        idx
    }

    fn alloc_i64(&mut self) -> u32 {
        let idx = self.param_count + u32::try_from(self.extra_locals.len()).unwrap_or(0);
        self.extra_locals.push(ValType::I64);
        idx
    }
}

/// Emits all runtime hook wrappers for one [`ActorIr`] and returns its [`SplicedActor`] binding.
pub fn emit_actor(ctx: &mut EmitContext<'_>, actor: &ActorIr) -> SplicedActor {
    let state_ty = Type::Struct(actor.struct_id);
    let state_layout = type_layout(&state_ty, &ctx.module.structs, &ctx.module.enums);
    let owner = ctx.module.structs[actor.struct_id.0].name.clone();

    let begin_fn = emit_begin_wrapper(ctx, actor, &state_ty);
    let begin_idx = ctx.push_function(
        vec![ValType::I32, ValType::I32, ValType::I32],
        vec![ValType::I32],
        begin_fn,
        format!("{owner}::__quine_begin"),
        true,
    );

    let turn_fn = emit_turn_wrapper(ctx, actor);
    let turn_idx = ctx.push_function(
        vec![ValType::I32, ValType::I32, ValType::I32, ValType::I64, ValType::I32, ValType::I32],
        vec![ValType::I32],
        turn_fn,
        format!("{owner}::__quine_turn"),
        true,
    );

    let end_idx = actor.end_func.map(|end_func| {
        let body = emit_end_wrapper(ctx, end_func, &state_ty);
        ctx.push_function(
            vec![ValType::I32, ValType::I32, ValType::I32],
            vec![ValType::I32],
            body,
            format!("{owner}::__quine_end"),
            true,
        )
    });

    let encode_fn = emit_encode_state_wrapper(ctx, &state_ty);
    let encode_idx = ctx.push_function(
        vec![ValType::I32, ValType::I32],
        vec![ValType::I32],
        encode_fn,
        format!("{owner}::__quine_encode_state"),
        true,
    );

    let decode_fn = emit_decode_state_wrapper(ctx, &state_ty);
    let decode_idx = ctx.push_function(
        vec![ValType::I32],
        vec![ValType::I32],
        decode_fn,
        format!("{owner}::__quine_decode_state"),
        true,
    );

    let drop_fn = emit_drop_state_wrapper(ctx, state_layout.size, state_layout.align);
    let drop_idx = ctx.push_function(vec![ValType::I32], vec![], drop_fn, format!("{owner}::__quine_drop_state"), true);

    let upgrade_idx = actor.upgrade_func.map(|up_fn| {
        let body = emit_upgrade_wrapper(ctx, up_fn);
        ctx.push_function(vec![ValType::I32], vec![ValType::I32], body, format!("{owner}::__quine_upgrade"), true)
    });

    let take_over_idx = actor.take_over_func.map(|to_fn| {
        let body = emit_take_over_wrapper(ctx, to_fn, &state_ty);
        ctx.push_function(vec![], vec![ValType::I32], body, format!("{owner}::__quine_take_over"), true)
    });

    SplicedActor {
        declared: actor.declared.clone(),
        state_size: state_layout.size,
        state_align: state_layout.align.max(1),
        begin: Some(begin_idx),
        turn: Some(turn_idx),
        end: end_idx,
        encode_state: Some(encode_idx),
        decode_state: Some(decode_idx),
        drop_state: Some(drop_idx),
        upgrade: upgrade_idx,
        take_over: take_over_idx,
    }
}

/// Emits `(ctx: i32, cfg_ptr: i32, cfg_len: i32) -> state_ptr: i32`.
#[allow(clippy::too_many_lines, reason = "decodes config, invokes user begin, copies state or records fault")]
fn emit_begin_wrapper(ctx: &EmitContext<'_>, actor: &ActorIr, state_ty: &Type) -> Function {
    let rt = ctx.rt;
    let structs = &ctx.module.structs;
    let enums = &ctx.module.enums;
    let mut b = WrapperBuilder::new(3);
    let cfg_lay = type_layout(&actor.config_ty, structs, enums);
    let state_lay = type_layout(state_ty, structs, enums);
    let res_ty = Type::Result { ok: Box::new(state_ty.clone()), err: Box::new(Type::Fault) };
    let res_lay = type_layout(&res_ty, structs, enums);
    let res_payload_off = result_payload_offset(state_ty, &Type::Fault, structs, enums);

    let cfg_buf = b.alloc_i32();
    let res_buf = b.alloc_i32();
    let state_ptr = b.alloc_i32();
    let cur = b.alloc_i32();
    let end = b.alloc_i32();
    let decode_failed = b.alloc_i32();

    // Decode config from (param 1, param 2).
    if cfg_lay.size > 0 {
        b.ins.push(Ins::I32Const(cfg_lay.size.cast_signed()));
        b.ins.push(Ins::I32Const(cfg_lay.align.max(1).cast_signed()));
        b.ins.push(Ins::Call(rt.alloc));
        b.ins.push(Ins::LocalSet(cfg_buf));
    }
    b.ins.push(Ins::LocalGet(1));
    b.ins.push(Ins::LocalSet(cur));
    b.ins.push(Ins::LocalGet(1));
    b.ins.push(Ins::LocalGet(2));
    b.ins.push(Ins::I32Add);
    b.ins.push(Ins::LocalSet(end));
    b.ins.push(Ins::I32Const(1));
    b.ins.push(Ins::LocalSet(decode_failed));

    b.ins.push(Ins::Block(BlockType::Empty));
    let mut ins = mem::take(&mut b.ins);
    emit_wire_decode_from_slice(&mut ins, &mut b, &actor.config_ty, cfg_buf, 0, cur, end, structs, enums, 0);
    b.ins = ins;
    b.ins.push(Ins::LocalGet(cur));
    b.ins.push(Ins::LocalGet(end));
    b.ins.push(Ins::I32Ne);
    b.ins.push(Ins::BrIf(0));
    b.ins.push(Ins::I32Const(0));
    b.ins.push(Ins::LocalSet(decode_failed));
    b.ins.push(Ins::End);

    b.ins.push(Ins::LocalGet(decode_failed));
    b.ins.push(Ins::If(BlockType::Empty));
    if cfg_lay.size > 0 {
        b.ins.push(Ins::LocalGet(cfg_buf));
        b.ins.push(Ins::I32Const(cfg_lay.size.cast_signed()));
        b.ins.push(Ins::I32Const(cfg_lay.align.max(1).cast_signed()));
        b.ins.push(Ins::Call(rt.dealloc));
    }
    b.ins.push(Ins::I64Const(0));
    b.ins.push(Ins::I32Const(0));
    b.ins.push(Ins::I32Const(0));
    b.ins.push(Ins::Call(rt.set_fault));
    b.ins.push(Ins::I32Const(0));
    b.ins.push(Ins::Return);
    b.ins.push(Ins::End);

    // Call user begin(sret = res_buf, cfg)
    b.ins.push(Ins::I32Const(res_lay.size.cast_signed()));
    b.ins.push(Ins::I32Const(res_lay.align.max(1).cast_signed()));
    b.ins.push(Ins::Call(rt.alloc));
    b.ins.push(Ins::LocalTee(res_buf));
    if scalar_val_type(&actor.config_ty).is_some() {
        b.ins.push(Ins::LocalGet(cfg_buf));
        emit_load_scalar(&mut b.ins, &actor.config_ty, 0);
    } else if cfg_lay.size > 0 {
        b.ins.push(Ins::LocalGet(cfg_buf));
    }
    b.ins.push(Ins::Call(ctx.wasm_func_index(actor.begin_func)));

    if cfg_lay.size > 0 {
        b.ins.push(Ins::LocalGet(cfg_buf));
        b.ins.push(Ins::I32Const(cfg_lay.size.cast_signed()));
        b.ins.push(Ins::I32Const(cfg_lay.align.max(1).cast_signed()));
        b.ins.push(Ins::Call(rt.dealloc));
    }

    // Check Result tag: 0 = Ok(state), 1 = Err(fault)
    b.ins.push(Ins::LocalGet(res_buf));
    b.ins.push(Ins::I32Load(mem_arg(0, 2)));
    b.ins.push(Ins::I32Eqz);
    b.ins.push(Ins::If(BlockType::Empty));
    if state_lay.size > 0 {
        b.ins.push(Ins::I32Const(state_lay.size.cast_signed()));
        b.ins.push(Ins::I32Const(state_lay.align.max(1).cast_signed()));
        b.ins.push(Ins::Call(rt.alloc));
        b.ins.push(Ins::LocalTee(state_ptr));
        b.ins.push(Ins::LocalGet(res_buf));
        b.ins.push(Ins::I32Const(res_payload_off.cast_signed()));
        b.ins.push(Ins::I32Add);
        b.ins.push(Ins::I32Const(state_lay.size.cast_signed()));
        b.ins.push(Ins::MemoryCopy { src_mem: 0, dst_mem: 0 });
    } else {
        b.ins.push(Ins::I32Const(0));
        b.ins.push(Ins::LocalSet(state_ptr));
    }
    b.ins.push(Ins::Else);
    emit_record_fault_from_mem(&mut b, rt, res_buf, res_payload_off);
    b.ins.push(Ins::I32Const(0));
    b.ins.push(Ins::LocalSet(state_ptr));
    b.ins.push(Ins::End);

    b.ins.push(Ins::LocalGet(res_buf));
    b.ins.push(Ins::I32Const(res_lay.size.cast_signed()));
    b.ins.push(Ins::I32Const(res_lay.align.max(1).cast_signed()));
    b.ins.push(Ins::Call(rt.dealloc));
    b.ins.push(Ins::LocalGet(state_ptr));
    b.finish()
}

/// Emits `(ctx: i32, state_ptr: i32, item_tag: i32, kind_id: i64, payload_ptr: i32, payload_len: i32) -> status: i32`.
fn emit_turn_wrapper(ctx: &EmitContext<'_>, actor: &ActorIr) -> Function {
    let rt = ctx.rt;
    let structs = &ctx.module.structs;
    let enums = &ctx.module.enums;
    let mut b = WrapperBuilder::new(6);

    for handler in &actor.handlers {
        match &handler.kind {
            ActorHandlerKind::Request { mail_kind_id, mail_ty, answer_kind_id, answer_ty, returns_later } => {
                b.ins.push(Ins::LocalGet(2));
                b.ins.push(Ins::I32Const(ITEM_MAIL));
                b.ins.push(Ins::I32Eq);
                b.ins.push(Ins::LocalGet(3));
                b.ins.push(Ins::I64Const(mail_kind_id.cast_signed()));
                b.ins.push(Ins::I64Eq);
                b.ins.push(Ins::I32And);
                b.ins.push(Ins::If(BlockType::Empty));
                emit_dispatch_mail_handler(
                    &mut b,
                    ctx,
                    handler.func,
                    mail_ty,
                    Some((*answer_kind_id, answer_ty, *returns_later)),
                );
                b.ins.push(Ins::End);
            }
            ActorHandlerKind::Tell { mail_kind_id, mail_ty } => {
                b.ins.push(Ins::LocalGet(2));
                b.ins.push(Ins::I32Const(ITEM_MAIL));
                b.ins.push(Ins::I32Eq);
                b.ins.push(Ins::LocalGet(3));
                b.ins.push(Ins::I64Const(mail_kind_id.cast_signed()));
                b.ins.push(Ins::I64Eq);
                b.ins.push(Ins::I32And);
                b.ins.push(Ins::If(BlockType::Empty));
                emit_dispatch_mail_handler(&mut b, ctx, handler.func, mail_ty, None);
                b.ins.push(Ins::End);
            }
            ActorHandlerKind::On { stage_kind_id, stage_ty } => {
                b.ins.push(Ins::LocalGet(2));
                b.ins.push(Ins::I32Const(ITEM_MAIL));
                b.ins.push(Ins::I32Eq);
                b.ins.push(Ins::LocalGet(3));
                b.ins.push(Ins::I64Const(stage_kind_id.cast_signed()));
                b.ins.push(Ins::I64Eq);
                b.ins.push(Ins::I32And);
                b.ins.push(Ins::If(BlockType::Empty));
                emit_dispatch_mail_handler(&mut b, ctx, handler.func, stage_ty, None);
                b.ins.push(Ins::End);
            }
            ActorHandlerKind::Answer { answer_kind_id, answer_ty, ctx_ty } => {
                b.ins.push(Ins::LocalGet(2));
                b.ins.push(Ins::I32Const(ITEM_ANSWER));
                b.ins.push(Ins::I32Eq);
                b.ins.push(Ins::LocalGet(2));
                b.ins.push(Ins::I32Const(ITEM_UNANSWERED));
                b.ins.push(Ins::I32Eq);
                b.ins.push(Ins::I32Or);
                b.ins.push(Ins::LocalGet(3));
                b.ins.push(Ins::I64Const(answer_kind_id.cast_signed()));
                b.ins.push(Ins::I64Eq);
                b.ins.push(Ins::I32And);
                b.ins.push(Ins::If(BlockType::Empty));
                emit_dispatch_answer_handler(&mut b, ctx, handler.func, answer_ty, ctx_ty);
                b.ins.push(Ins::End);
            }
            ActorHandlerKind::Ended => {
                b.ins.push(Ins::LocalGet(2));
                b.ins.push(Ins::I32Const(ITEM_ENDED));
                b.ins.push(Ins::I32Eq);
                b.ins.push(Ins::If(BlockType::Empty));
                emit_dispatch_mail_handler(&mut b, ctx, handler.func, &Type::Ended, None);
                b.ins.push(Ins::End);
            }
            ActorHandlerKind::Others => {
                let res_ty = Type::Result { ok: Box::new(Type::Unit), err: Box::new(Type::Fault) };
                let res_lay = type_layout(&res_ty, structs, enums);
                let res_payload_off = result_payload_offset(&Type::Unit, &Type::Fault, structs, enums);
                let res_buf = b.alloc_i32();
                b.ins.push(Ins::I32Const(res_lay.size.cast_signed()));
                b.ins.push(Ins::I32Const(res_lay.align.max(1).cast_signed()));
                b.ins.push(Ins::Call(rt.alloc));
                b.ins.push(Ins::LocalTee(res_buf));
                b.ins.push(Ins::LocalGet(1));
                b.ins.push(Ins::Call(ctx.wasm_func_index(handler.func)));
                emit_finish_unit_result(&mut b, rt, res_buf, res_lay.size, res_lay.align, res_payload_off);
            }
        }
    }

    b.ins.push(Ins::I32Const(0));
    b.finish()
}

#[allow(clippy::too_many_lines, reason = "decodes mail payload, invokes handler, encodes reply or records fault")]
fn emit_dispatch_mail_handler(
    b: &mut WrapperBuilder,
    ctx: &EmitContext<'_>,
    handler_fn: FuncId,
    mail_ty: &Type,
    request_reply: Option<(u64, &Type, bool)>,
) {
    let rt = ctx.rt;
    let structs = &ctx.module.structs;
    let enums = &ctx.module.enums;
    let mail_lay = type_layout(mail_ty, structs, enums);
    let ok_ty = request_reply.map_or(Type::Unit, |(_, ans, _)| ans.clone());
    let res_ty = Type::Result { ok: Box::new(ok_ty.clone()), err: Box::new(Type::Fault) };
    let res_lay = type_layout(&res_ty, structs, enums);
    let res_payload_off = result_payload_offset(&ok_ty, &Type::Fault, structs, enums);

    let mail_buf = b.alloc_i32();
    let cur = b.alloc_i32();
    let end = b.alloc_i32();
    let decode_failed = b.alloc_i32();
    let res_buf = b.alloc_i32();

    if mail_lay.size > 0 {
        b.ins.push(Ins::I32Const(mail_lay.size.cast_signed()));
        b.ins.push(Ins::I32Const(mail_lay.align.max(1).cast_signed()));
        b.ins.push(Ins::Call(rt.alloc));
        b.ins.push(Ins::LocalSet(mail_buf));
    }
    b.ins.push(Ins::LocalGet(4));
    b.ins.push(Ins::LocalSet(cur));
    b.ins.push(Ins::LocalGet(4));
    b.ins.push(Ins::LocalGet(5));
    b.ins.push(Ins::I32Add);
    b.ins.push(Ins::LocalSet(end));
    b.ins.push(Ins::I32Const(1));
    b.ins.push(Ins::LocalSet(decode_failed));

    b.ins.push(Ins::Block(BlockType::Empty));
    let mut ins = mem::take(&mut b.ins);
    emit_wire_decode_from_slice(&mut ins, b, mail_ty, mail_buf, 0, cur, end, structs, enums, 0);
    b.ins = ins;
    if !matches!(mail_ty, Type::Ended) {
        b.ins.push(Ins::LocalGet(cur));
        b.ins.push(Ins::LocalGet(end));
        b.ins.push(Ins::I32Ne);
        b.ins.push(Ins::BrIf(0));
    }
    b.ins.push(Ins::I32Const(0));
    b.ins.push(Ins::LocalSet(decode_failed));
    b.ins.push(Ins::End);

    b.ins.push(Ins::LocalGet(decode_failed));
    b.ins.push(Ins::If(BlockType::Empty));
    if mail_lay.size > 0 {
        b.ins.push(Ins::LocalGet(mail_buf));
        b.ins.push(Ins::I32Const(mail_lay.size.cast_signed()));
        b.ins.push(Ins::I32Const(mail_lay.align.max(1).cast_signed()));
        b.ins.push(Ins::Call(rt.dealloc));
    }
    b.ins.push(Ins::I64Const(0));
    b.ins.push(Ins::I32Const(0));
    b.ins.push(Ins::I32Const(0));
    b.ins.push(Ins::Call(rt.set_fault));
    b.ins.push(Ins::I32Const(1));
    b.ins.push(Ins::Return);
    b.ins.push(Ins::End);

    b.ins.push(Ins::I32Const(res_lay.size.cast_signed()));
    b.ins.push(Ins::I32Const(res_lay.align.max(1).cast_signed()));
    b.ins.push(Ins::Call(rt.alloc));
    b.ins.push(Ins::LocalTee(res_buf));
    b.ins.push(Ins::LocalGet(1));
    if scalar_val_type(mail_ty).is_some() {
        b.ins.push(Ins::LocalGet(mail_buf));
        emit_load_scalar(&mut b.ins, mail_ty, 0);
    } else if mail_lay.size > 0 {
        b.ins.push(Ins::LocalGet(mail_buf));
    }
    b.ins.push(Ins::Call(ctx.wasm_func_index(handler_fn)));

    if mail_lay.size > 0 {
        b.ins.push(Ins::LocalGet(mail_buf));
        b.ins.push(Ins::I32Const(mail_lay.size.cast_signed()));
        b.ins.push(Ins::I32Const(mail_lay.align.max(1).cast_signed()));
        b.ins.push(Ins::Call(rt.dealloc));
    }

    if let Some((answer_kind_id, answer_ty, returns_later)) = request_reply {
        let status = b.alloc_i32();
        b.ins.push(Ins::LocalGet(res_buf));
        b.ins.push(Ins::I32Load(mem_arg(0, 2)));
        b.ins.push(Ins::I32Eqz);
        b.ins.push(Ins::If(BlockType::Empty));
        if returns_later {
            b.ins.push(Ins::I32Const(0));
            b.ins.push(Ins::LocalSet(status));
        } else {
            let max_wire = wire_max_bytes(answer_ty, structs, enums);
            if max_wire > 0 {
                let wbuf = b.alloc_i32();
                let wcur = b.alloc_i32();
                b.ins.push(Ins::I32Const(max_wire.cast_signed()));
                b.ins.push(Ins::I32Const(1));
                b.ins.push(Ins::Call(rt.alloc));
                b.ins.push(Ins::LocalTee(wbuf));
                b.ins.push(Ins::LocalSet(wcur));
                let mut ins = mem::take(&mut b.ins);
                emit_wire_encode_to_buf(&mut ins, b, answer_ty, res_buf, res_payload_off, wcur, structs, enums);
                b.ins = ins;
                b.ins.push(Ins::I64Const(answer_kind_id.cast_signed()));
                b.ins.push(Ins::LocalGet(wbuf));
                b.ins.push(Ins::LocalGet(wcur));
                b.ins.push(Ins::LocalGet(wbuf));
                b.ins.push(Ins::I32Sub);
                b.ins.push(Ins::Call(rt.reply_raw));
                b.ins.push(Ins::LocalSet(status));
                b.ins.push(Ins::LocalGet(wbuf));
                b.ins.push(Ins::I32Const(max_wire.cast_signed()));
                b.ins.push(Ins::I32Const(1));
                b.ins.push(Ins::Call(rt.dealloc));
            } else {
                b.ins.push(Ins::I64Const(answer_kind_id.cast_signed()));
                b.ins.push(Ins::I32Const(0));
                b.ins.push(Ins::I32Const(0));
                b.ins.push(Ins::Call(rt.reply_raw));
                b.ins.push(Ins::LocalSet(status));
            }
        }
        b.ins.push(Ins::Else);
        emit_record_fault_from_mem(b, rt, res_buf, res_payload_off);
        b.ins.push(Ins::I32Const(1));
        b.ins.push(Ins::LocalSet(status));
        b.ins.push(Ins::End);

        b.ins.push(Ins::LocalGet(res_buf));
        b.ins.push(Ins::I32Const(res_lay.size.cast_signed()));
        b.ins.push(Ins::I32Const(res_lay.align.max(1).cast_signed()));
        b.ins.push(Ins::Call(rt.dealloc));
        b.ins.push(Ins::LocalGet(status));
        b.ins.push(Ins::Return);
    } else {
        emit_finish_unit_result(b, rt, res_buf, res_lay.size, res_lay.align, res_payload_off);
    }
}

#[allow(clippy::too_many_lines, reason = "decodes Answered<R> and ask-context tuple and dispatches #[answer] handler")]
fn emit_dispatch_answer_handler(
    b: &mut WrapperBuilder,
    ctx: &EmitContext<'_>,
    handler_fn: FuncId,
    answer_ty: &Type,
    ctx_ty: &Type,
) {
    let rt = ctx.rt;
    let structs = &ctx.module.structs;
    let enums = &ctx.module.enums;
    let answered_ty = Type::Answered(Box::new(answer_ty.clone()));
    let tuple_elems = vec![answered_ty, ctx_ty.clone()];
    let tup_lay = tuple_layout(&tuple_elems, structs, enums);
    let ans_payload_off = answered_payload_offset(answer_ty, structs, enums);

    let tup_buf = b.alloc_i32();
    let ctx_info = b.alloc_i32();
    let cur = b.alloc_i32();
    let end = b.alloc_i32();
    let decode_failed = b.alloc_i32();

    b.ins.push(Ins::I32Const(tup_lay.size.max(1).cast_signed()));
    b.ins.push(Ins::I32Const(tup_lay.align.max(1).cast_signed()));
    b.ins.push(Ins::Call(rt.alloc));
    b.ins.push(Ins::LocalSet(tup_buf));

    b.ins.push(Ins::I32Const(8));
    b.ins.push(Ins::I32Const(4));
    b.ins.push(Ins::Call(rt.alloc));
    b.ins.push(Ins::LocalTee(ctx_info));
    b.ins.push(Ins::Call(rt.item_context));

    b.ins.push(Ins::I32Const(1));
    b.ins.push(Ins::LocalSet(decode_failed));
    b.ins.push(Ins::Block(BlockType::Empty));

    // Decode Answered<R> into tup_buf + field_offsets[0]
    let ans_off = tup_lay.field_offsets[0];
    b.ins.push(Ins::LocalGet(2));
    b.ins.push(Ins::I32Const(ITEM_ANSWER));
    b.ins.push(Ins::I32Eq);
    b.ins.push(Ins::If(BlockType::Empty));
    b.ins.push(Ins::LocalGet(tup_buf));
    b.ins.push(Ins::I32Const(0));
    b.ins.push(Ins::I32Store(mem_arg(ans_off, 2)));
    b.ins.push(Ins::LocalGet(4));
    b.ins.push(Ins::LocalSet(cur));
    b.ins.push(Ins::LocalGet(4));
    b.ins.push(Ins::LocalGet(5));
    b.ins.push(Ins::I32Add);
    b.ins.push(Ins::LocalSet(end));
    let mut ins = mem::take(&mut b.ins);
    emit_wire_decode_from_slice(
        &mut ins,
        b,
        answer_ty,
        tup_buf,
        ans_off + ans_payload_off,
        cur,
        end,
        structs,
        enums,
        1,
    );
    b.ins = ins;
    b.ins.push(Ins::Else);
    b.ins.push(Ins::LocalGet(tup_buf));
    b.ins.push(Ins::I32Const(1));
    b.ins.push(Ins::I32Store(mem_arg(ans_off, 2)));
    b.ins.push(Ins::End);

    // Decode context C into tup_buf + field_offsets[1]
    let ctx_off = tup_lay.field_offsets[1];
    b.ins.push(Ins::LocalGet(ctx_info));
    b.ins.push(Ins::I32Load(mem_arg(0, 2)));
    b.ins.push(Ins::LocalSet(cur));
    b.ins.push(Ins::LocalGet(cur));
    b.ins.push(Ins::LocalGet(ctx_info));
    b.ins.push(Ins::I32Load(mem_arg(4, 2)));
    b.ins.push(Ins::I32Add);
    b.ins.push(Ins::LocalSet(end));
    let mut ins = mem::take(&mut b.ins);
    emit_wire_decode_from_slice(&mut ins, b, ctx_ty, tup_buf, ctx_off, cur, end, structs, enums, 0);
    b.ins = ins;
    b.ins.push(Ins::I32Const(0));
    b.ins.push(Ins::LocalSet(decode_failed));
    b.ins.push(Ins::End);

    b.ins.push(Ins::LocalGet(ctx_info));
    b.ins.push(Ins::I32Const(8));
    b.ins.push(Ins::I32Const(4));
    b.ins.push(Ins::Call(rt.dealloc));

    b.ins.push(Ins::LocalGet(decode_failed));
    b.ins.push(Ins::If(BlockType::Empty));
    b.ins.push(Ins::LocalGet(tup_buf));
    b.ins.push(Ins::I32Const(tup_lay.size.max(1).cast_signed()));
    b.ins.push(Ins::I32Const(tup_lay.align.max(1).cast_signed()));
    b.ins.push(Ins::Call(rt.dealloc));
    b.ins.push(Ins::I64Const(0));
    b.ins.push(Ins::I32Const(0));
    b.ins.push(Ins::I32Const(0));
    b.ins.push(Ins::Call(rt.set_fault));
    b.ins.push(Ins::I32Const(1));
    b.ins.push(Ins::Return);
    b.ins.push(Ins::End);

    let res_ty = Type::Result { ok: Box::new(Type::Unit), err: Box::new(Type::Fault) };
    let res_lay = type_layout(&res_ty, structs, enums);
    let res_payload_off = result_payload_offset(&Type::Unit, &Type::Fault, structs, enums);
    let res_buf = b.alloc_i32();

    b.ins.push(Ins::I32Const(res_lay.size.cast_signed()));
    b.ins.push(Ins::I32Const(res_lay.align.max(1).cast_signed()));
    b.ins.push(Ins::Call(rt.alloc));
    b.ins.push(Ins::LocalTee(res_buf));
    b.ins.push(Ins::LocalGet(1));
    b.ins.push(Ins::LocalGet(tup_buf));
    b.ins.push(Ins::Call(ctx.wasm_func_index(handler_fn)));

    b.ins.push(Ins::LocalGet(tup_buf));
    b.ins.push(Ins::I32Const(tup_lay.size.max(1).cast_signed()));
    b.ins.push(Ins::I32Const(tup_lay.align.max(1).cast_signed()));
    b.ins.push(Ins::Call(rt.dealloc));

    emit_finish_unit_result(b, rt, res_buf, res_lay.size, res_lay.align, res_payload_off);
}

fn emit_end_wrapper(ctx: &EmitContext<'_>, end_func: FuncId, state_ty: &Type) -> Function {
    let rt = ctx.rt;
    let structs = &ctx.module.structs;
    let enums = &ctx.module.enums;
    let state_lay = type_layout(state_ty, structs, enums);
    let res_ty = Type::Result { ok: Box::new(Type::Unit), err: Box::new(Type::Fault) };
    let res_lay = type_layout(&res_ty, structs, enums);
    let res_payload_off = result_payload_offset(&Type::Unit, &Type::Fault, structs, enums);

    let mut b = WrapperBuilder::new(3);
    let res_buf = b.alloc_i32();
    b.ins.push(Ins::I32Const(res_lay.size.cast_signed()));
    b.ins.push(Ins::I32Const(res_lay.align.max(1).cast_signed()));
    b.ins.push(Ins::Call(rt.alloc));
    b.ins.push(Ins::LocalTee(res_buf));
    if !is_wasm_scalar(state_ty) && state_lay.size > 0 {
        b.ins.push(Ins::LocalGet(1));
    }
    b.ins.push(Ins::Call(ctx.wasm_func_index(end_func)));
    emit_finish_unit_result(&mut b, rt, res_buf, res_lay.size, res_lay.align, res_payload_off);
    b.finish()
}

fn emit_encode_state_wrapper(ctx: &EmitContext<'_>, state_ty: &Type) -> Function {
    let mut b = WrapperBuilder::new(2);
    let mut ins = mem::take(&mut b.ins);
    emit_wire_encode_to_writer(&mut ins, &mut b, ctx.rt, state_ty, 0, 1, &ctx.module.structs, &ctx.module.enums);
    b.ins = ins;
    b.ins.push(Ins::I32Const(0));
    b.finish()
}

fn emit_decode_state_wrapper(ctx: &EmitContext<'_>, state_ty: &Type) -> Function {
    let rt = ctx.rt;
    let structs = &ctx.module.structs;
    let enums = &ctx.module.enums;
    let lay = type_layout(state_ty, structs, enums);
    let mut b = WrapperBuilder::new(1);
    let ptr = b.alloc_i32();

    if lay.size > 0 {
        b.ins.push(Ins::I32Const(lay.size.cast_signed()));
        b.ins.push(Ins::I32Const(lay.align.max(1).cast_signed()));
        b.ins.push(Ins::Call(rt.alloc));
        b.ins.push(Ins::LocalTee(ptr));
        b.ins.push(Ins::I32Eqz);
        b.ins.push(Ins::If(BlockType::Empty));
        b.ins.push(Ins::I32Const(0));
        b.ins.push(Ins::Return);
        b.ins.push(Ins::End);
    }

    b.ins.push(Ins::Block(BlockType::Empty));
    let mut ins = mem::take(&mut b.ins);
    emit_wire_decode_from_reader(&mut ins, &mut b, rt, state_ty, ptr, 0, structs, enums, 0);
    b.ins = ins;
    b.ins.push(Ins::LocalGet(ptr));
    b.ins.push(Ins::Return);
    b.ins.push(Ins::End);

    if lay.size > 0 {
        b.ins.push(Ins::LocalGet(ptr));
        b.ins.push(Ins::I32Const(lay.size.cast_signed()));
        b.ins.push(Ins::I32Const(lay.align.max(1).cast_signed()));
        b.ins.push(Ins::Call(rt.dealloc));
    }
    b.ins.push(Ins::I32Const(0));
    b.finish()
}

fn emit_drop_state_wrapper(ctx: &EmitContext<'_>, size: u32, align: u32) -> Function {
    let mut b = WrapperBuilder::new(1);
    if size > 0 {
        b.ins.push(Ins::LocalGet(0));
        b.ins.push(Ins::If(BlockType::Empty));
        b.ins.push(Ins::LocalGet(0));
        b.ins.push(Ins::I32Const(size.cast_signed()));
        b.ins.push(Ins::I32Const(align.max(1).cast_signed()));
        b.ins.push(Ins::Call(ctx.rt.dealloc));
        b.ins.push(Ins::End);
    }
    b.finish()
}

fn emit_upgrade_wrapper(ctx: &EmitContext<'_>, upgrade_fn: FuncId) -> Function {
    let mut b = WrapperBuilder::new(1);
    b.ins.push(Ins::LocalGet(0));
    b.ins.push(Ins::Call(ctx.wasm_func_index(upgrade_fn)));
    b.finish()
}

fn emit_take_over_wrapper(ctx: &EmitContext<'_>, take_over_fn: FuncId, state_ty: &Type) -> Function {
    let rt = ctx.rt;
    let structs = &ctx.module.structs;
    let enums = &ctx.module.enums;
    let state_lay = type_layout(state_ty, structs, enums);
    let res_ty = Type::Result { ok: Box::new(state_ty.clone()), err: Box::new(Type::TakeOverError) };
    let res_lay = type_layout(&res_ty, structs, enums);
    let res_payload_off = result_payload_offset(state_ty, &Type::TakeOverError, structs, enums);

    let mut b = WrapperBuilder::new(0);
    let res_buf = b.alloc_i32();
    let state_ptr = b.alloc_i32();

    b.ins.push(Ins::I32Const(res_lay.size.cast_signed()));
    b.ins.push(Ins::I32Const(res_lay.align.max(1).cast_signed()));
    b.ins.push(Ins::Call(rt.alloc));
    b.ins.push(Ins::LocalTee(res_buf));
    b.ins.push(Ins::Call(ctx.wasm_func_index(take_over_fn)));

    b.ins.push(Ins::LocalGet(res_buf));
    b.ins.push(Ins::I32Load(mem_arg(0, 2)));
    b.ins.push(Ins::I32Eqz);
    b.ins.push(Ins::If(BlockType::Empty));
    if state_lay.size > 0 {
        b.ins.push(Ins::I32Const(state_lay.size.cast_signed()));
        b.ins.push(Ins::I32Const(state_lay.align.max(1).cast_signed()));
        b.ins.push(Ins::Call(rt.alloc));
        b.ins.push(Ins::LocalTee(state_ptr));
        b.ins.push(Ins::LocalGet(res_buf));
        b.ins.push(Ins::I32Const(res_payload_off.cast_signed()));
        b.ins.push(Ins::I32Add);
        b.ins.push(Ins::I32Const(state_lay.size.cast_signed()));
        b.ins.push(Ins::MemoryCopy { src_mem: 0, dst_mem: 0 });
    } else {
        b.ins.push(Ins::I32Const(0));
        b.ins.push(Ins::LocalSet(state_ptr));
    }
    b.ins.push(Ins::Else);
    // Record TakeOverError detail via quine_rt_set_fault(0, msg_ptr, msg_len)
    let seg_local = b.alloc_i32();
    let len_local = b.alloc_i32();
    b.ins.push(Ins::LocalGet(res_buf));
    b.ins.push(Ins::I32Load(mem_arg(res_payload_off, 2)));
    b.ins.push(Ins::LocalSet(seg_local));
    b.ins.push(Ins::LocalGet(res_buf));
    b.ins.push(Ins::I32Load(mem_arg(res_payload_off + 4, 2)));
    b.ins.push(Ins::LocalSet(len_local));

    // Dispatch passive data segment index if non-zero len.
    let recorded = b.alloc_i32();
    b.ins.push(Ins::I32Const(0));
    b.ins.push(Ins::LocalSet(recorded));
    for (idx, blob) in ctx.module.passive_data.iter().enumerate() {
        if blob.is_empty() {
            continue;
        }
        let seg = ctx.first_user_data + u32::try_from(idx).unwrap_or(0);
        let blen = u32::try_from(blob.len()).unwrap_or(0);
        b.ins.push(Ins::LocalGet(seg_local));
        b.ins.push(Ins::I32Const(seg.cast_signed()));
        b.ins.push(Ins::I32Eq);
        b.ins.push(Ins::LocalGet(len_local));
        b.ins.push(Ins::I32Const(blen.cast_signed()));
        b.ins.push(Ins::I32Eq);
        b.ins.push(Ins::I32And);
        b.ins.push(Ins::If(BlockType::Empty));
        let tmp = b.alloc_i32();
        b.ins.push(Ins::I32Const(blen.cast_signed()));
        b.ins.push(Ins::I32Const(1));
        b.ins.push(Ins::Call(rt.alloc));
        b.ins.push(Ins::LocalTee(tmp));
        b.ins.push(Ins::I32Const(0));
        b.ins.push(Ins::I32Const(blen.cast_signed()));
        b.ins.push(Ins::MemoryInit { mem: 0, data_index: seg });
        b.ins.push(Ins::I64Const(0));
        b.ins.push(Ins::LocalGet(tmp));
        b.ins.push(Ins::I32Const(blen.cast_signed()));
        b.ins.push(Ins::Call(rt.set_fault));
        b.ins.push(Ins::LocalGet(tmp));
        b.ins.push(Ins::I32Const(blen.cast_signed()));
        b.ins.push(Ins::I32Const(1));
        b.ins.push(Ins::Call(rt.dealloc));
        b.ins.push(Ins::I32Const(1));
        b.ins.push(Ins::LocalSet(recorded));
        b.ins.push(Ins::End);
    }
    b.ins.push(Ins::LocalGet(recorded));
    b.ins.push(Ins::I32Eqz);
    b.ins.push(Ins::If(BlockType::Empty));
    b.ins.push(Ins::I64Const(0));
    b.ins.push(Ins::I32Const(0));
    b.ins.push(Ins::I32Const(0));
    b.ins.push(Ins::Call(rt.set_fault));
    b.ins.push(Ins::End);

    b.ins.push(Ins::I32Const(0));
    b.ins.push(Ins::LocalSet(state_ptr));
    b.ins.push(Ins::End);

    b.ins.push(Ins::LocalGet(res_buf));
    b.ins.push(Ins::I32Const(res_lay.size.cast_signed()));
    b.ins.push(Ins::I32Const(res_lay.align.max(1).cast_signed()));
    b.ins.push(Ins::Call(rt.dealloc));
    b.ins.push(Ins::LocalGet(state_ptr));
    b.finish()
}

fn emit_record_fault_from_mem(b: &mut WrapperBuilder, rt: RuntimeExports, buf_local: u32, fault_offset: u32) {
    let fptr = b.alloc_i32();
    let flen = b.alloc_i32();
    b.ins.push(Ins::LocalGet(buf_local));
    b.ins.push(Ins::I64Load(mem_arg(fault_offset, 3)));
    b.ins.push(Ins::LocalGet(buf_local));
    b.ins.push(Ins::I32Load(mem_arg(fault_offset + 8, 2)));
    b.ins.push(Ins::LocalTee(fptr));
    b.ins.push(Ins::LocalGet(buf_local));
    b.ins.push(Ins::I32Load(mem_arg(fault_offset + 12, 2)));
    b.ins.push(Ins::LocalTee(flen));
    b.ins.push(Ins::Call(rt.set_fault));
    b.ins.push(Ins::LocalGet(flen));
    b.ins.push(Ins::If(BlockType::Empty));
    b.ins.push(Ins::LocalGet(fptr));
    b.ins.push(Ins::LocalGet(flen));
    b.ins.push(Ins::I32Const(1));
    b.ins.push(Ins::Call(rt.dealloc));
    b.ins.push(Ins::End);
}

fn emit_finish_unit_result(
    b: &mut WrapperBuilder,
    rt: RuntimeExports,
    res_buf: u32,
    res_size: u32,
    res_align: u32,
    res_payload_off: u32,
) {
    let status = b.alloc_i32();
    b.ins.push(Ins::LocalGet(res_buf));
    b.ins.push(Ins::I32Load(mem_arg(0, 2)));
    b.ins.push(Ins::I32Eqz);
    b.ins.push(Ins::If(BlockType::Empty));
    b.ins.push(Ins::I32Const(0));
    b.ins.push(Ins::LocalSet(status));
    b.ins.push(Ins::Else);
    emit_record_fault_from_mem(b, rt, res_buf, res_payload_off);
    b.ins.push(Ins::I32Const(1));
    b.ins.push(Ins::LocalSet(status));
    b.ins.push(Ins::End);

    b.ins.push(Ins::LocalGet(res_buf));
    b.ins.push(Ins::I32Const(res_size.cast_signed()));
    b.ins.push(Ins::I32Const(res_align.max(1).cast_signed()));
    b.ins.push(Ins::Call(rt.dealloc));
    b.ins.push(Ins::LocalGet(status));
    b.ins.push(Ins::Return);
}
