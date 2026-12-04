//! Expression & statement typechecking, ownership/move/borrow checking, and Core IR lowering (ADR-0066).

mod calls;
mod control;
mod value;

pub use super::pat::parse_int_literal;

use super::pat::simple_ident_pat;
use super::{Checker, types};
use crate::ir::{
    BinOp, Block, Expr, FuncId, IntMethod, LocalDecl, LocalId, LoopId, MatchArm, Pattern, Place, Projection, Stmt,
    StructId, Type, UnOp,
};
use proc_macro2::Span as TokenSpan;
use std::collections::{BTreeMap, BTreeSet};
use syn::spanned::Spanned;
use syn::{Expr as SynExpr, Pat, Stmt as SynStmt};

/// A function whose signature is already registered and whose body is queued for lowering.
pub struct PendingFunc<'b> {
    pub func_id: FuncId,
    pub self_ty: Option<Type>,
    pub params: Vec<(String, Type, bool)>,
    pub ret_ty: Type,
    pub block: &'b syn::Block,
    pub actor_ctx_struct: Option<StructId>,
}

/// Active loop descriptor for `break` / `continue` resolution and move-in-loop checking.
#[derive(Debug, Clone)]
struct LoopInfo {
    id: LoopId,
    name: Option<String>,
    break_ty: Option<Type>,
    allow_value_break: bool,
    outer_local_count: usize,
}

struct FnChecker<'a, 'c> {
    checker: &'a mut Checker<'c>,
    self_ty: Option<Type>,
    ret_ty: Type,
    locals: Vec<LocalDecl>,
    scopes: Vec<BTreeMap<String, LocalId>>,
    moved: BTreeSet<LocalId>,
    loops: Vec<LoopInfo>,
    next_loop_id: usize,
}

/// Lowers one function body into Core IR and writes it back into `checker.functions[pending.func_id.0]`.
pub fn lower_function_body(checker: &mut Checker<'_>, pending: PendingFunc<'_>) {
    let locals = checker.functions[pending.func_id.0].locals.clone();
    let mut initial_scope = BTreeMap::new();
    let mut preamble_stmts = Vec::new();
    let mut extra_locals = locals;

    for (idx, decl) in extra_locals.clone().iter().enumerate() {
        let local_id = LocalId(idx);
        if let Some(rest) = decl.name.strip_prefix("__tuple2:")
            && let Some((left_name, right_name)) = rest.split_once(':')
            && let Type::Tuple(elems) = &decl.ty
            && elems.len() == 2
        {
            if left_name != "_" {
                let lid = LocalId(extra_locals.len());
                extra_locals.push(LocalDecl {
                    name: left_name.to_owned(),
                    ty: elems[0].clone(),
                    mutable: false,
                    addr_taken: false,
                });
                initial_scope.insert(left_name.to_owned(), lid);
                preamble_stmts.push(Stmt::Let {
                    local: lid,
                    init: Some(Expr::Load(Place {
                        base: local_id,
                        projections: vec![Projection::TupleIndex { index: 0, elem_ty: elems[0].clone() }],
                        ty: elems[0].clone(),
                    })),
                });
            }
            if right_name != "_" {
                let rid = LocalId(extra_locals.len());
                extra_locals.push(LocalDecl {
                    name: right_name.to_owned(),
                    ty: elems[1].clone(),
                    mutable: false,
                    addr_taken: false,
                });
                initial_scope.insert(right_name.to_owned(), rid);
                preamble_stmts.push(Stmt::Let {
                    local: rid,
                    init: Some(Expr::Load(Place {
                        base: local_id,
                        projections: vec![Projection::TupleIndex { index: 1, elem_ty: elems[1].clone() }],
                        ty: elems[1].clone(),
                    })),
                });
            }
        } else if decl.name != "_" {
            initial_scope.insert(decl.name.clone(), local_id);
        }
    }

    let mut fn_ctx = FnChecker {
        checker,
        self_ty: pending.self_ty,
        ret_ty: pending.ret_ty.clone(),
        locals: extra_locals,
        scopes: vec![initial_scope],
        moved: BTreeSet::new(),
        loops: Vec::new(),
        next_loop_id: 0,
    };

    let mut body = fn_ctx.check_block(pending.block, Some(&pending.ret_ty));
    if !preamble_stmts.is_empty() {
        preamble_stmts.append(&mut body.stmts);
        body.stmts = preamble_stmts;
    }
    if !types_compatible(&body.ty, &pending.ret_ty) {
        fn_ctx.checker.error(
            pending.block.span(),
            format!("function body type `{:?}` does not match declared return type `{:?}`", body.ty, pending.ret_ty),
        );
    }

    let final_locals = fn_ctx.locals;
    fn_ctx.checker.functions[pending.func_id.0].locals = final_locals;
    fn_ctx.checker.functions[pending.func_id.0].body = body;
}

