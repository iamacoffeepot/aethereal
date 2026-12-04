//! Exhaustive Core IR function, statement, expression, and pattern WASM emitter (ADR-0066).
//!
//! Uses a unified per-function linear-memory frame (`$fp`, allocated once on entry via `quine_rt_alloc` and freed
//! once in the epilogue via `quine_rt_dealloc` when `frame_size > 0`; zero allocation for pure scalar functions).
//! Every match over Core IR enums (`Stmt`, `Expr`, `Place`, `Projection`, `Pattern`, `TryKind`, `TurnOp`, `LogicalOp`)
//! is 100% exhaustive with zero wildcard catch-alls.

use crate::check::types::{
    align_up, answered_payload_offset, enum_layout, is_wasm_scalar, option_payload_offset, result_payload_offset,
    scalar_val_type, struct_layout, tuple_layout, type_layout,
};
use crate::emit::EmitContext;
use crate::emit::layout::{
    ScratchLocals, emit_load_scalar, emit_store_scalar, emit_wire_decode_from_slice, emit_wire_encode_to_buf, mem_arg,
    wire_max_bytes,
};
use crate::emit::ops::{emit_binary, emit_cast, emit_float_method, emit_int_method, emit_unary};
use crate::ir::{
    BinOp, Block, DataBlobId, Expr, FloatType, Func, IntMethod, IntType, LogicalOp, LoopId, MatchArm, Pattern, Place,
    Projection, Stmt, TryKind, TurnOp, Type,
};
use std::mem;
use wasm_encoder::{BlockType, Function, Instruction as Ins, ValType};

#[allow(clippy::cast_possible_truncation, reason = "checked Quine integer literals fit in i32 WASM immediates")]
const fn wasm_i32(value: i128) -> i32 {
    value as i32
}

#[allow(clippy::cast_possible_truncation, reason = "checked Quine integer literals fit in i64 WASM immediates")]
const fn wasm_i64(value: i128) -> i64 {
    value as i64
}

#[allow(clippy::cast_possible_truncation, reason = "f32 literal parsed via f64 narrows intentionally to IEEE f32")]
const fn wasm_f32(value: f64) -> f32 {
    value as f32
}

#[derive(Debug, Clone, Copy)]
enum LocalStorage {
    Zst,
    WasmLocal(u32),
    FrameOffset(u32),
}

#[derive(Debug, Clone, Copy)]
enum Dest {
    Discard,
    Stack,
    Ptr { base_local: u32, offset: u32 },
}

#[derive(Debug, Clone)]
struct LoopFrame {
    id: LoopId,
    break_depth: u32,
    continue_depth: u32,
    break_dest: Dest,
    break_ty: Type,
}

struct FnEmitter<'a, 'm> {
    ctx: &'a EmitContext<'m>,
    func: &'a Func,
    ins: Vec<Ins<'static>>,
    extra_locals: Vec<ValType>,
    param_wasm_count: u32,
    sret_param: Option<u32>,
    ret_scalar_local: Option<u32>,
    fp_local: u32,
    frame_size: u32,
    frame_align: u32,
    local_storage: Vec<LocalStorage>,
    /// Absolute WASM structured-block nesting depth (`0` = inside `$epilogue` block).
    block_depth: u32,
    loops: Vec<LoopFrame>,
}

impl ScratchLocals for FnEmitter<'_, '_> {
    fn alloc_i32(&mut self) -> u32 {
        self.alloc_wasm_local(ValType::I32)
    }

    fn alloc_i64(&mut self) -> u32 {
        self.alloc_wasm_local(ValType::I64)
    }
}

