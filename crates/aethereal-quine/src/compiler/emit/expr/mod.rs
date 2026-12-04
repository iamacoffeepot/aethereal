//! Exhaustive Core IR function, statement, expression, and pattern WASM emitter (ADR-0066).
//!
//! Uses a unified per-function linear-memory frame (`$fp`, allocated once on entry via `quine_rt_alloc` and freed
//! once in the epilogue via `quine_rt_dealloc` when `frame_size > 0`; zero allocation for pure scalar functions).
//! Every match over Core IR enums (`Stmt`, `Expr`, `Place`, `Projection`, `Pattern`, `TryKind`, `TurnOp`, `LogicalOp`)
//! is 100% exhaustive with zero wildcard catch-alls.

mod pattern;
mod turn;
mod value;

use crate::check::types::{align_up, is_wasm_scalar, scalar_val_type, struct_layout, tuple_layout, type_layout};
use crate::emit::EmitContext;
use crate::emit::layout::{ScratchLocals, emit_store_scalar, mem_arg};
use crate::ir::{Block, Expr, Func, IntType, LoopId, Place, Projection, Stmt, TurnOp, Type};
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