impl FnChecker<'_, '_> {
    fn alloc_local(&mut self, name: String, ty: Type, mutable: bool) -> LocalId {
        let id = LocalId(self.locals.len());
        self.locals.push(LocalDecl { name: name.clone(), ty, mutable, addr_taken: false });
        if name != "_"
            && let Some(scope) = self.scopes.last_mut()
        {
            scope.insert(name, id);
        }
        id
    }

    fn alloc_temp(&mut self, ty: Type, mutable: bool) -> LocalId {
        let id = LocalId(self.locals.len());
        self.locals.push(LocalDecl { name: format!("__tmp_{}", id.0), ty, mutable, addr_taken: false });
        id
    }

    fn lookup_local(&self, name: &str) -> Option<LocalId> {
        for scope in self.scopes.iter().rev() {
            if let Some(&id) = scope.get(name) {
                return Some(id);
            }
        }
        None
    }

    fn is_copy(&self, ty: &Type) -> bool {
        types::is_copy_type(ty, &self.checker.structs, &self.checker.enums)
    }

    fn check_not_moved(&mut self, local: LocalId, span: TokenSpan) {
        if self.moved.contains(&local) {
            let name = self.locals[local.0].name.clone();
            self.checker.error(span, format!("use of moved value `{name}`"));
        }
    }

    fn consume_local(&mut self, local: LocalId, span: TokenSpan) {
        self.check_not_moved(local, span);
        let ty = self.locals[local.0].ty.clone();
        if !self.is_copy(&ty) {
            if let Some(loop_info) = self.loops.last()
                && local.0 < loop_info.outer_local_count
            {
                let name = self.locals[local.0].name.clone();
                self.checker.error(span, format!("value `{name}` moved inside loop in previous iteration"));
                return;
            }
            self.moved.insert(local);
        }
    }

    fn check_block(&mut self, block: &syn::Block, expected: Option<&Type>) -> Block {
        self.scopes.push(BTreeMap::new());
        let mut stmts = Vec::new();
        let mut tail: Option<Box<Expr>> = None;
        let mut block_ty = Type::Unit;
        let count = block.stmts.len();
        for (idx, stmt) in block.stmts.iter().enumerate() {
            let is_last = idx + 1 == count;
            match stmt {
                SynStmt::Local(local) => {
                    self.lower_local_stmt(local, &mut stmts);
                }
                SynStmt::Expr(expr, None) if is_last => {
                    let (ir_expr, ty) = self.check_expr(expr, expected);
                    block_ty = ty;
                    tail = Some(Box::new(ir_expr));
                }
                SynStmt::Expr(expr, _) => {
                    self.lower_expr_stmt(expr, &mut stmts, &mut block_ty);
                }
                SynStmt::Item(item) => {
                    self.checker.error(item.span(), "items inside blocks are outside the Quine subset");
                }
                SynStmt::Macro(m) => {
                    self.checker.error(m.span(), "macros inside blocks are outside the Quine Slice 1 subset");
                }
            }
        }
        self.scopes.pop();
        Block { stmts, tail, ty: block_ty }
    }