/// Emits a compiled WASM [`Function`] for Core IR user function `func`.
#[allow(clippy::too_many_lines, reason = "allocates frame, emits prologue, body, and epilogue for one user function")]
pub fn emit_user_func(ctx: &EmitContext<'_>, func: &Func) -> Function {
    let structs = &ctx.module.structs;
    let enums = &ctx.module.enums;
    let ret_layout = type_layout(&func.ret_ty, structs, enums);
    let ret_is_sret = !is_wasm_scalar(&func.ret_ty) && ret_layout.size > 0;

    let mut param_wasm_indices: Vec<Option<u32>> = Vec::with_capacity(func.param_count);
    let mut next_param = 0u32;
    let sret_param = if ret_is_sret {
        let p = next_param;
        next_param += 1;
        Some(p)
    } else {
        None
    };
    for decl in func.locals.iter().take(func.param_count) {
        if scalar_val_type(&decl.ty).is_some() || type_layout(&decl.ty, structs, enums).size > 0 {
            param_wasm_indices.push(Some(next_param));
            next_param += 1;
        } else {
            param_wasm_indices.push(None);
        }
    }

    let mut emitter = FnEmitter {
        ctx,
        func,
        ins: Vec::new(),
        extra_locals: Vec::new(),
        param_wasm_count: next_param,
        sret_param,
        ret_scalar_local: None,
        fp_local: 0,
        frame_size: 0,
        frame_align: 1,
        local_storage: Vec::with_capacity(func.locals.len()),
        block_depth: 0,
        loops: Vec::new(),
    };

    emitter.fp_local = emitter.alloc_wasm_local(ValType::I32);
    if !ret_is_sret && let Some(vt) = scalar_val_type(&func.ret_ty) {
        emitter.ret_scalar_local = Some(emitter.alloc_wasm_local(vt));
    }

    let mut param_copies: Vec<(u32, u32, Type, bool)> = Vec::new();
    for (idx, decl) in func.locals.iter().enumerate() {
        let lay = type_layout(&decl.ty, structs, enums);
        if lay.size == 0 {
            emitter.local_storage.push(LocalStorage::Zst);
            continue;
        }
        let is_scalar = scalar_val_type(&decl.ty).is_some();
        if idx < func.param_count {
            let wasm_param = param_wasm_indices[idx].expect("non-ZST param has wasm index");
            if is_scalar && !decl.addr_taken {
                emitter.local_storage.push(LocalStorage::WasmLocal(wasm_param));
            } else {
                let off = emitter.alloc_frame(lay.size, lay.align);
                emitter.local_storage.push(LocalStorage::FrameOffset(off));
                param_copies.push((wasm_param, off, decl.ty.clone(), is_scalar));
            }
        } else if is_scalar && !decl.addr_taken {
            let vt = scalar_val_type(&decl.ty).expect("scalar ValType");
            let wl = emitter.alloc_wasm_local(vt);
            emitter.local_storage.push(LocalStorage::WasmLocal(wl));
        } else {
            let off = emitter.alloc_frame(lay.size, lay.align);
            emitter.local_storage.push(LocalStorage::FrameOffset(off));
        }
    }

    let ret_dest = if let Some(sret) = emitter.sret_param {
        Dest::Ptr { base_local: sret, offset: 0 }
    } else if emitter.ret_scalar_local.is_some() {
        Dest::Stack
    } else {
        Dest::Discard
    };

    emitter.emit_block(&func.body, ret_dest);
    if let Some(ret_loc) = emitter.ret_scalar_local
        && func.body.ty != Type::Never
    {
        emitter.ins.push(Ins::LocalSet(ret_loc));
    }

    // Build final function with prologue + epilogue block wrapping the emitted body instructions.
    let mut final_ins: Vec<Ins<'static>> = Vec::with_capacity(emitter.ins.len() + 32);
    if emitter.frame_size > 0 {
        final_ins.push(Ins::I32Const(emitter.frame_size.cast_signed()));
        final_ins.push(Ins::I32Const(emitter.frame_align.max(1).cast_signed()));
        final_ins.push(Ins::Call(ctx.rt.alloc));
        final_ins.push(Ins::LocalSet(emitter.fp_local));
        for (wasm_param, off, ty, is_scalar) in param_copies {
            if is_scalar {
                final_ins.push(Ins::LocalGet(emitter.fp_local));
                final_ins.push(Ins::LocalGet(wasm_param));
                emit_store_scalar(&mut final_ins, &ty, off);
            } else {
                let size = type_layout(&ty, structs, enums).size;
                final_ins.push(Ins::LocalGet(emitter.fp_local));
                final_ins.push(Ins::I32Const(off.cast_signed()));
                final_ins.push(Ins::I32Add);
                final_ins.push(Ins::LocalGet(wasm_param));
                final_ins.push(Ins::I32Const(size.cast_signed()));
                final_ins.push(Ins::MemoryCopy { src_mem: 0, dst_mem: 0 });
            }
        }
    }

    final_ins.push(Ins::Block(BlockType::Empty));
    final_ins.extend(emitter.ins);
    final_ins.push(Ins::End);

    if emitter.frame_size > 0 {
        final_ins.push(Ins::LocalGet(emitter.fp_local));
        final_ins.push(Ins::I32Const(emitter.frame_size.cast_signed()));
        final_ins.push(Ins::I32Const(emitter.frame_align.max(1).cast_signed()));
        final_ins.push(Ins::Call(ctx.rt.dealloc));
    }
    if let Some(ret_loc) = emitter.ret_scalar_local {
        final_ins.push(Ins::LocalGet(ret_loc));
    }
    final_ins.push(Ins::End);

    let mut wasm_fn = Function::new_with_locals_types(emitter.extra_locals);
    for inst in &final_ins {
        wasm_fn.instruction(inst);
    }
    wasm_fn
}