    fn lower_local_stmt(&mut self, local: &syn::Local, stmts: &mut Vec<Stmt>) {
        if let Some((name, is_mut, ty_ann)) = simple_ident_pat(&local.pat) {
            let ann_ty = ty_ann.and_then(|ty| self.checker.resolve_syn_type(ty, self.self_ty.as_ref()));
            if let Some(init) = &local.init {
                if let Some((_, diverge)) = &init.diverge {
                    self.checker.error(diverge.span(), "`let ... else` requires a refutable pattern");
                }
                let (expr_ir, expr_ty) = self.check_expr(&init.expr, ann_ty.as_ref());
                let final_ty = ann_ty.unwrap_or(expr_ty);
                let lid = self.alloc_local(name, final_ty, is_mut);
                stmts.push(Stmt::Let { local: lid, init: Some(expr_ir) });
            } else if let Some(ty) = ann_ty {
                let lid = self.alloc_local(name, ty, is_mut);
                stmts.push(Stmt::Let { local: lid, init: None });
            } else {
                self.checker.error(local.span(), "uninitialized `let` binding requires a type annotation");
            }
            return;
        }

        let Some(init) = &local.init else {
            self.checker.error(local.span(), "pattern `let` requires an initializer");
            return;
        };
        let (init_ir, init_ty) = self.check_expr(&init.expr, None);
        if let Some((_, diverge)) = &init.diverge {
            let mut bindings = Vec::new();
            let pat = self.lower_pattern(&local.pat, &init_ty, &mut bindings);
            let (div_ir, div_ty) = self.check_expr(diverge, Some(&Type::Never));
            if div_ty != Type::Never {
                self.checker
                    .error(diverge.span(), "`let ... else` branch must diverge (`return`, `break`, or `continue`)");
            }
            let arms = vec![
                MatchArm { pattern: pat, guard: None, body: Expr::Unit },
                MatchArm { pattern: Pattern::Wild, guard: None, body: div_ir },
            ];
            for (name, lid) in bindings {
                if name != "_"
                    && let Some(scope) = self.scopes.last_mut()
                {
                    scope.insert(name, lid);
                }
            }
            stmts.push(Stmt::Expr(Expr::Match {
                scrutinee: Box::new(init_ir),
                scrutinee_ty: init_ty,
                arms,
                ty: Type::Unit,
            }));
            return;
        }

        let mut bindings = Vec::new();
        let pat = self.lower_pattern(&local.pat, &init_ty, &mut bindings);
        for (name, lid) in bindings {
            if name != "_"
                && let Some(scope) = self.scopes.last_mut()
            {
                scope.insert(name, lid);
            }
        }
        let arms = vec![MatchArm { pattern: pat, guard: None, body: Expr::Unit }];
        stmts.push(Stmt::Expr(Expr::Match {
            scrutinee: Box::new(init_ir),
            scrutinee_ty: init_ty,
            arms,
            ty: Type::Unit,
        }));
    }

    fn lower_expr_stmt(&mut self, expr: &SynExpr, stmts: &mut Vec<Stmt>, block_ty: &mut Type) {
        match expr {
            SynExpr::Return(ret) => {
                let val = if let Some(inner) = &ret.expr {
                    let expected = self.ret_ty.clone();
                    let (ir, ty) = self.check_expr(inner, Some(&expected));
                    if !types_compatible(&ty, &expected) {
                        self.checker
                            .error(inner.span(), format!("`return` type `{ty:?}` does not match `{expected:?}`"));
                    }
                    Some(ir)
                } else {
                    if self.ret_ty != Type::Unit {
                        self.checker.error(ret.span(), format!("expected return value of type `{:?}`", self.ret_ty));
                    }
                    None
                };
                stmts.push(Stmt::Return(val));
                *block_ty = Type::Never;
            }
            SynExpr::Break(brk) => {
                let label_name = brk.label.as_ref().map(|l| l.ident.to_string());
                let Some(loop_idx) = self.find_loop(label_name.as_deref(), brk.span()) else {
                    return;
                };
                let loop_id = self.loops[loop_idx].id;
                let val = if let Some(inner) = &brk.expr {
                    if self.loops[loop_idx].allow_value_break {
                        let expected = self.loops[loop_idx].break_ty.clone();
                        let (ir, ty) = self.check_expr(inner, expected.as_ref());
                        if let Some(prev) = &self.loops[loop_idx].break_ty {
                            if !types_compatible(&ty, prev) {
                                self.checker.error(inner.span(), format!("mismatched `break` value type `{ty:?}`"));
                            }
                        } else {
                            self.loops[loop_idx].break_ty = Some(ty);
                        }
                        Some(ir)
                    } else {
                        self.checker.error(brk.span(), "`break` with a value is only allowed inside `loop`");
                        None
                    }
                } else {
                    None
                };
                stmts.push(Stmt::Break { label: loop_id, value: val });
                *block_ty = Type::Never;
            }
            SynExpr::Continue(cont) => {
                let label_name = cont.label.as_ref().map(|l| l.ident.to_string());
                if let Some(loop_idx) = self.find_loop(label_name.as_deref(), cont.span()) {
                    stmts.push(Stmt::Continue { label: self.loops[loop_idx].id });
                    *block_ty = Type::Never;
                }
            }
            SynExpr::Assign(assign) => {
                self.lower_assign(&assign.left, &assign.right, None, assign.span(), stmts);
            }
            SynExpr::Binary(bin) if is_assign_op(&bin.op) => {
                let op = compound_bin_op(&bin.op);
                self.lower_assign(&bin.left, &bin.right, op, bin.span(), stmts);
            }
            SynExpr::While(while_expr) => {
                self.lower_while_stmt(while_expr, stmts);
            }
            SynExpr::Loop(loop_expr) => {
                self.lower_loop_stmt(loop_expr, stmts);
            }
            SynExpr::ForLoop(for_loop) => {
                self.lower_for_stmt(for_loop, stmts);
            }
            _ => {
                let (ir, ty) = self.check_expr(expr, None);
                stmts.push(Stmt::Expr(ir));
                if ty == Type::Never {
                    *block_ty = Type::Never;
                }
            }
        }
    }

    fn lower_assign(
        &mut self,
        lhs: &SynExpr,
        rhs: &SynExpr,
        compound: Option<BinOp>,
        span: TokenSpan,
        stmts: &mut Vec<Stmt>,
    ) {
        let Some((place, writable)) = self.resolve_place(lhs, false) else {
            self.checker.error(lhs.span(), "invalid assignment target");
            return;
        };
        if !writable {
            self.checker.error(lhs.span(), "cannot assign to immutable binding or shared reference");
            return;
        }
        let target_ty = place.ty.clone();
        if compound.is_none() && place.projections.is_empty() {
            let (rhs_ir, rhs_ty) = self.check_expr(rhs, Some(&target_ty));
            if !types_compatible(&rhs_ty, &target_ty) {
                self.checker.error(span, format!("cannot assign `{rhs_ty:?}` to `{target_ty:?}`"));
                return;
            }
            self.moved.remove(&place.base);
            stmts.push(Stmt::Assign { place, value: rhs_ir });
            return;
        }

        self.check_not_moved(place.base, lhs.span());
        if let Some(op) = compound {
            if matches!(op, BinOp::Rem) && matches!(target_ty, Type::Float(_)) {
                self.checker.error(span, "float remainder `%=` is outside the Quine subset");
                return;
            }
            let rhs_expected = if matches!(op, BinOp::Shl | BinOp::Shr) {
                None
            } else {
                Some(&target_ty)
            };
            let (rhs_ir, rhs_ty) = self.check_expr(rhs, rhs_expected);
            if matches!(op, BinOp::Shl | BinOp::Shr) {
                if !matches!(rhs_ty, Type::Int(_)) {
                    self.checker.error(rhs.span(), "shift amount must be an integer");
                    return;
                }
            } else if !types_compatible(&rhs_ty, &target_ty) {
                self.checker.error(span, format!("compound assignment type mismatch: `{target_ty:?}` vs `{rhs_ty:?}`"));
                return;
            }
            let value = Expr::Binary {
                op,
                lhs: Box::new(Expr::Load(place.clone())),
                rhs: Box::new(rhs_ir),
                operand_ty: target_ty.clone(),
                rhs_ty,
                result_ty: target_ty,
            };
            stmts.push(Stmt::Assign { place, value });
        } else {
            let (rhs_ir, rhs_ty) = self.check_expr(rhs, Some(&target_ty));
            if !types_compatible(&rhs_ty, &target_ty) {
                self.checker.error(span, format!("cannot assign `{rhs_ty:?}` to `{target_ty:?}`"));
                return;
            }
            stmts.push(Stmt::Assign { place, value: rhs_ir });
        }
    }