impl FnEmitter<'_, '_> {
    fn alloc_wasm_local(&mut self, vt: ValType) -> u32 {
        let idx = self.param_wasm_count + u32::try_from(self.extra_locals.len()).unwrap_or(0);
        self.extra_locals.push(vt);
        idx
    }

    fn alloc_frame(&mut self, size: u32, align: u32) -> u32 {
        let a = align.max(1);
        self.frame_align = self.frame_align.max(a);
        let off = align_up(self.frame_size, a);
        self.frame_size = off + size;
        off
    }

    fn emit_block(&mut self, block: &Block, dest: Dest) {
        for stmt in &block.stmts {
            self.emit_stmt(stmt);
        }
        if let Some(tail) = &block.tail {
            self.emit_expr(tail, &block.ty, dest);
        }
    }

    #[allow(clippy::too_many_lines, reason = "exhaustive emission across all Core IR Stmt variants")]
    fn emit_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Let { local, init } => {
                if let Some(expr) = init {
                    let ty = self.func.locals[local.0].ty.clone();
                    match self.local_storage[local.0] {
                        LocalStorage::Zst => self.emit_expr(expr, &ty, Dest::Discard),
                        LocalStorage::WasmLocal(wl) => {
                            self.emit_expr(expr, &ty, Dest::Stack);
                            self.ins.push(Ins::LocalSet(wl));
                        }
                        LocalStorage::FrameOffset(off) => {
                            let fp = self.fp_local;
                            self.emit_expr(expr, &ty, Dest::Ptr { base_local: fp, offset: off });
                        }
                    }
                }
            }
            Stmt::Assign { place, value } => {
                if place.projections.is_empty() {
                    match self.local_storage[place.base.0] {
                        LocalStorage::Zst => self.emit_expr(value, &place.ty, Dest::Discard),
                        LocalStorage::WasmLocal(wl) => {
                            self.emit_expr(value, &place.ty, Dest::Stack);
                            self.ins.push(Ins::LocalSet(wl));
                        }
                        LocalStorage::FrameOffset(off) => {
                            let fp = self.fp_local;
                            self.emit_expr(value, &place.ty, Dest::Ptr { base_local: fp, offset: off });
                        }
                    }
                } else {
                    let addr = self.emit_place_addr(place);
                    self.emit_expr(value, &place.ty, Dest::Ptr { base_local: addr, offset: 0 });
                }
            }
            Stmt::Expr(expr) => {
                let ty = expr_type(expr, self.ctx, self.func);
                self.emit_expr(expr, &ty, Dest::Discard);
            }
            Stmt::Return(val) => {
                let ret_ty = self.func.ret_ty.clone();
                if let Some(expr) = val {
                    if let Some(sret) = self.sret_param {
                        self.emit_expr(expr, &ret_ty, Dest::Ptr { base_local: sret, offset: 0 });
                    } else if let Some(ret_loc) = self.ret_scalar_local {
                        self.emit_expr(expr, &ret_ty, Dest::Stack);
                        self.ins.push(Ins::LocalSet(ret_loc));
                    } else {
                        self.emit_expr(expr, &ret_ty, Dest::Discard);
                    }
                }
                self.ins.push(Ins::Br(self.block_depth));
            }
            Stmt::Break { label, value } => {
                let target = self.loops.iter().rev().find(|l| l.id == *label).cloned().expect("active loop for break");
                if let Some(expr) = value {
                    self.emit_expr(expr, &target.break_ty, target.break_dest);
                }
                let rel = self.block_depth - target.break_depth;
                self.ins.push(Ins::Br(rel));
            }
            Stmt::Continue { label } => {
                let target =
                    self.loops.iter().rev().find(|l| l.id == *label).cloned().expect("active loop for continue");
                let rel = self.block_depth - target.continue_depth;
                self.ins.push(Ins::Br(rel));
            }
            Stmt::While { label, cond, body } => {
                self.ins.push(Ins::Block(BlockType::Empty));
                self.block_depth += 1;
                let break_depth = self.block_depth;
                self.ins.push(Ins::Loop(BlockType::Empty));
                self.block_depth += 1;
                let continue_depth = self.block_depth;

                self.emit_expr(cond, &Type::Bool, Dest::Stack);
                self.ins.push(Ins::I32Eqz);
                self.ins.push(Ins::BrIf(1));

                self.loops.push(LoopFrame {
                    id: *label,
                    break_depth,
                    continue_depth,
                    break_dest: Dest::Discard,
                    break_ty: Type::Unit,
                });
                self.emit_block(body, Dest::Discard);
                self.loops.pop();

                self.ins.push(Ins::Br(0));
                self.ins.push(Ins::End);
                self.block_depth -= 1;
                self.ins.push(Ins::End);
                self.block_depth -= 1;
            }
            Stmt::Loop { label, body } => {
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
                    break_dest: Dest::Discard,
                    break_ty: Type::Unit,
                });
                self.emit_block(body, Dest::Discard);
                self.loops.pop();

                self.ins.push(Ins::Br(0));
                self.ins.push(Ins::End);
                self.block_depth -= 1;
                self.ins.push(Ins::End);
                self.block_depth -= 1;
            }
        }
    }

    /// Computes the linear-memory address of `place` and stores it into a fresh `i32` WASM local.
    fn emit_place_addr(&mut self, place: &Place) -> u32 {
        let addr = self.alloc_i32();
        let mut cur_ty = self.func.locals[place.base.0].ty.clone();
        match self.local_storage[place.base.0] {
            LocalStorage::FrameOffset(off) => {
                self.ins.push(Ins::LocalGet(self.fp_local));
                if off > 0 {
                    self.ins.push(Ins::I32Const(off.cast_signed()));
                    self.ins.push(Ins::I32Add);
                }
                self.ins.push(Ins::LocalSet(addr));
            }
            LocalStorage::WasmLocal(wl) => {
                // Only happens when `place.base` is a `Ref` local and first projection is `Deref`.
                self.ins.push(Ins::LocalGet(wl));
                self.ins.push(Ins::LocalSet(addr));
            }
            LocalStorage::Zst => {
                self.ins.push(Ins::I32Const(0));
                self.ins.push(Ins::LocalSet(addr));
            }
        }

        let base_was_wasm_ref = matches!(self.local_storage[place.base.0], LocalStorage::WasmLocal(_));
        for (idx, proj) in place.projections.iter().enumerate() {
            match proj {
                Projection::Deref { inner_ty } => {
                    if !(idx == 0 && base_was_wasm_ref) {
                        self.ins.push(Ins::LocalGet(addr));
                        self.ins.push(Ins::I32Load(mem_arg(0, 2)));
                        self.ins.push(Ins::LocalSet(addr));
                    }
                    cur_ty = inner_ty.clone();
                }
                Projection::Field { index, field_ty } => {
                    let offset = match &cur_ty {
                        Type::Struct(sid) => {
                            struct_layout(*sid, &self.ctx.module.structs, &self.ctx.module.enums).field_offsets[*index]
                        }
                        _ => 0,
                    };
                    if offset > 0 {
                        self.ins.push(Ins::LocalGet(addr));
                        self.ins.push(Ins::I32Const(offset.cast_signed()));
                        self.ins.push(Ins::I32Add);
                        self.ins.push(Ins::LocalSet(addr));
                    }
                    cur_ty = field_ty.clone();
                }
                Projection::TupleIndex { index, elem_ty } => {
                    let offset = match &cur_ty {
                        Type::Tuple(elems) => {
                            tuple_layout(elems, &self.ctx.module.structs, &self.ctx.module.enums).field_offsets[*index]
                        }
                        _ => 0,
                    };
                    if offset > 0 {
                        self.ins.push(Ins::LocalGet(addr));
                        self.ins.push(Ins::I32Const(offset.cast_signed()));
                        self.ins.push(Ins::I32Add);
                        self.ins.push(Ins::LocalSet(addr));
                    }
                    cur_ty = elem_ty.clone();
                }
            }
        }
        addr
    }

    #[allow(clippy::too_many_lines, reason = "exhaustive emission across all Core IR Expr variants")]
    fn emit_expr(&mut self, expr: &Expr, ty: &Type, dest: Dest) {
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

    fn emit_match(&mut self, scrutinee: &Expr, scrutinee_ty: &Type, arms: &[MatchArm], match_ty: &Type, dest: Dest) {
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
    fn emit_pattern_match(&mut self, pat: &Pattern, ty: &Type, base_ptr: u32, base_offset: u32) {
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

    fn emit_try(&mut self, inner: &Expr, kind: &TryKind, ok_ty: &Type, dest: Dest) {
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

    fn copy_frame_value_to_dest(&mut self, src_off: u32, ty: &Type, dest: Dest) {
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

    /// Materializes passive data blob `blob` into a temporary frame buffer, returning `(ptr_local, len)`.
    fn materialize_blob(&mut self, blob: DataBlobId) -> (u32, u32) {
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
    fn emit_turn_op(&mut self, op: &TurnOp, dest: Dest) {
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

    fn emit_ended_how_eq(&mut self, inner: &Expr, expected_how: i32, dest: Dest) {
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

    fn store_unit_result_from_status(&mut self, dest: Dest) {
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

    fn encode_expr_to_frame(&mut self, expr: &Expr, ty: &Type) -> (u32, u32) {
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
    fn emit_old_field(&mut self, name_blob: DataBlobId, field_ty: &Type, dest: Dest) {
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

/// Returns the static Core IR [`Type`] of an [`Expr`].
fn expr_type(expr: &Expr, ctx: &EmitContext<'_>, func: &Func) -> Type {
    match expr {
        Expr::Unit => Type::Unit,
        Expr::Bool(_) | Expr::Logical { .. } => Type::Bool,
        Expr::Char(_) => Type::Char,
        Expr::Int { ty, .. } => Type::Int(*ty),
        Expr::Float { ty, .. } => Type::Float(*ty),
        Expr::StaticStr(_) => Type::StaticStr,
        Expr::Load(place) => place.ty.clone(),
        Expr::AddrOf { mutable, place } => Type::Ref { mutable: *mutable, inner: Box::new(place.ty.clone()) },
        Expr::Unary { ty, .. }
        | Expr::TupleLit { ty, .. }
        | Expr::Call { ret_ty: ty, .. }
        | Expr::If { ty, .. }
        | Expr::Match { ty, .. }
        | Expr::LoopExpr { ty, .. }
        | Expr::Try { ok_ty: ty, .. }
        | Expr::Binary { result_ty: ty, .. }
        | Expr::IntMethod { result_ty: ty, .. }
        | Expr::FloatMethod { result_ty: ty, .. }
        | Expr::Cast { to: ty, .. } => ty.clone(),
        Expr::StructLit { struct_id, .. } => Type::Struct(*struct_id),
        Expr::EnumLit { enum_id, .. } => Type::Enum(*enum_id),
        Expr::OptionNone { inner_ty } | Expr::OptionSome { inner_ty, .. } => Type::Option(Box::new(inner_ty.clone())),
        Expr::ResultOk { ok_ty, err_ty, .. } | Expr::ResultErr { ok_ty, err_ty, .. } => {
            Type::Result { ok: Box::new(ok_ty.clone()), err: Box::new(err_ty.clone()) }
        }
        Expr::Block(block) => block.ty.clone(),
        Expr::TurnCall(op) => turn_op_type(op, ctx, func),
    }
}

fn turn_op_type(op: &TurnOp, _ctx: &EmitContext<'_>, _func: &Func) -> Type {
    match op {
        TurnOp::Log { .. }
        | TurnOp::Close
        | TurnOp::Watch { .. }
        | TurnOp::Subscribe { .. }
        | TurnOp::Unsubscribe { .. } => Type::Unit,
        TurnOp::Now => Type::Time,
        TurnOp::WallTime => Type::WallTime,
        TurnOp::Me | TurnOp::Source | TurnOp::EndedActor(_) => Type::ActorRef,
        TurnOp::Resolve { .. } => Type::Option(Box::new(Type::ActorRef)),
        TurnOp::Send { .. } | TurnOp::Ask { .. } | TurnOp::Answer { .. } => {
            Type::Result { ok: Box::new(Type::Unit), err: Box::new(Type::Fault) }
        }
        TurnOp::Hold { answer_ty, .. } => Type::Held(Box::new(answer_ty.clone())),
        TurnOp::FaultBare { .. } | TurnOp::FaultOf { .. } => Type::Fault,
        TurnOp::TakeOverErrorMissing { .. } | TurnOp::TakeOverErrorUnwritten => Type::TakeOverError,
        TurnOp::OldField { field_ty, .. } => {
            Type::Result { ok: Box::new(Type::Option(Box::new(field_ty.clone()))), err: Box::new(Type::TakeOverError) }
        }
        TurnOp::TimeNanos(_) | TurnOp::WallTimeMillis(_) => Type::Int(IntType::U64),
        TurnOp::EndedIsClosed(_)
        | TurnOp::EndedIsFailed(_)
        | TurnOp::EndedIsEarlier(_)
        | TurnOp::OptionIsSome { .. }
        | TurnOp::OptionIsNone { .. }
        | TurnOp::ResultIsOk { .. }
        | TurnOp::ResultIsErr { .. } => Type::Bool,
        TurnOp::OptionUnwrapOr { inner_ty, .. } => inner_ty.clone(),
        TurnOp::ResultUnwrapOr { ok_ty, .. } => ok_ty.clone(),
        TurnOp::EnumConst { ty, .. } => ty.clone(),
    }
}