    fn lower_while_stmt(&mut self, while_expr: &syn::ExprWhile, stmts: &mut Vec<Stmt>) {
        let loop_id = LoopId(self.next_loop_id);
        self.next_loop_id += 1;
        let label_name = while_expr.label.as_ref().map(|l| l.name.ident.to_string());
        self.loops.push(LoopInfo {
            id: loop_id,
            name: label_name,
            break_ty: None,
            allow_value_break: false,
            outer_local_count: self.locals.len(),
        });

        if let SynExpr::Let(let_expr) = &*while_expr.cond {
            let (scrut_ir, scrut_ty) = self.check_expr(&let_expr.expr, None);
            self.scopes.push(BTreeMap::new());
            let mut bindings = Vec::new();
            let pat = self.lower_pattern(&let_expr.pat, &scrut_ty, &mut bindings);
            for (name, lid) in bindings {
                if name != "_"
                    && let Some(scope) = self.scopes.last_mut()
                {
                    scope.insert(name, lid);
                }
            }
            let body_block = self.check_block(&while_expr.body, Some(&Type::Unit));
            self.scopes.pop();
            let arms = vec![
                MatchArm { pattern: pat, guard: None, body: Expr::Block(body_block) },
                MatchArm {
                    pattern: Pattern::Wild,
                    guard: None,
                    body: Expr::Block(Block {
                        stmts: vec![Stmt::Break { label: loop_id, value: None }],
                        tail: None,
                        ty: Type::Never,
                    }),
                },
            ];
            let loop_body = Block {
                stmts: vec![Stmt::Expr(Expr::Match {
                    scrutinee: Box::new(scrut_ir),
                    scrutinee_ty: scrut_ty,
                    arms,
                    ty: Type::Unit,
                })],
                tail: None,
                ty: Type::Unit,
            };
            self.loops.pop();
            stmts.push(Stmt::Loop { label: loop_id, body: loop_body });
            return;
        }

        let (cond_ir, cond_ty) = self.check_expr(&while_expr.cond, Some(&Type::Bool));
        if cond_ty != Type::Bool {
            self.checker.error(while_expr.cond.span(), "`while` condition must be `bool`");
        }
        let body = self.check_block(&while_expr.body, Some(&Type::Unit));
        self.loops.pop();
        stmts.push(Stmt::While { label: loop_id, cond: cond_ir, body });
    }

    fn lower_loop_stmt(&mut self, loop_expr: &syn::ExprLoop, stmts: &mut Vec<Stmt>) {
        let loop_id = LoopId(self.next_loop_id);
        self.next_loop_id += 1;
        let label_name = loop_expr.label.as_ref().map(|l| l.name.ident.to_string());
        self.loops.push(LoopInfo {
            id: loop_id,
            name: label_name,
            break_ty: None,
            allow_value_break: false,
            outer_local_count: self.locals.len(),
        });
        let body = self.check_block(&loop_expr.body, Some(&Type::Unit));
        self.loops.pop();
        stmts.push(Stmt::Loop { label: loop_id, body });
    }

    #[allow(
        clippy::too_many_lines,
        reason = "desugars half-open and inclusive integer for-loops into Core IR while loops"
    )]
    fn lower_for_stmt(&mut self, for_loop: &syn::ExprForLoop, stmts: &mut Vec<Stmt>) {
        let SynExpr::Range(range) = &*for_loop.expr else {
            self.checker
                .error(for_loop.expr.span(), "`for` loops in Quine Slice 1 require an integer range `a..b` or `a..=b`");
            return;
        };
        let (Some(start_expr), Some(end_expr)) = (&range.start, &range.end) else {
            self.checker.error(range.span(), "`for` loop range requires both start and end bounds");
            return;
        };
        let inclusive = matches!(range.limits, syn::RangeLimits::Closed(_));
        let (start_ir, end_ir, int_ty) = self.check_int_pair(start_expr, end_expr, None, range.span());
        let elem_ty = Type::Int(int_ty);

        let iter_local = self.alloc_temp(elem_ty.clone(), true);
        let end_local = self.alloc_temp(elem_ty.clone(), false);
        stmts.push(Stmt::Let { local: iter_local, init: Some(start_ir) });
        stmts.push(Stmt::Let { local: end_local, init: Some(end_ir) });

        let loop_id = LoopId(self.next_loop_id);
        self.next_loop_id += 1;
        let label_name = for_loop.label.as_ref().map(|l| l.name.ident.to_string());
        self.loops.push(LoopInfo {
            id: loop_id,
            name: label_name,
            break_ty: None,
            allow_value_break: false,
            outer_local_count: self.locals.len(),
        });

        self.scopes.push(BTreeMap::new());
        let var_name = match &*for_loop.pat {
            Pat::Ident(ident) => ident.ident.to_string(),
            Pat::Wild(_) => String::from("_"),
            other => {
                self.checker.error(other.span(), "`for` loop variable must be an identifier or `_`");
                String::from("_")
            }
        };
        let var_local = self.alloc_local(var_name, elem_ty.clone(), false);
        let user_body = self.check_block(&for_loop.body, Some(&Type::Unit));
        self.scopes.pop();
        self.loops.pop();

        let iter_place = Place { base: iter_local, projections: Vec::new(), ty: elem_ty.clone() };
        let end_place = Place { base: end_local, projections: Vec::new(), ty: elem_ty.clone() };

        if inclusive {
            let done_local = self.alloc_temp(Type::Bool, true);
            let done_place = Place { base: done_local, projections: Vec::new(), ty: Type::Bool };
            stmts.push(Stmt::Let {
                local: done_local,
                init: Some(Expr::Binary {
                    op: BinOp::Gt,
                    lhs: Box::new(Expr::Load(iter_place.clone())),
                    rhs: Box::new(Expr::Load(end_place.clone())),
                    operand_ty: elem_ty.clone(),
                    rhs_ty: elem_ty.clone(),
                    result_ty: Type::Bool,
                }),
            });
            let cond = Expr::Unary { op: UnOp::Not, expr: Box::new(Expr::Load(done_place.clone())), ty: Type::Bool };
            let mut body_stmts = vec![
                Stmt::Let { local: var_local, init: Some(Expr::Load(iter_place.clone())) },
                Stmt::Expr(Expr::If {
                    cond: Box::new(Expr::Binary {
                        op: BinOp::Eq,
                        lhs: Box::new(Expr::Load(iter_place.clone())),
                        rhs: Box::new(Expr::Load(end_place)),
                        operand_ty: elem_ty.clone(),
                        rhs_ty: elem_ty.clone(),
                        result_ty: Type::Bool,
                    }),
                    then_branch: Block {
                        stmts: vec![Stmt::Assign { place: done_place, value: Expr::Bool(true) }],
                        tail: None,
                        ty: Type::Unit,
                    },
                    else_branch: Some(Block {
                        stmts: vec![Stmt::Assign {
                            place: iter_place.clone(),
                            value: Expr::IntMethod {
                                method: IntMethod::WrappingAdd,
                                receiver: Box::new(Expr::Load(iter_place)),
                                args: vec![Expr::Int { ty: int_ty, value: 1 }],
                                ty: int_ty,
                                result_ty: elem_ty,
                            },
                        }],
                        tail: None,
                        ty: Type::Unit,
                    }),
                    ty: Type::Unit,
                }),
            ];
            body_stmts.extend(user_body.stmts);
            if let Some(tail) = user_body.tail {
                body_stmts.push(Stmt::Expr(*tail));
            }
            stmts.push(Stmt::While {
                label: loop_id,
                cond,
                body: Block { stmts: body_stmts, tail: None, ty: Type::Unit },
            });
        } else {
            let cond = Expr::Binary {
                op: BinOp::Lt,
                lhs: Box::new(Expr::Load(iter_place.clone())),
                rhs: Box::new(Expr::Load(end_place)),
                operand_ty: elem_ty.clone(),
                rhs_ty: elem_ty.clone(),
                result_ty: Type::Bool,
            };
            let mut body_stmts = vec![
                Stmt::Let { local: var_local, init: Some(Expr::Load(iter_place.clone())) },
                Stmt::Assign {
                    place: iter_place.clone(),
                    value: Expr::IntMethod {
                        method: IntMethod::WrappingAdd,
                        receiver: Box::new(Expr::Load(iter_place)),
                        args: vec![Expr::Int { ty: int_ty, value: 1 }],
                        ty: int_ty,
                        result_ty: elem_ty,
                    },
                },
            ];
            body_stmts.extend(user_body.stmts);
            if let Some(tail) = user_body.tail {
                body_stmts.push(Stmt::Expr(*tail));
            }
            stmts.push(Stmt::While {
                label: loop_id,
                cond,
                body: Block { stmts: body_stmts, tail: None, ty: Type::Unit },
            });
        }
    }

    fn find_loop(&mut self, label: Option<&str>, span: TokenSpan) -> Option<usize> {
        if let Some(target) = label {
            for (idx, info) in self.loops.iter().enumerate().rev() {
                if info.name.as_deref() == Some(target) {
                    return Some(idx);
                }
            }
            self.checker.error(span, format!("unknown loop label `'{target}`"));
            None
        } else if !self.loops.is_empty() {
            Some(self.loops.len() - 1)
        } else {
            self.checker.error(span, "`break`/`continue` outside of a loop");
            None
        }
    }
}

fn types_compatible(got: &Type, expected: &Type) -> bool {
    got == expected || *got == Type::Never
}

fn unify_branch_types(a: &Type, b: &Type) -> Option<Type> {
    if a == b {
        Some(a.clone())
    } else if *a == Type::Never {
        Some(b.clone())
    } else if *b == Type::Never {
        Some(a.clone())
    } else {
        None
    }
}

fn is_assign_op(op: &syn::BinOp) -> bool {
    matches!(
        op,
        syn::BinOp::AddAssign(_)
            | syn::BinOp::SubAssign(_)
            | syn::BinOp::MulAssign(_)
            | syn::BinOp::DivAssign(_)
            | syn::BinOp::RemAssign(_)
            | syn::BinOp::BitAndAssign(_)
            | syn::BinOp::BitOrAssign(_)
            | syn::BinOp::BitXorAssign(_)
            | syn::BinOp::ShlAssign(_)
            | syn::BinOp::ShrAssign(_)
    )
}

fn compound_bin_op(op: &syn::BinOp) -> Option<BinOp> {
    match op {
        syn::BinOp::AddAssign(_) => Some(BinOp::Add),
        syn::BinOp::SubAssign(_) => Some(BinOp::Sub),
        syn::BinOp::MulAssign(_) => Some(BinOp::Mul),
        syn::BinOp::DivAssign(_) => Some(BinOp::Div),
        syn::BinOp::RemAssign(_) => Some(BinOp::Rem),
        syn::BinOp::BitAndAssign(_) => Some(BinOp::BitAnd),
        syn::BinOp::BitOrAssign(_) => Some(BinOp::BitOr),
        syn::BinOp::BitXorAssign(_) => Some(BinOp::BitXor),
        syn::BinOp::ShlAssign(_) => Some(BinOp::Shl),
        syn::BinOp::ShrAssign(_) => Some(BinOp::Shr),
        _ => None,
    }
}
