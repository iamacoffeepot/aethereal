//! Expression & statement typechecking, ownership/move/borrow checking, and Core IR lowering (ADR-0066).

pub use super::pat::parse_int_literal;

use super::pat::{
    check_match_exhaustive, collect_pattern_bindings, eval_pat_int, int_type_from_suffix, simple_ident_pat,
};
use super::{Checker, ConstVal, types};
use crate::ir::{
    BinOp, Block, Expr, FieldDef, FloatMethod, FloatType, FuncId, IntMethod, IntType, LocalDecl, LocalId, LogicalOp,
    LoopId, MatchArm, Pattern, Place, Projection, Stmt, StructId, TryKind, TurnOp, Type, UnOp,
};
use proc_macro2::Span as TokenSpan;
use std::collections::{BTreeMap, BTreeSet};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::{Expr as SynExpr, FieldValue, Lit, Pat, Stmt as SynStmt, Token};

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

    fn check_expr(&mut self, expr: &SynExpr, expected: Option<&Type>) -> (Expr, Type) {
        match expr {
            SynExpr::Paren(p) => self.check_expr(&p.expr, expected),
            SynExpr::Group(g) => self.check_expr(&g.expr, expected),
            SynExpr::Lit(lit) => self.check_lit(&lit.lit, lit.span(), expected),
            SynExpr::Path(path) => self.check_path_expr(path, expected),
            SynExpr::Unary(un) => self.check_unary(un, expected),
            SynExpr::Binary(bin) => self.check_binary(bin, expected),
            SynExpr::Cast(cast) => self.check_cast(cast),
            SynExpr::Reference(reference) => self.check_reference(reference),
            SynExpr::Field(field) => self.check_field(field),
            SynExpr::Tuple(tuple) => self.check_tuple(tuple, expected),
            SynExpr::Struct(struct_expr) => self.check_struct_lit(struct_expr),
            SynExpr::Call(call) => self.check_call(call, expected),
            SynExpr::MethodCall(mcall) => self.check_method_call(mcall, expected),
            SynExpr::Block(block_expr) => {
                let block = self.check_block(&block_expr.block, expected);
                let ty = block.ty.clone();
                (Expr::Block(block), ty)
            }
            SynExpr::If(if_expr) => self.check_if(if_expr, expected),
            SynExpr::Match(match_expr) => self.check_match(match_expr, expected),
            SynExpr::Try(try_expr) => self.check_try(try_expr),
            SynExpr::Loop(loop_expr) => self.check_loop_expr(loop_expr, expected),
            SynExpr::Return(_) | SynExpr::Break(_) | SynExpr::Continue(_) => {
                let mut stmts = Vec::new();
                let mut dummy = Type::Never;
                self.lower_expr_stmt(expr, &mut stmts, &mut dummy);
                (Expr::Block(Block { stmts, tail: None, ty: Type::Never }), Type::Never)
            }
            other => {
                self.checker.error(other.span(), "unsupported expression in Quine Slice 1");
                (Expr::Unit, Type::Unit)
            }
        }
    }

    fn check_lit(&mut self, lit: &Lit, span: TokenSpan, expected: Option<&Type>) -> (Expr, Type) {
        match lit {
            Lit::Bool(b) => (Expr::Bool(b.value), Type::Bool),
            Lit::Char(c) => (Expr::Char(c.value()), Type::Char),
            Lit::Str(s) => {
                let blob = self.checker.intern_blob(s.value().as_bytes());
                (Expr::StaticStr(blob), Type::StaticStr)
            }
            Lit::Int(int_lit) => {
                let suffix = int_lit.suffix();
                let target = if !suffix.is_empty() {
                    let Some(t) = int_type_from_suffix(suffix) else {
                        self.checker.error(span, format!("integer suffix `{suffix}` is outside the Quine subset"));
                        return (Expr::Int { ty: IntType::I32, value: 0 }, Type::Int(IntType::I32));
                    };
                    t
                } else if let Some(Type::Int(t)) = expected {
                    *t
                } else {
                    IntType::I32
                };
                match parse_int_literal(int_lit, target, false) {
                    Ok(value) => (Expr::Int { ty: target, value }, Type::Int(target)),
                    Err(msg) => {
                        self.checker.error(span, msg);
                        (Expr::Int { ty: target, value: 0 }, Type::Int(target))
                    }
                }
            }
            Lit::Float(float_lit) => {
                let suffix = float_lit.suffix();
                let target = match suffix {
                    "f32" => FloatType::F32,
                    "f64" => FloatType::F64,
                    "" => {
                        if let Some(Type::Float(f)) = expected {
                            *f
                        } else {
                            FloatType::F64
                        }
                    }
                    other => {
                        self.checker.error(span, format!("float suffix `{other}` is outside the Quine subset"));
                        FloatType::F64
                    }
                };
                if let Ok(value) = float_lit.base10_parse::<f64>() {
                    (Expr::Float { ty: target, value }, Type::Float(target))
                } else {
                    self.checker.error(span, "invalid floating-point literal");
                    (Expr::Float { ty: target, value: 0.0 }, Type::Float(target))
                }
            }
            _ => {
                self.checker.error(span, "unsupported literal in Quine Slice 1");
                (Expr::Unit, Type::Unit)
            }
        }
    }

    fn check_path_expr(&mut self, path_expr: &syn::ExprPath, expected: Option<&Type>) -> (Expr, Type) {
        let segs: Vec<String> = path_expr.path.segments.iter().map(|s| s.ident.to_string()).collect();
        let seg_refs: Vec<&str> = segs.iter().map(String::as_str).collect();
        match seg_refs.as_slice() {
            ["None"] | ["Option", "None"] => {
                let inner_ty = if let Some(Type::Option(inner)) = expected {
                    (**inner).clone()
                } else {
                    self.checker.error(path_expr.span(), "`None` requires a known `Option<T>` type");
                    Type::Unit
                };
                (Expr::OptionNone { inner_ty: inner_ty.clone() }, Type::Option(Box::new(inner_ty)))
            }
            ["Upgrade", "Now"] => (Expr::TurnCall(TurnOp::EnumConst { value: 0, ty: Type::Upgrade }), Type::Upgrade),
            ["Upgrade", "Later"] => (Expr::TurnCall(TurnOp::EnumConst { value: 1, ty: Type::Upgrade }), Type::Upgrade),
            ["Level", "Debug"] => (Expr::TurnCall(TurnOp::EnumConst { value: 0, ty: Type::Level }), Type::Level),
            ["Level", "Info"] => (Expr::TurnCall(TurnOp::EnumConst { value: 1, ty: Type::Level }), Type::Level),
            ["Level", "Warn"] => (Expr::TurnCall(TurnOp::EnumConst { value: 2, ty: Type::Level }), Type::Level),
            ["Level", "Error"] => (Expr::TurnCall(TurnOp::EnumConst { value: 3, ty: Type::Level }), Type::Level),
            ["Why", "Closed"] => (Expr::TurnCall(TurnOp::EnumConst { value: 0, ty: Type::Why }), Type::Why),
            ["Why", "Faulted"] => (Expr::TurnCall(TurnOp::EnumConst { value: 1, ty: Type::Why }), Type::Why),
            ["TakeOverError", "Unwritten"] => (Expr::TurnCall(TurnOp::TakeOverErrorUnwritten), Type::TakeOverError),
            [type_name, const_name] if is_primitive_int_name(type_name) => {
                if let Some((ty, value)) = primitive_int_const(type_name, const_name) {
                    return (Expr::Int { ty, value }, Type::Int(ty));
                }
                self.checker.error(path_expr.span(), format!("unknown integer constant `{type_name}::{const_name}`"));
                (Expr::Unit, Type::Unit)
            }
            [type_name, const_name] if matches!(*type_name, "f32" | "f64") => {
                if let Some((ty, value)) = primitive_float_const(type_name, const_name) {
                    return (Expr::Float { ty, value }, Type::Float(ty));
                }
                self.checker.error(path_expr.span(), format!("unknown float constant `{type_name}::{const_name}`"));
                (Expr::Unit, Type::Unit)
            }
            [single] => {
                if let Some(lid) = self.lookup_local(single) {
                    self.consume_local(lid, path_expr.span());
                    let ty = self.locals[lid.0].ty.clone();
                    return (Expr::Load(Place { base: lid, projections: Vec::new(), ty: ty.clone() }), ty);
                }
                if let Some(val) = self.checker.consts.get(*single).cloned() {
                    return match val {
                        ConstVal::Bool(b) => (Expr::Bool(b), Type::Bool),
                        ConstVal::Char(c) => (Expr::Char(c), Type::Char),
                        ConstVal::Int { ty, value } => (Expr::Int { ty, value }, Type::Int(ty)),
                        ConstVal::Float { ty, value } => (Expr::Float { ty, value }, Type::Float(ty)),
                    };
                }
                if let Some(&sid) = self.checker.struct_by_name.get(*single)
                    && self.checker.structs[sid.0].fields.is_empty()
                {
                    return (Expr::StructLit { struct_id: sid, fields: Vec::new() }, Type::Struct(sid));
                }
                if *single == "Self"
                    && let Some(Type::Struct(sid)) = &self.self_ty
                    && self.checker.structs[sid.0].fields.is_empty()
                {
                    return (Expr::StructLit { struct_id: *sid, fields: Vec::new() }, Type::Struct(*sid));
                }
                self.checker.error(path_expr.span(), format!("unknown variable or constant `{single}`"));
                (Expr::Unit, Type::Unit)
            }
            [enum_name, variant_name] => {
                let enum_id = if *enum_name == "Self" {
                    match &self.self_ty {
                        Some(Type::Enum(id)) => Some(*id),
                        _ => None,
                    }
                } else {
                    self.checker.enum_by_name.get(*enum_name).copied()
                };
                if let Some(eid) = enum_id
                    && let Some(vidx) = self.checker.enums[eid.0].variants.iter().position(|v| v.name == *variant_name)
                {
                    if !self.checker.enums[eid.0].variants[vidx].fields.is_empty() {
                        self.checker.error(
                            path_expr.span(),
                            format!("enum variant `{enum_name}::{variant_name}` expects fields"),
                        );
                    }
                    return (Expr::EnumLit { enum_id: eid, variant: vidx, fields: Vec::new() }, Type::Enum(eid));
                }
                self.checker.error(path_expr.span(), format!("unknown path `{enum_name}::{variant_name}`"));
                (Expr::Unit, Type::Unit)
            }
            _ => {
                self.checker.error(path_expr.span(), "unsupported path expression in Quine Slice 1");
                (Expr::Unit, Type::Unit)
            }
        }
    }

    fn check_unary(&mut self, un: &syn::ExprUnary, expected: Option<&Type>) -> (Expr, Type) {
        match un.op {
            syn::UnOp::Neg(_) => {
                if let SynExpr::Lit(lit) = &*un.expr
                    && let Lit::Int(int_lit) = &lit.lit
                {
                    let suffix = int_lit.suffix();
                    let target = if !suffix.is_empty() {
                        let Some(t) = int_type_from_suffix(suffix) else {
                            self.checker.error(un.span(), format!("integer suffix `{suffix}` is outside Quine"));
                            return (Expr::Int { ty: IntType::I32, value: 0 }, Type::Int(IntType::I32));
                        };
                        t
                    } else if let Some(Type::Int(t)) = expected {
                        *t
                    } else {
                        IntType::I32
                    };
                    return match parse_int_literal(int_lit, target, true) {
                        Ok(value) => (Expr::Int { ty: target, value }, Type::Int(target)),
                        Err(msg) => {
                            self.checker.error(un.span(), msg);
                            (Expr::Int { ty: target, value: 0 }, Type::Int(target))
                        }
                    };
                }
                let (inner, ty) = self.check_expr(&un.expr, expected);
                match &ty {
                    Type::Int(int) if int.is_signed() => {
                        (Expr::Unary { op: UnOp::Neg, expr: Box::new(inner), ty: ty.clone() }, ty)
                    }
                    Type::Float(_) => (Expr::Unary { op: UnOp::Neg, expr: Box::new(inner), ty: ty.clone() }, ty),
                    _ => {
                        self.checker.error(un.span(), format!("cannot apply unary `-` to `{ty:?}`"));
                        (Expr::Unit, Type::Unit)
                    }
                }
            }
            syn::UnOp::Not(_) => {
                let (inner, ty) = self.check_expr(&un.expr, expected);
                match &ty {
                    Type::Bool | Type::Int(_) => {
                        (Expr::Unary { op: UnOp::Not, expr: Box::new(inner), ty: ty.clone() }, ty)
                    }
                    _ => {
                        self.checker.error(un.span(), format!("cannot apply `!` to `{ty:?}`"));
                        (Expr::Unit, Type::Unit)
                    }
                }
            }
            syn::UnOp::Deref(_) => {
                let Some((place, _)) = self.resolve_place(&SynExpr::Unary(un.clone()), false) else {
                    self.checker.error(un.span(), "dereference requires a reference place");
                    return (Expr::Unit, Type::Unit);
                };
                self.check_not_moved(place.base, un.span());
                let ty = place.ty.clone();
                if !self.is_copy(&ty) {
                    self.checker.error(un.span(), "cannot move out of a borrowed reference");
                }
                (Expr::Load(place), ty)
            }
            _ => {
                self.checker.error(un.span(), "unsupported unary operator");
                (Expr::Unit, Type::Unit)
            }
        }
    }

    #[allow(clippy::too_many_lines, reason = "exhaustive binary operator type-checking across all primitive types")]
    fn check_binary(&mut self, bin: &syn::ExprBinary, expected: Option<&Type>) -> (Expr, Type) {
        if matches!(bin.op, syn::BinOp::And(_) | syn::BinOp::Or(_)) {
            let op = if matches!(bin.op, syn::BinOp::And(_)) {
                LogicalOp::And
            } else {
                LogicalOp::Or
            };
            let (lhs, l_ty) = self.check_expr(&bin.left, Some(&Type::Bool));
            let saved_moved = self.moved.clone();
            let (rhs, r_ty) = self.check_expr(&bin.right, Some(&Type::Bool));
            self.moved.extend(saved_moved);
            if l_ty != Type::Bool || r_ty != Type::Bool {
                self.checker.error(bin.span(), "logical `&&`/`||` operands must be `bool`");
            }
            return (Expr::Logical { op, lhs: Box::new(lhs), rhs: Box::new(rhs) }, Type::Bool);
        }

        let op = match bin.op {
            syn::BinOp::Add(_) => BinOp::Add,
            syn::BinOp::Sub(_) => BinOp::Sub,
            syn::BinOp::Mul(_) => BinOp::Mul,
            syn::BinOp::Div(_) => BinOp::Div,
            syn::BinOp::Rem(_) => BinOp::Rem,
            syn::BinOp::BitAnd(_) => BinOp::BitAnd,
            syn::BinOp::BitOr(_) => BinOp::BitOr,
            syn::BinOp::BitXor(_) => BinOp::BitXor,
            syn::BinOp::Shl(_) => BinOp::Shl,
            syn::BinOp::Shr(_) => BinOp::Shr,
            syn::BinOp::Eq(_) => BinOp::Eq,
            syn::BinOp::Ne(_) => BinOp::Ne,
            syn::BinOp::Lt(_) => BinOp::Lt,
            syn::BinOp::Le(_) => BinOp::Le,
            syn::BinOp::Gt(_) => BinOp::Gt,
            syn::BinOp::Ge(_) => BinOp::Ge,
            _ => {
                self.checker.error(bin.span(), "unsupported binary operator");
                return (Expr::Unit, Type::Unit);
            }
        };

        if matches!(op, BinOp::Shl | BinOp::Shr) {
            let (lhs, l_ty) = self.check_expr(&bin.left, expected);
            let (rhs, r_ty) = self.check_expr(&bin.right, Some(&Type::Int(IntType::U32)));
            if !matches!(l_ty, Type::Int(_)) || !matches!(r_ty, Type::Int(_)) {
                self.checker.error(bin.span(), "shift operators require integer operands");
            }
            return (
                Expr::Binary {
                    op,
                    lhs: Box::new(lhs),
                    rhs: Box::new(rhs),
                    operand_ty: l_ty.clone(),
                    rhs_ty: r_ty,
                    result_ty: l_ty.clone(),
                },
                l_ty,
            );
        }

        let is_cmp = matches!(op, BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge);
        let operand_hint = if is_cmp {
            None
        } else {
            expected
        };

        let (lhs, l_ty, rhs, r_ty) = if is_untyped_int_expr(&bin.left) && !is_untyped_int_expr(&bin.right) {
            let (r_ir, r_t) = self.check_expr(&bin.right, operand_hint);
            let (l_ir, l_t) = self.check_expr(&bin.left, Some(&r_t));
            (l_ir, l_t, r_ir, r_t)
        } else {
            let (l_ir, l_t) = self.check_expr(&bin.left, operand_hint);
            let (r_ir, r_t) = self.check_expr(&bin.right, Some(&l_t));
            (l_ir, l_t, r_ir, r_t)
        };

        if l_ty != r_ty {
            self.checker.error(bin.span(), format!("binary operator type mismatch: `{l_ty:?}` vs `{r_ty:?}`"));
            let res = if is_cmp {
                Type::Bool
            } else {
                l_ty
            };
            return (Expr::Unit, res);
        }

        if matches!(op, BinOp::Rem) && matches!(l_ty, Type::Float(_)) {
            self.checker.error(bin.span(), "float remainder `%` is outside the Quine subset");
            return (Expr::Unit, l_ty);
        }

        let valid_operand = match op {
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div => matches!(l_ty, Type::Int(_) | Type::Float(_)),
            BinOp::Rem => matches!(l_ty, Type::Int(_)),
            BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor => matches!(l_ty, Type::Int(_) | Type::Bool),
            BinOp::Eq | BinOp::Ne => matches!(
                l_ty,
                Type::Int(_)
                    | Type::Float(_)
                    | Type::Bool
                    | Type::Char
                    | Type::Time
                    | Type::WallTime
                    | Type::Level
                    | Type::Upgrade
                    | Type::Why
                    | Type::ActorRef
            ),
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                matches!(l_ty, Type::Int(_) | Type::Float(_) | Type::Char | Type::Time | Type::WallTime)
            }
            BinOp::Shl | BinOp::Shr => true,
        };
        if !valid_operand {
            self.checker.error(bin.span(), format!("operator `{op:?}` is not supported on `{l_ty:?}`"));
            let res = if is_cmp {
                Type::Bool
            } else {
                l_ty
            };
            return (Expr::Unit, res);
        }

        let result_ty = if is_cmp {
            Type::Bool
        } else {
            l_ty.clone()
        };
        (
            Expr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                operand_ty: l_ty,
                rhs_ty: r_ty,
                result_ty: result_ty.clone(),
            },
            result_ty,
        )
    }

    fn check_int_pair(
        &mut self,
        a: &SynExpr,
        b: &SynExpr,
        hint: Option<&Type>,
        span: TokenSpan,
    ) -> (Expr, Expr, IntType) {
        let (a_ir, a_ty, b_ir, b_ty) = if is_untyped_int_expr(a) && !is_untyped_int_expr(b) {
            let (b_ir, b_ty) = self.check_expr(b, hint);
            let (a_ir, a_ty) = self.check_expr(a, Some(&b_ty));
            (a_ir, a_ty, b_ir, b_ty)
        } else {
            let (a_ir, a_ty) = self.check_expr(a, hint);
            let (b_ir, b_ty) = self.check_expr(b, Some(&a_ty));
            (a_ir, a_ty, b_ir, b_ty)
        };
        match (&a_ty, &b_ty) {
            (Type::Int(t1), Type::Int(t2)) if t1 == t2 => (a_ir, b_ir, *t1),
            _ => {
                self.checker.error(
                    span,
                    format!("range bounds must have the same integer type, got `{a_ty:?}` and `{b_ty:?}`"),
                );
                (a_ir, b_ir, IntType::I32)
            }
        }
    }

    fn check_cast(&mut self, cast: &syn::ExprCast) -> (Expr, Type) {
        let Some(target) = self.checker.resolve_syn_type(&cast.ty, self.self_ty.as_ref()) else {
            return (Expr::Unit, Type::Unit);
        };
        let (inner, from) = self.check_expr(&cast.expr, None);
        let allowed = match (&from, &target) {
            (Type::Int(_) | Type::Float(_), Type::Int(_) | Type::Float(_))
            | (Type::Bool, Type::Int(_))
            | (Type::Char, Type::Int(IntType::U32 | IntType::U64 | IntType::I32 | IntType::I64))
            | (Type::Int(IntType::U8), Type::Char) => true,
            (a, b) if a == b => true,
            _ => false,
        };
        if !allowed {
            self.checker.error(cast.span(), format!("unsupported cast from `{from:?}` to `{target:?}`"));
            return (Expr::Unit, target);
        }
        (Expr::Cast { expr: Box::new(inner), from, to: target.clone() }, target)
    }

    fn check_reference(&mut self, reference: &syn::ExprReference) -> (Expr, Type) {
        let mutable = reference.mutability.is_some();
        if let Some((place, writable)) = self.resolve_place(&reference.expr, true) {
            self.check_not_moved(place.base, reference.span());
            if mutable && !writable {
                self.checker.error(reference.span(), "cannot mutably borrow an immutable binding or shared reference");
            }
            let inner = place.ty.clone();
            let ty = Type::Ref { mutable, inner: Box::new(inner) };
            return (Expr::AddrOf { mutable, place }, ty);
        }
        let (val, val_ty) = self.check_expr(&reference.expr, None);
        let tmp = self.alloc_temp(val_ty.clone(), mutable);
        self.locals[tmp.0].addr_taken = true;
        let place = Place { base: tmp, projections: Vec::new(), ty: val_ty.clone() };
        let ref_ty = Type::Ref { mutable, inner: Box::new(val_ty) };
        let block = Block {
            stmts: vec![Stmt::Let { local: tmp, init: Some(val) }],
            tail: Some(Box::new(Expr::AddrOf { mutable, place })),
            ty: ref_ty.clone(),
        };
        (Expr::Block(block), ref_ty)
    }

    fn check_field(&mut self, field: &syn::ExprField) -> (Expr, Type) {
        if let SynExpr::Field(outer) = &*field.base
            && let syn::Member::Named(form_ident) = &outer.member
            && form_ident == "form"
            && let syn::Member::Named(field_ident) = &field.member
        {
            let portable_struct = if let Some((place, _)) = self.resolve_place(&outer.base, false) {
                if let Type::Portable(struct_id) = place.ty {
                    self.check_not_moved(place.base, outer.base.span());
                    Some(struct_id)
                } else {
                    None
                }
            } else {
                None
            };
            if let Some(struct_id) = portable_struct {
                let field_name = field_ident.to_string();
                let found = self.checker.structs[struct_id.0]
                    .fields
                    .iter()
                    .enumerate()
                    .find(|(_, f)| f.name == field_name)
                    .map(|(i, f)| (i, f.ty.clone()));
                if let Some((field_index, field_ty)) = found {
                    let name_blob = self.checker.intern_blob(field_name.as_bytes());
                    let res_ty = Type::Result {
                        ok: Box::new(Type::Option(Box::new(field_ty.clone()))),
                        err: Box::new(Type::TakeOverError),
                    };
                    return (Expr::TurnCall(TurnOp::OldField { struct_id, field_index, name_blob, field_ty }), res_ty);
                }
                self.checker.error(field.member.span(), format!("unknown field `{field_name}` on `Portable` state"));
                return (Expr::Unit, Type::Unit);
            }
        }

        if let Some((place, _)) = self.resolve_place(&SynExpr::Field(field.clone()), false) {
            self.check_not_moved(place.base, field.span());
            let ty = place.ty.clone();
            if !self.is_copy(&ty) && place.projections.iter().any(|p| matches!(p, Projection::Deref { .. })) {
                self.checker.error(field.span(), "cannot move non-`Copy` field out of a reference");
            }
            return (Expr::Load(place), ty);
        }

        let (base_ir, base_ty) = self.check_expr(&field.base, None);
        let tmp = self.alloc_temp(base_ty.clone(), false);
        let Some((proj, field_ty)) = self.field_projection(&base_ty, &field.member, field.span()) else {
            return (Expr::Unit, Type::Unit);
        };
        let place = Place { base: tmp, projections: vec![proj], ty: field_ty.clone() };
        let block = Block {
            stmts: vec![Stmt::Let { local: tmp, init: Some(base_ir) }],
            tail: Some(Box::new(Expr::Load(place))),
            ty: field_ty.clone(),
        };
        (Expr::Block(block), field_ty)
    }

    fn resolve_place(&mut self, expr: &SynExpr, mark_addr_taken: bool) -> Option<(Place, bool)> {
        match expr {
            SynExpr::Paren(p) => self.resolve_place(&p.expr, mark_addr_taken),
            SynExpr::Path(path) if path.path.segments.len() == 1 => {
                let name = path.path.segments[0].ident.to_string();
                let lid = self.lookup_local(&name)?;
                if mark_addr_taken {
                    self.locals[lid.0].addr_taken = true;
                }
                let ty = self.locals[lid.0].ty.clone();
                let writable = self.locals[lid.0].mutable;
                Some((Place { base: lid, projections: Vec::new(), ty }, writable))
            }
            SynExpr::Unary(un) if matches!(un.op, syn::UnOp::Deref(_)) => {
                let (mut place, _) = self.resolve_place(&un.expr, false)?;
                let Type::Ref { mutable, inner } = place.ty else {
                    return None;
                };
                let inner_ty = (*inner).clone();
                place.projections.push(Projection::Deref { inner_ty: inner_ty.clone() });
                place.ty = inner_ty;
                Some((place, mutable))
            }
            SynExpr::Field(field) => {
                let (mut place, mut writable) = self.resolve_place(&field.base, mark_addr_taken)?;
                if let Type::Ref { mutable, inner } = &place.ty {
                    writable = *mutable;
                    let inner_ty = (**inner).clone();
                    place.projections.push(Projection::Deref { inner_ty: inner_ty.clone() });
                    place.ty = inner_ty;
                }
                let (proj, field_ty) = self.field_projection(&place.ty, &field.member, field.span())?;
                place.projections.push(proj);
                place.ty = field_ty;
                Some((place, writable))
            }
            _ => None,
        }
    }

    fn field_projection(
        &mut self,
        base_ty: &Type,
        member: &syn::Member,
        span: TokenSpan,
    ) -> Option<(Projection, Type)> {
        match (base_ty, member) {
            (Type::Struct(sid), syn::Member::Named(ident)) => {
                let name = ident.to_string();
                let found = self.checker.structs[sid.0]
                    .fields
                    .iter()
                    .enumerate()
                    .find(|(_, f)| f.name == name)
                    .map(|(i, f)| (i, f.ty.clone()));
                if let Some((index, field_ty)) = found {
                    Some((Projection::Field { index, field_ty: field_ty.clone() }, field_ty))
                } else {
                    self.checker
                        .error(span, format!("no field `{name}` on struct `{}`", self.checker.structs[sid.0].name));
                    None
                }
            }
            (Type::Struct(sid), syn::Member::Unnamed(idx)) => {
                let index = idx.index as usize;
                let Some(field) = self.checker.structs[sid.0].fields.get(index) else {
                    self.checker.error(span, format!("tuple struct field index `{index}` out of bounds"));
                    return None;
                };
                let field_ty = field.ty.clone();
                Some((Projection::Field { index, field_ty: field_ty.clone() }, field_ty))
            }
            (Type::Tuple(elems), syn::Member::Unnamed(idx)) => {
                let index = idx.index as usize;
                let Some(elem_ty) = elems.get(index).cloned() else {
                    self.checker.error(span, format!("tuple index `{index}` out of bounds"));
                    return None;
                };
                Some((Projection::TupleIndex { index, elem_ty: elem_ty.clone() }, elem_ty))
            }
            _ => {
                self.checker.error(span, format!("cannot access field on `{base_ty:?}`"));
                None
            }
        }
    }

    fn check_tuple(&mut self, tuple: &syn::ExprTuple, expected: Option<&Type>) -> (Expr, Type) {
        if tuple.elems.is_empty() {
            return (Expr::Unit, Type::Unit);
        }
        let expected_elems = match expected {
            Some(Type::Tuple(elems)) if elems.len() == tuple.elems.len() => Some(elems.as_slice()),
            _ => None,
        };
        let mut ir_elems = Vec::with_capacity(tuple.elems.len());
        let mut tys = Vec::with_capacity(tuple.elems.len());
        for (i, elem) in tuple.elems.iter().enumerate() {
            let hint = expected_elems.and_then(|es| es.get(i));
            let (ir, ty) = self.check_expr(elem, hint);
            if matches!(ty, Type::Ref { .. }) {
                self.checker.error(elem.span(), "cannot store a reference inside a tuple");
            }
            ir_elems.push(ir);
            tys.push(ty);
        }
        let ty = Type::Tuple(tys);
        (Expr::TupleLit { elems: ir_elems, ty: ty.clone() }, ty)
    }

    fn check_struct_lit(&mut self, lit: &syn::ExprStruct) -> (Expr, Type) {
        if lit.rest.is_some() {
            self.checker.error(lit.span(), "struct update syntax `..base` is outside Quine Slice 1");
        }
        let segs: Vec<String> = lit.path.segments.iter().map(|s| s.ident.to_string()).collect();
        if segs.len() == 2 {
            let enum_id = if segs[0] == "Self" {
                match &self.self_ty {
                    Some(Type::Enum(id)) => Some(*id),
                    _ => None,
                }
            } else {
                self.checker.enum_by_name.get(&segs[0]).copied()
            };
            if let Some(eid) = enum_id
                && let Some(vidx) = self.checker.enums[eid.0].variants.iter().position(|v| v.name == segs[1])
            {
                let vfields = self.checker.enums[eid.0].variants[vidx].fields.clone();
                let ordered = self.lower_named_fields(&vfields, &lit.fields, lit.span());
                return (Expr::EnumLit { enum_id: eid, variant: vidx, fields: ordered }, Type::Enum(eid));
            }
        }
        let sid = if segs.len() == 1 && segs[0] == "Self" {
            match &self.self_ty {
                Some(Type::Struct(id)) => Some(*id),
                _ => None,
            }
        } else if segs.len() == 1 {
            self.checker.struct_by_name.get(&segs[0]).copied()
        } else {
            None
        };
        let Some(struct_id) = sid else {
            self.checker.error(lit.path.span(), "unknown struct type in literal");
            return (Expr::Unit, Type::Unit);
        };
        let sfields = self.checker.structs[struct_id.0].fields.clone();
        let ordered = self.lower_named_fields(&sfields, &lit.fields, lit.span());
        (Expr::StructLit { struct_id, fields: ordered }, Type::Struct(struct_id))
    }

    fn lower_named_fields(
        &mut self,
        defs: &[FieldDef],
        written: &Punctuated<FieldValue, Token![,]>,
        span: TokenSpan,
    ) -> Vec<Expr> {
        let mut by_name: BTreeMap<String, Expr> = BTreeMap::new();
        for fv in written {
            let syn::Member::Named(ident) = &fv.member else {
                self.checker.error(fv.span(), "expected named field");
                continue;
            };
            let name = ident.to_string();
            let expected = defs.iter().find(|f| f.name == name).map(|f| f.ty.clone());
            let Some(exp_ty) = expected else {
                self.checker.error(ident.span(), format!("unknown field `{name}`"));
                continue;
            };
            let (ir, got_ty) = self.check_expr(&fv.expr, Some(&exp_ty));
            if !types_compatible(&got_ty, &exp_ty) {
                self.checker.error(fv.expr.span(), format!("field `{name}` expected `{exp_ty:?}`, got `{got_ty:?}`"));
            }
            by_name.insert(name, ir);
        }
        let mut ordered = Vec::with_capacity(defs.len());
        for def in defs {
            if let Some(ir) = by_name.remove(&def.name) {
                ordered.push(ir);
            } else {
                self.checker.error(span, format!("missing field `{}`", def.name));
                ordered.push(Expr::Unit);
            }
        }
        ordered
    }

    #[allow(clippy::too_many_lines, reason = "checks built-in constructors, associated functions, and user calls")]
    fn check_call(&mut self, call: &syn::ExprCall, expected: Option<&Type>) -> (Expr, Type) {
        let SynExpr::Path(path_expr) = &*call.func else {
            self.checker.error(call.func.span(), "indirect function calls are outside the Quine subset");
            return (Expr::Unit, Type::Unit);
        };
        let segs: Vec<String> = path_expr.path.segments.iter().map(|s| s.ident.to_string()).collect();
        let seg_refs: Vec<&str> = segs.iter().map(String::as_str).collect();

        match seg_refs.as_slice() {
            ["Some"] | ["Option", "Some"] => {
                if call.args.len() != 1 {
                    self.checker.error(call.span(), "`Some` expects 1 argument");
                    return (Expr::Unit, Type::Unit);
                }
                let inner_hint = match expected {
                    Some(Type::Option(inner)) => Some(inner.as_ref()),
                    _ => None,
                };
                let (val, ty) = self.check_expr(&call.args[0], inner_hint);
                return (Expr::OptionSome { value: Box::new(val), inner_ty: ty.clone() }, Type::Option(Box::new(ty)));
            }
            ["Ok"] | ["Result", "Ok"] => {
                if call.args.len() != 1 {
                    self.checker.error(call.span(), "`Ok` expects 1 argument");
                    return (Expr::Unit, Type::Unit);
                }
                let (ok_hint, err_ty) = match expected {
                    Some(Type::Result { ok, err }) => (Some(ok.as_ref()), (**err).clone()),
                    _ => (None, Type::Fault),
                };
                let (val, ok_ty) = self.check_expr(&call.args[0], ok_hint);
                return (
                    Expr::ResultOk { value: Box::new(val), ok_ty: ok_ty.clone(), err_ty: err_ty.clone() },
                    Type::Result { ok: Box::new(ok_ty), err: Box::new(err_ty) },
                );
            }
            ["Err"] | ["Result", "Err"] => {
                if call.args.len() != 1 {
                    self.checker.error(call.span(), "`Err` expects 1 argument");
                    return (Expr::Unit, Type::Unit);
                }
                let (ok_ty, err_hint) = match expected {
                    Some(Type::Result { ok, err }) => ((**ok).clone(), Some(err.as_ref())),
                    _ => (Type::Unit, None),
                };
                let (val, err_ty) = self.check_expr(&call.args[0], err_hint);
                return (
                    Expr::ResultErr { error: Box::new(val), ok_ty: ok_ty.clone(), err_ty: err_ty.clone() },
                    Type::Result { ok: Box::new(ok_ty), err: Box::new(err_ty) },
                );
            }
            ["Fault", "bare"] => {
                let Some(kind_id) = self.turbofish_kind_id(path_expr.path.segments.last()) else {
                    self.checker.error(call.span(), "`Fault::bare::<K>()` requires a kind type argument");
                    return (Expr::Unit, Type::Fault);
                };
                return (Expr::TurnCall(TurnOp::FaultBare { kind_id }), Type::Fault);
            }
            ["Fault", "of"] => {
                if call.args.len() != 1 {
                    self.checker.error(call.span(), "`Fault::of(&val)` expects 1 argument");
                    return (Expr::Unit, Type::Fault);
                }
                let (arg_ir, arg_ty) = self.check_expr(&call.args[0], None);
                let payload_ty = match &arg_ty {
                    Type::Ref { inner, .. } => (**inner).clone(),
                    other => other.clone(),
                };
                let Some(kind_id) = self.checker.kind_id_of_type(&payload_ty) else {
                    self.checker.error(call.args[0].span(), "`Fault::of` argument must be a kind");
                    return (Expr::Unit, Type::Fault);
                };
                let payload_expr = match arg_ty {
                    Type::Ref { .. } => self.deref_expr(arg_ir, &payload_ty),
                    _ => arg_ir,
                };
                return (
                    Expr::TurnCall(TurnOp::FaultOf {
                        kind_id: u64::from_le_bytes(kind_id.plain_bytes()),
                        payload: Box::new(payload_expr),
                        payload_ty,
                    }),
                    Type::Fault,
                );
            }
            ["TakeOverError", "missing"] => {
                if call.args.len() != 1 {
                    self.checker.error(call.span(), "`TakeOverError::missing(\"field\")` expects 1 string literal");
                    return (Expr::TurnCall(TurnOp::TakeOverErrorUnwritten), Type::TakeOverError);
                }
                if let SynExpr::Lit(lit) = &call.args[0]
                    && let Lit::Str(s) = &lit.lit
                {
                    let msg = format!("missing field `{}`", s.value());
                    let blob = self.checker.intern_blob(msg.as_bytes());
                    return (Expr::TurnCall(TurnOp::TakeOverErrorMissing { blob }), Type::TakeOverError);
                }
                self.checker.error(call.args[0].span(), "`TakeOverError::missing` expects a string literal");
                return (Expr::TurnCall(TurnOp::TakeOverErrorUnwritten), Type::TakeOverError);
            }
            [single] => {
                if let Some(&func_id) = self.checker.free_fns.get(*single) {
                    return self.lower_func_call(func_id, &call.args, call.span());
                }
                if let Some(&sid) = self.checker.struct_by_name.get(*single)
                    && self.checker.structs[sid.0].is_tuple
                {
                    let fields = self.checker.structs[sid.0].fields.clone();
                    let args = self.lower_positional_fields(&fields, &call.args, call.span());
                    return (Expr::StructLit { struct_id: sid, fields: args }, Type::Struct(sid));
                }
            }
            [owner, member] => {
                let owner_ty = if *owner == "Self" {
                    self.self_ty.clone()
                } else if let Some(&sid) = self.checker.struct_by_name.get(*owner) {
                    Some(Type::Struct(sid))
                } else if let Some(&eid) = self.checker.enum_by_name.get(*owner) {
                    Some(Type::Enum(eid))
                } else {
                    None
                };
                match owner_ty {
                    Some(Type::Struct(sid)) => {
                        if let Some(&func_id) = self.checker.struct_methods.get(&(sid, (*member).to_owned())) {
                            return self.lower_func_call(func_id, &call.args, call.span());
                        }
                    }
                    Some(Type::Enum(eid)) => {
                        if let Some(vidx) = self.checker.enums[eid.0].variants.iter().position(|v| v.name == *member) {
                            let fields = self.checker.enums[eid.0].variants[vidx].fields.clone();
                            let args = self.lower_positional_fields(&fields, &call.args, call.span());
                            return (Expr::EnumLit { enum_id: eid, variant: vidx, fields: args }, Type::Enum(eid));
                        }
                        if let Some(&func_id) = self.checker.enum_methods.get(&(eid, (*member).to_owned())) {
                            return self.lower_func_call(func_id, &call.args, call.span());
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }

        self.checker.error(call.span(), "unknown function or constructor call");
        (Expr::Unit, Type::Unit)
    }

    fn lower_positional_fields(
        &mut self,
        defs: &[FieldDef],
        args: &Punctuated<SynExpr, Token![,]>,
        span: TokenSpan,
    ) -> Vec<Expr> {
        if defs.len() != args.len() {
            self.checker.error(span, format!("expected {} arguments, got {}", defs.len(), args.len()));
        }
        let mut out = Vec::with_capacity(defs.len());
        for (i, def) in defs.iter().enumerate() {
            if let Some(arg) = args.get(i) {
                let (ir, got) = self.check_expr(arg, Some(&def.ty));
                if !types_compatible(&got, &def.ty) {
                    self.checker.error(arg.span(), format!("argument {i} expected `{:?}`, got `{got:?}`", def.ty));
                }
                out.push(ir);
            } else {
                out.push(Expr::Unit);
            }
        }
        out
    }

    fn lower_func_call(
        &mut self,
        func_id: FuncId,
        args: &Punctuated<SynExpr, Token![,]>,
        span: TokenSpan,
    ) -> (Expr, Type) {
        let sig = self.checker.func_sigs[func_id.0].clone();
        if sig.param_tys.len() != args.len() {
            self.checker.error(
                span,
                format!("function `{}` expects {} arguments, got {}", sig.name, sig.param_tys.len(), args.len()),
            );
            return (Expr::Unit, sig.ret_ty);
        }
        let mut ir_args = Vec::with_capacity(args.len());
        let mut mut_borrows = BTreeSet::new();
        for (arg, expected) in args.iter().zip(&sig.param_tys) {
            let (ir, got) = self.check_expr(arg, Some(expected));
            if let Expr::AddrOf { mutable: true, ref place } = ir
                && !mut_borrows.insert(place.base)
            {
                self.checker.error(arg.span(), "cannot borrow the same variable mutably more than once in one call");
            }
            if !types_compatible(&got, expected) {
                self.checker.error(arg.span(), format!("argument expected `{expected:?}`, got `{got:?}`"));
            }
            ir_args.push(ir);
        }
        (Expr::Call { func: func_id, args: ir_args, ret_ty: sig.ret_ty.clone() }, sig.ret_ty)
    }

    #[allow(
        clippy::too_many_lines,
        reason = "dispatches turn/context methods, built-in type methods, and user impl methods"
    )]
    fn check_method_call(&mut self, mcall: &syn::ExprMethodCall, expected: Option<&Type>) -> (Expr, Type) {
        let method = mcall.method.to_string();

        // Chained `turn.to(target).send(&msg)` / `turn.to(target).ask(&req, &ctx)`!
        if let SynExpr::MethodCall(inner_call) = &*mcall.receiver
            && inner_call.method == "to"
            && inner_call.args.len() == 1
        {
            let ctx_is_turn = if let Some((place, _)) = self.resolve_place(&inner_call.receiver, false)
                && matches!(place.ty, Type::TurnCtx | Type::BeginningCtx | Type::EndingCtx)
            {
                self.check_not_moved(place.base, inner_call.receiver.span());
                true
            } else {
                let (_ctx_ir, ctx_ty) = self.check_expr(&inner_call.receiver, None);
                matches!(ctx_ty, Type::TurnCtx | Type::BeginningCtx | Type::EndingCtx)
            };
            if ctx_is_turn {
                let (target_ir, target_ty) = self.check_expr(&inner_call.args[0], Some(&Type::ActorRef));
                if target_ty != Type::ActorRef {
                    self.checker.error(inner_call.args[0].span(), "`to(...)` expects an actor reference");
                }
                if method == "send" && mcall.args.len() == 1 {
                    let (msg_ir, msg_ty) = self.unwrap_ref_arg(&mcall.args[0]);
                    let Some(kind_id) = self.checker.kind_id_of_type(&msg_ty) else {
                        self.checker.error(mcall.args[0].span(), "`send` argument must be a kind");
                        return (Expr::Unit, Type::Result { ok: Box::new(Type::Unit), err: Box::new(Type::Fault) });
                    };
                    return (
                        Expr::TurnCall(TurnOp::Send {
                            target: Box::new(target_ir),
                            kind_id: u64::from_le_bytes(kind_id.plain_bytes()),
                            msg: Box::new(msg_ir),
                            msg_ty,
                        }),
                        Type::Result { ok: Box::new(Type::Unit), err: Box::new(Type::Fault) },
                    );
                }
                if method == "ask" && mcall.args.len() == 2 {
                    let (req_ir, req_ty) = self.unwrap_ref_arg(&mcall.args[0]);
                    let (ctx_ir, ctx_ty) = self.unwrap_ref_arg(&mcall.args[1]);
                    let Some(req_kind_id) = self.checker.kind_id_of_type(&req_ty) else {
                        self.checker.error(mcall.args[0].span(), "`ask` request must be a kind");
                        return (Expr::Unit, Type::Result { ok: Box::new(Type::Unit), err: Box::new(Type::Fault) });
                    };
                    let answer_kind_id = self.turbofish_kind_id_from_args(mcall.turbofish.as_ref()).unwrap_or(0);
                    return (
                        Expr::TurnCall(TurnOp::Ask {
                            target: Box::new(target_ir),
                            kind_id: u64::from_le_bytes(req_kind_id.plain_bytes()),
                            req: Box::new(req_ir),
                            req_ty,
                            answer_kind_id,
                            ctx: Box::new(ctx_ir),
                            ctx_ty,
                            due_nanos: None,
                        }),
                        Type::Result { ok: Box::new(Type::Unit), err: Box::new(Type::Fault) },
                    );
                }
            }
        }

        // Check receiver type without prematurely consuming a place when calling a `&self` / `&mut self` method or
        // actor context reborrow (`&mut Turn`, `&mut Beginning`, `&mut Ending`).
        if let Some((mut place, writable)) = self.resolve_place(&mcall.receiver, false) {
            let base_ty = match &place.ty {
                Type::Ref { inner, .. } => (**inner).clone(),
                other => other.clone(),
            };
            if matches!(base_ty, Type::TurnCtx | Type::BeginningCtx | Type::EndingCtx) {
                self.check_not_moved(place.base, mcall.receiver.span());
                return self.check_ctx_method(&base_ty, &method, mcall, expected);
            }
            if let Type::Option(inner) = &base_ty {
                match method.as_str() {
                    "take" if mcall.args.is_empty() => {
                        self.check_not_moved(place.base, mcall.receiver.span());
                        let is_mut = match &place.ty {
                            Type::Ref { mutable, inner: opt_inner } => {
                                let m = *mutable;
                                let deref_ty = (**opt_inner).clone();
                                place.projections.push(Projection::Deref { inner_ty: deref_ty.clone() });
                                place.ty = deref_ty;
                                m
                            }
                            _ => writable,
                        };
                        if !is_mut {
                            self.checker
                                .error(mcall.receiver.span(), "cannot call `Option::take` on immutable binding");
                        }
                        let opt_ty = Type::Option(inner.clone());
                        let tmp = self.alloc_temp(opt_ty.clone(), false);
                        let block = Block {
                            stmts: vec![
                                Stmt::Let { local: tmp, init: Some(Expr::Load(place.clone())) },
                                Stmt::Assign { place, value: Expr::OptionNone { inner_ty: (**inner).clone() } },
                            ],
                            tail: Some(Box::new(Expr::Load(Place {
                                base: tmp,
                                projections: Vec::new(),
                                ty: opt_ty.clone(),
                            }))),
                            ty: opt_ty.clone(),
                        };
                        return (Expr::Block(block), opt_ty);
                    }
                    "is_some" | "is_none" if mcall.args.is_empty() => {
                        self.check_not_moved(place.base, mcall.receiver.span());
                        if let Type::Ref { inner: opt_inner, .. } = &place.ty {
                            let deref_ty = (**opt_inner).clone();
                            place.projections.push(Projection::Deref { inner_ty: deref_ty.clone() });
                            place.ty = deref_ty;
                        }
                        return self.check_option_method(
                            (**inner).clone(),
                            Expr::Load(place),
                            &method,
                            &mcall.args,
                            mcall.span(),
                        );
                    }
                    _ => {}
                }
            }
            if let Type::Result { ok, err } = &base_ty
                && matches!(method.as_str(), "is_ok" | "is_err")
                && mcall.args.is_empty()
            {
                self.check_not_moved(place.base, mcall.receiver.span());
                if let Type::Ref { inner: res_inner, .. } = &place.ty {
                    let deref_ty = (**res_inner).clone();
                    place.projections.push(Projection::Deref { inner_ty: deref_ty.clone() });
                    place.ty = deref_ty;
                }
                return self.check_result_method(
                    (**ok).clone(),
                    (**err).clone(),
                    Expr::Load(place),
                    &method,
                    &mcall.args,
                    mcall.span(),
                );
            }
            if let Some(func_id) = self.lookup_user_method(&base_ty, &method) {
                return self.lower_user_method_call(
                    func_id,
                    &mcall.receiver,
                    Some((place, writable)),
                    &mcall.args,
                    mcall.span(),
                );
            }
        }

        let (recv_ir, recv_ty) = self.check_expr(&mcall.receiver, None);
        let deref_ty = match &recv_ty {
            Type::Ref { inner, .. } => (**inner).clone(),
            other => other.clone(),
        };

        if let Some(func_id) = self.lookup_user_method(&deref_ty, &method) {
            return self.lower_user_method_call_on_val(func_id, recv_ir, recv_ty, &mcall.args, mcall.span());
        }

        match &deref_ty {
            Type::Int(int_ty) => self.check_int_method(*int_ty, recv_ir, &method, &mcall.args, mcall.span()),
            Type::Float(float_ty) => self.check_float_method(*float_ty, recv_ir, &method, &mcall.args, mcall.span()),
            Type::Option(inner) => {
                self.check_option_method(inner.as_ref().clone(), recv_ir, &method, &mcall.args, mcall.span())
            }
            Type::Result { ok, err } => self.check_result_method(
                ok.as_ref().clone(),
                err.as_ref().clone(),
                recv_ir,
                &method,
                &mcall.args,
                mcall.span(),
            ),
            Type::Time if method == "nanos" && mcall.args.is_empty() => {
                (Expr::TurnCall(TurnOp::TimeNanos(Box::new(recv_ir))), Type::Int(IntType::U64))
            }
            Type::WallTime if method == "millis" && mcall.args.is_empty() => {
                (Expr::TurnCall(TurnOp::WallTimeMillis(Box::new(recv_ir))), Type::Int(IntType::U64))
            }
            Type::Ended => match method.as_str() {
                "actor" => (Expr::TurnCall(TurnOp::EndedActor(Box::new(recv_ir))), Type::ActorRef),
                "is_closed" => (Expr::TurnCall(TurnOp::EndedIsClosed(Box::new(recv_ir))), Type::Bool),
                "is_failed" => (Expr::TurnCall(TurnOp::EndedIsFailed(Box::new(recv_ir))), Type::Bool),
                "is_earlier" => (Expr::TurnCall(TurnOp::EndedIsEarlier(Box::new(recv_ir))), Type::Bool),
                _ => {
                    self.checker.error(mcall.method.span(), format!("unknown method `{method}` on `Ended`"));
                    (Expr::Unit, Type::Unit)
                }
            },
            Type::TurnCtx | Type::BeginningCtx | Type::EndingCtx => {
                self.check_ctx_method(&deref_ty, &method, mcall, expected)
            }
            _ => {
                self.checker.error(mcall.method.span(), format!("unknown method `{method}` on `{deref_ty:?}`"));
                (Expr::Unit, Type::Unit)
            }
        }
    }

    fn lookup_user_method(&self, ty: &Type, method: &str) -> Option<FuncId> {
        match ty {
            Type::Struct(sid) => self.checker.struct_methods.get(&(*sid, method.to_owned())).copied(),
            Type::Enum(eid) => self.checker.enum_methods.get(&(*eid, method.to_owned())).copied(),
            _ => None,
        }
    }

    fn lower_user_method_call(
        &mut self,
        func_id: FuncId,
        recv_expr: &SynExpr,
        place_info: Option<(Place, bool)>,
        args: &Punctuated<SynExpr, Token![,]>,
        span: TokenSpan,
    ) -> (Expr, Type) {
        let sig = self.checker.func_sigs[func_id.0].clone();
        if sig.param_tys.len() != args.len() + 1 {
            self.checker.error(
                span,
                format!("method `{}` expects {} arguments", sig.name, sig.param_tys.len().saturating_sub(1)),
            );
            return (Expr::Unit, sig.ret_ty);
        }
        let self_param = &sig.param_tys[0];
        let recv_ir = if let (Type::Ref { mutable, .. }, Some((place, writable))) = (self_param, place_info) {
            self.check_not_moved(place.base, recv_expr.span());
            if let Type::Ref { mutable: ref_mut, .. } = &place.ty {
                if *mutable && !*ref_mut {
                    self.checker.error(recv_expr.span(), "cannot call `&mut self` method on shared reference");
                }
                Expr::Load(place)
            } else {
                if *mutable && !writable {
                    self.checker.error(recv_expr.span(), "cannot call `&mut self` method on immutable binding");
                }
                self.locals[place.base.0].addr_taken = true;
                Expr::AddrOf { mutable: *mutable, place }
            }
        } else {
            let (ir, _) = self.check_expr(recv_expr, Some(self_param));
            ir
        };
        let mut ir_args = Vec::with_capacity(args.len() + 1);
        ir_args.push(recv_ir);
        for (arg, expected) in args.iter().zip(&sig.param_tys[1..]) {
            let (ir, got) = self.check_expr(arg, Some(expected));
            if !types_compatible(&got, expected) {
                self.checker.error(arg.span(), format!("argument expected `{expected:?}`, got `{got:?}`"));
            }
            ir_args.push(ir);
        }
        (Expr::Call { func: func_id, args: ir_args, ret_ty: sig.ret_ty.clone() }, sig.ret_ty)
    }

    fn lower_user_method_call_on_val(
        &mut self,
        func_id: FuncId,
        recv_ir: Expr,
        recv_ty: Type,
        args: &Punctuated<SynExpr, Token![,]>,
        span: TokenSpan,
    ) -> (Expr, Type) {
        let sig = self.checker.func_sigs[func_id.0].clone();
        if sig.param_tys.len() != args.len() + 1 {
            self.checker.error(
                span,
                format!("method `{}` expects {} arguments", sig.name, sig.param_tys.len().saturating_sub(1)),
            );
            return (Expr::Unit, sig.ret_ty);
        }
        let self_param = &sig.param_tys[0];
        let final_recv = match self_param {
            Type::Ref { mutable, .. } if !matches!(recv_ty, Type::Ref { .. }) => {
                let tmp = self.alloc_temp(recv_ty.clone(), *mutable);
                self.locals[tmp.0].addr_taken = true;
                let place = Place { base: tmp, projections: Vec::new(), ty: recv_ty };
                Expr::Block(Block {
                    stmts: vec![Stmt::Let { local: tmp, init: Some(recv_ir) }],
                    tail: Some(Box::new(Expr::AddrOf { mutable: *mutable, place })),
                    ty: self_param.clone(),
                })
            }
            _ => recv_ir,
        };
        let mut ir_args = Vec::with_capacity(args.len() + 1);
        ir_args.push(final_recv);
        for (arg, expected) in args.iter().zip(&sig.param_tys[1..]) {
            let (ir, got) = self.check_expr(arg, Some(expected));
            if !types_compatible(&got, expected) {
                self.checker.error(arg.span(), format!("argument expected `{expected:?}`, got `{got:?}`"));
            }
            ir_args.push(ir);
        }
        (Expr::Call { func: func_id, args: ir_args, ret_ty: sig.ret_ty.clone() }, sig.ret_ty)
    }

    fn check_int_method(
        &mut self,
        int_ty: IntType,
        recv: Expr,
        method: &str,
        args: &Punctuated<SynExpr, Token![,]>,
        span: TokenSpan,
    ) -> (Expr, Type) {
        let (im, expected_args, result_ty) = match method {
            "wrapping_add" => (IntMethod::WrappingAdd, vec![Type::Int(int_ty)], Type::Int(int_ty)),
            "wrapping_sub" => (IntMethod::WrappingSub, vec![Type::Int(int_ty)], Type::Int(int_ty)),
            "wrapping_mul" => (IntMethod::WrappingMul, vec![Type::Int(int_ty)], Type::Int(int_ty)),
            "wrapping_neg" => (IntMethod::WrappingNeg, vec![], Type::Int(int_ty)),
            "wrapping_shl" => (IntMethod::WrappingShl, vec![Type::Int(IntType::U32)], Type::Int(int_ty)),
            "wrapping_shr" => (IntMethod::WrappingShr, vec![Type::Int(IntType::U32)], Type::Int(int_ty)),
            "saturating_add" => (IntMethod::SaturatingAdd, vec![Type::Int(int_ty)], Type::Int(int_ty)),
            "saturating_sub" => (IntMethod::SaturatingSub, vec![Type::Int(int_ty)], Type::Int(int_ty)),
            "saturating_mul" => (IntMethod::SaturatingMul, vec![Type::Int(int_ty)], Type::Int(int_ty)),
            "abs" if int_ty.is_signed() => (IntMethod::Abs, vec![], Type::Int(int_ty)),
            "min" => (IntMethod::Min, vec![Type::Int(int_ty)], Type::Int(int_ty)),
            "max" => (IntMethod::Max, vec![Type::Int(int_ty)], Type::Int(int_ty)),
            "clamp" => (IntMethod::Clamp, vec![Type::Int(int_ty), Type::Int(int_ty)], Type::Int(int_ty)),
            "count_ones" => (IntMethod::CountOnes, vec![], Type::Int(IntType::U32)),
            "leading_zeros" => (IntMethod::LeadingZeros, vec![], Type::Int(IntType::U32)),
            "trailing_zeros" => (IntMethod::TrailingZeros, vec![], Type::Int(IntType::U32)),
            _ => {
                self.checker.error(span, format!("unknown integer method `{method}` on `{int_ty:?}`"));
                return (Expr::Unit, Type::Int(int_ty));
            }
        };
        if args.len() != expected_args.len() {
            self.checker.error(span, format!("`{method}` expects {} arguments", expected_args.len()));
            return (Expr::Unit, result_ty);
        }
        let mut ir_args = Vec::with_capacity(args.len());
        for (arg, exp) in args.iter().zip(&expected_args) {
            let (ir, got) = self.check_expr(arg, Some(exp));
            if got != *exp {
                self.checker.error(arg.span(), format!("argument expected `{exp:?}`, got `{got:?}`"));
            }
            ir_args.push(ir);
        }
        (
            Expr::IntMethod {
                method: im,
                receiver: Box::new(recv),
                args: ir_args,
                ty: int_ty,
                result_ty: result_ty.clone(),
            },
            result_ty,
        )
    }

    fn check_float_method(
        &mut self,
        float_ty: FloatType,
        recv: Expr,
        method: &str,
        args: &Punctuated<SynExpr, Token![,]>,
        span: TokenSpan,
    ) -> (Expr, Type) {
        let fty = Type::Float(float_ty);
        let bits_ty = match float_ty {
            FloatType::F32 => Type::Int(IntType::U32),
            FloatType::F64 => Type::Int(IntType::U64),
        };
        let (fm, expected_args, result_ty) = match method {
            "round" => (FloatMethod::Round, vec![], fty),
            "min" => (FloatMethod::Min, vec![fty.clone()], fty),
            "max" => (FloatMethod::Max, vec![fty.clone()], fty),
            "clamp" => (FloatMethod::Clamp, vec![fty.clone(), fty.clone()], fty),
            "abs" => (FloatMethod::Abs, vec![], fty),
            "floor" => (FloatMethod::Floor, vec![], fty),
            "ceil" => (FloatMethod::Ceil, vec![], fty),
            "trunc" => (FloatMethod::Trunc, vec![], fty),
            "sqrt" => (FloatMethod::Sqrt, vec![], fty),
            "sin" => (FloatMethod::Sin, vec![], fty),
            "cos" => (FloatMethod::Cos, vec![], fty),
            "hypot" => (FloatMethod::Hypot, vec![fty.clone()], fty),
            "exp" => (FloatMethod::Exp, vec![], fty),
            "log2" => (FloatMethod::Log2, vec![], fty),
            "mul_add" => (FloatMethod::MulAdd, vec![fty.clone(), fty.clone()], fty),
            "is_nan" => (FloatMethod::IsNan, vec![], Type::Bool),
            "is_infinite" => (FloatMethod::IsInfinite, vec![], Type::Bool),
            "is_finite" => (FloatMethod::IsFinite, vec![], Type::Bool),
            "to_bits" => (FloatMethod::ToBits, vec![], bits_ty),
            _ => {
                self.checker.error(span, format!("unknown float method `{method}` on `{float_ty:?}`"));
                return (Expr::Unit, fty);
            }
        };
        if args.len() != expected_args.len() {
            self.checker.error(span, format!("`{method}` expects {} arguments", expected_args.len()));
            return (Expr::Unit, result_ty);
        }
        let mut ir_args = Vec::with_capacity(args.len());
        for (arg, exp) in args.iter().zip(&expected_args) {
            let (ir, got) = self.check_expr(arg, Some(exp));
            if got != *exp {
                self.checker.error(arg.span(), format!("argument expected `{exp:?}`, got `{got:?}`"));
            }
            ir_args.push(ir);
        }
        (
            Expr::FloatMethod {
                method: fm,
                receiver: Box::new(recv),
                args: ir_args,
                ty: float_ty,
                result_ty: result_ty.clone(),
            },
            result_ty,
        )
    }

    fn check_option_method(
        &mut self,
        inner: Type,
        recv: Expr,
        method: &str,
        args: &Punctuated<SynExpr, Token![,]>,
        span: TokenSpan,
    ) -> (Expr, Type) {
        match method {
            "is_some" if args.is_empty() => {
                (Expr::TurnCall(TurnOp::OptionIsSome { opt: Box::new(recv), inner_ty: inner }), Type::Bool)
            }
            "is_none" if args.is_empty() => {
                (Expr::TurnCall(TurnOp::OptionIsNone { opt: Box::new(recv), inner_ty: inner }), Type::Bool)
            }
            "unwrap_or" if args.len() == 1 => {
                let (def, def_ty) = self.check_expr(&args[0], Some(&inner));
                if !types_compatible(&def_ty, &inner) {
                    self.checker.error(args[0].span(), format!("`unwrap_or` expected `{inner:?}`, got `{def_ty:?}`"));
                }
                (
                    Expr::TurnCall(TurnOp::OptionUnwrapOr {
                        opt: Box::new(recv),
                        default: Box::new(def),
                        inner_ty: inner.clone(),
                    }),
                    inner,
                )
            }
            "unwrap_or_default" if args.is_empty() => {
                if let Some(def) = default_expr_for(&inner) {
                    (
                        Expr::TurnCall(TurnOp::OptionUnwrapOr {
                            opt: Box::new(recv),
                            default: Box::new(def),
                            inner_ty: inner.clone(),
                        }),
                        inner,
                    )
                } else {
                    self.checker.error(span, format!("`{inner:?}` has no built-in `Default` in Quine Slice 1"));
                    (Expr::Unit, inner)
                }
            }
            _ => {
                self.checker.error(span, format!("unknown or unsupported `Option` method `{method}`"));
                (Expr::Unit, Type::Unit)
            }
        }
    }

    fn check_result_method(
        &mut self,
        ok: Type,
        err: Type,
        recv: Expr,
        method: &str,
        args: &Punctuated<SynExpr, Token![,]>,
        span: TokenSpan,
    ) -> (Expr, Type) {
        match method {
            "is_ok" if args.is_empty() => {
                (Expr::TurnCall(TurnOp::ResultIsOk { res: Box::new(recv), ok_ty: ok, err_ty: err }), Type::Bool)
            }
            "is_err" if args.is_empty() => {
                (Expr::TurnCall(TurnOp::ResultIsErr { res: Box::new(recv), ok_ty: ok, err_ty: err }), Type::Bool)
            }
            "unwrap_or" if args.len() == 1 => {
                let (def, def_ty) = self.check_expr(&args[0], Some(&ok));
                if !types_compatible(&def_ty, &ok) {
                    self.checker.error(args[0].span(), format!("`unwrap_or` expected `{ok:?}`, got `{def_ty:?}`"));
                }
                (
                    Expr::TurnCall(TurnOp::ResultUnwrapOr {
                        res: Box::new(recv),
                        default: Box::new(def),
                        ok_ty: ok.clone(),
                        err_ty: err,
                    }),
                    ok,
                )
            }
            "unwrap_or_default" if args.is_empty() => {
                if let Some(def) = default_expr_for(&ok) {
                    (
                        Expr::TurnCall(TurnOp::ResultUnwrapOr {
                            res: Box::new(recv),
                            default: Box::new(def),
                            ok_ty: ok.clone(),
                            err_ty: err,
                        }),
                        ok,
                    )
                } else {
                    self.checker.error(span, format!("`{ok:?}` has no built-in `Default` in Quine Slice 1"));
                    (Expr::Unit, ok)
                }
            }
            _ => {
                self.checker.error(span, format!("unknown or unsupported `Result` method `{method}`"));
                (Expr::Unit, Type::Unit)
            }
        }
    }

    fn check_ctx_method(
        &mut self,
        ctx_ty: &Type,
        method: &str,
        mcall: &syn::ExprMethodCall,
        expected: Option<&Type>,
    ) -> (Expr, Type) {
        match method {
            "log" if mcall.args.len() == 2 => {
                let (lvl, lvl_ty) = self.check_expr(&mcall.args[0], Some(&Type::Level));
                let (msg, msg_ty) = self.check_expr(&mcall.args[1], Some(&Type::StaticStr));
                if lvl_ty != Type::Level {
                    self.checker.error(mcall.args[0].span(), "`log` level must be `Level`");
                }
                if msg_ty != Type::StaticStr {
                    self.checker.error(mcall.args[1].span(), "`log` message in Slice 1 must be a string literal");
                }
                (Expr::TurnCall(TurnOp::Log { level: Box::new(lvl), msg: Box::new(msg) }), Type::Unit)
            }
            "now" if mcall.args.is_empty() && !matches!(ctx_ty, Type::EndingCtx) => {
                (Expr::TurnCall(TurnOp::Now), Type::Time)
            }
            "wall_time" if mcall.args.is_empty() && !matches!(ctx_ty, Type::EndingCtx) => {
                (Expr::TurnCall(TurnOp::WallTime), Type::WallTime)
            }
            "me" if mcall.args.is_empty() => (Expr::TurnCall(TurnOp::Me), Type::ActorRef),
            "source" if mcall.args.is_empty() && matches!(ctx_ty, Type::TurnCtx) => {
                (Expr::TurnCall(TurnOp::Source), Type::ActorRef)
            }
            "close" if mcall.args.is_empty() && matches!(ctx_ty, Type::TurnCtx) => {
                (Expr::TurnCall(TurnOp::Close), Type::Unit)
            }
            "watch" if mcall.args.len() == 1 && !matches!(ctx_ty, Type::EndingCtx) => {
                let (target, ty) = self.check_expr(&mcall.args[0], Some(&Type::ActorRef));
                if ty != Type::ActorRef {
                    self.checker.error(mcall.args[0].span(), "`watch` expects an actor reference");
                }
                (Expr::TurnCall(TurnOp::Watch { target: Box::new(target) }), Type::Unit)
            }
            "subscribe" if mcall.args.is_empty() && !matches!(ctx_ty, Type::EndingCtx) => {
                let Some(stage_kind_id) = self.turbofish_kind_id_from_args(mcall.turbofish.as_ref()) else {
                    self.checker.error(mcall.span(), "`subscribe::<Stage>()` requires a stage kind type argument");
                    return (Expr::Unit, Type::Unit);
                };
                (Expr::TurnCall(TurnOp::Subscribe { stage_kind_id }), Type::Unit)
            }
            "unsubscribe" if mcall.args.is_empty() && matches!(ctx_ty, Type::TurnCtx) => {
                let Some(stage_kind_id) = self.turbofish_kind_id_from_args(mcall.turbofish.as_ref()) else {
                    self.checker.error(mcall.span(), "`unsubscribe::<Stage>()` requires a stage kind type argument");
                    return (Expr::Unit, Type::Unit);
                };
                (Expr::TurnCall(TurnOp::Unsubscribe { stage_kind_id }), Type::Unit)
            }
            "resolve" if mcall.args.len() == 1 && !matches!(ctx_ty, Type::EndingCtx) => {
                let (path_ir, path_ty) = self.check_expr(&mcall.args[0], Some(&Type::StaticStr));
                if path_ty != Type::StaticStr {
                    self.checker.error(mcall.args[0].span(), "`resolve` in Slice 1 expects a path string literal");
                }
                (Expr::TurnCall(TurnOp::Resolve { path: Box::new(path_ir) }), Type::Option(Box::new(Type::ActorRef)))
            }
            "hold" if mcall.args.is_empty() && matches!(ctx_ty, Type::TurnCtx) => {
                let answer_ty = match expected {
                    Some(Type::Held(inner)) => (**inner).clone(),
                    _ => self.turbofish_type_arg(mcall.turbofish.as_ref()).unwrap_or(Type::Unit),
                };
                let answer_kind_id =
                    self.checker.kind_id_of_type(&answer_ty).map_or(0, |id| u64::from_le_bytes(id.plain_bytes()));
                (
                    Expr::TurnCall(TurnOp::Hold { answer_kind_id, answer_ty: answer_ty.clone() }),
                    Type::Held(Box::new(answer_ty)),
                )
            }
            "answer" if mcall.args.len() == 2 && matches!(ctx_ty, Type::TurnCtx) => {
                let (held_ir, held_ty) = self.check_expr(&mcall.args[0], None);
                if !matches!(held_ty, Type::Held(_)) {
                    self.checker.error(mcall.args[0].span(), "`answer` first argument must be `Held<T>`");
                }
                let (reply_ir, reply_ty) = self.unwrap_ref_arg(&mcall.args[1]);
                let Some(kind_id) = self.checker.kind_id_of_type(&reply_ty) else {
                    self.checker.error(mcall.args[1].span(), "`answer` reply must be a kind");
                    return (Expr::Unit, Type::Result { ok: Box::new(Type::Unit), err: Box::new(Type::Fault) });
                };
                (
                    Expr::TurnCall(TurnOp::Answer {
                        held: Box::new(held_ir),
                        answer_kind_id: u64::from_le_bytes(kind_id.plain_bytes()),
                        reply: Box::new(reply_ir),
                        reply_ty,
                    }),
                    Type::Result { ok: Box::new(Type::Unit), err: Box::new(Type::Fault) },
                )
            }
            _ => {
                self.checker
                    .error(mcall.method.span(), format!("unsupported context method `{method}` on `{ctx_ty:?}`"));
                (Expr::Unit, Type::Unit)
            }
        }
    }

    fn unwrap_ref_arg(&mut self, arg: &SynExpr) -> (Expr, Type) {
        if let SynExpr::Reference(reference) = arg {
            return self.check_expr(&reference.expr, None);
        }
        let (ir, ty) = self.check_expr(arg, None);
        if let Type::Ref { inner, .. } = ty {
            let inner_ty = (*inner).clone();
            (self.deref_expr(ir, &inner_ty), inner_ty)
        } else {
            (ir, ty)
        }
    }

    fn deref_expr(&mut self, ref_expr: Expr, inner_ty: &Type) -> Expr {
        let tmp = self.alloc_temp(Type::Ref { mutable: false, inner: Box::new(inner_ty.clone()) }, false);
        let place = Place {
            base: tmp,
            projections: vec![Projection::Deref { inner_ty: inner_ty.clone() }],
            ty: inner_ty.clone(),
        };
        Expr::Block(Block {
            stmts: vec![Stmt::Let { local: tmp, init: Some(ref_expr) }],
            tail: Some(Box::new(Expr::Load(place))),
            ty: inner_ty.clone(),
        })
    }

    fn turbofish_kind_id(&mut self, seg: Option<&syn::PathSegment>) -> Option<u64> {
        let seg = seg?;
        let syn::PathArguments::AngleBracketed(args) = &seg.arguments else {
            return None;
        };
        self.turbofish_kind_id_from_args(Some(args))
    }

    fn turbofish_kind_id_from_args(&mut self, args: Option<&syn::AngleBracketedGenericArguments>) -> Option<u64> {
        let ty = self.turbofish_type_arg(args)?;
        let id = self.checker.kind_id_of_type(&ty)?;
        Some(u64::from_le_bytes(id.plain_bytes()))
    }

    fn turbofish_type_arg(&mut self, args: Option<&syn::AngleBracketedGenericArguments>) -> Option<Type> {
        let args = args?;
        let first = args.args.iter().find_map(|arg| match arg {
            syn::GenericArgument::Type(ty) => Some(ty),
            _ => None,
        })?;
        self.checker.resolve_syn_type(first, self.self_ty.as_ref())
    }

    fn check_if(&mut self, if_expr: &syn::ExprIf, expected: Option<&Type>) -> (Expr, Type) {
        if let SynExpr::Let(let_expr) = &*if_expr.cond {
            let (scrut_ir, scrut_ty) = self.check_expr(&let_expr.expr, None);
            let before_moved = self.moved.clone();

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
            let then_block = self.check_block(&if_expr.then_branch, expected);
            let then_moved = self.moved.clone();
            self.scopes.pop();

            self.moved = before_moved;
            let (else_ir, else_ty) = if let Some((_, else_expr)) = &if_expr.else_branch {
                self.check_expr(else_expr, expected.or(Some(&then_block.ty)))
            } else {
                (Expr::Unit, Type::Unit)
            };
            self.moved.extend(then_moved);

            let res_ty = unify_branch_types(&then_block.ty, &else_ty).unwrap_or_else(|| {
                self.checker.error(
                    if_expr.span(),
                    format!("`if let` branches have incompatible types `{:?}` and `{else_ty:?}`", then_block.ty),
                );
                then_block.ty.clone()
            });
            let arms = vec![
                MatchArm { pattern: pat, guard: None, body: Expr::Block(then_block) },
                MatchArm { pattern: Pattern::Wild, guard: None, body: else_ir },
            ];
            return (
                Expr::Match { scrutinee: Box::new(scrut_ir), scrutinee_ty: scrut_ty, arms, ty: res_ty.clone() },
                res_ty,
            );
        }

        let (cond_ir, cond_ty) = self.check_expr(&if_expr.cond, Some(&Type::Bool));
        if cond_ty != Type::Bool {
            self.checker.error(if_expr.cond.span(), "`if` condition must be `bool`");
        }
        let before_moved = self.moved.clone();
        let then_block = self.check_block(&if_expr.then_branch, expected);
        let then_moved = self.moved.clone();
        self.moved = before_moved;

        let (else_block, else_ty) = if let Some((_, else_expr)) = &if_expr.else_branch {
            let hint = expected.or_else(|| {
                if then_block.ty == Type::Never {
                    None
                } else {
                    Some(&then_block.ty)
                }
            });
            match &**else_expr {
                SynExpr::Block(b) => {
                    let blk = self.check_block(&b.block, hint);
                    let ty = blk.ty.clone();
                    (Some(blk), ty)
                }
                other => {
                    let (ir, ty) = self.check_expr(other, hint);
                    (Some(Block { stmts: Vec::new(), tail: Some(Box::new(ir)), ty: ty.clone() }), ty)
                }
            }
        } else {
            (None, Type::Unit)
        };
        self.moved.extend(then_moved);

        let res_ty = unify_branch_types(&then_block.ty, &else_ty).unwrap_or_else(|| {
            self.checker.error(
                if_expr.span(),
                format!("`if`/`else` branches have incompatible types `{:?}` and `{else_ty:?}`", then_block.ty),
            );
            then_block.ty.clone()
        });
        (
            Expr::If { cond: Box::new(cond_ir), then_branch: then_block, else_branch: else_block, ty: res_ty.clone() },
            res_ty,
        )
    }

    fn check_match(&mut self, match_expr: &syn::ExprMatch, expected: Option<&Type>) -> (Expr, Type) {
        let (scrut_ir, scrut_ty) = self.check_expr(&match_expr.expr, None);
        let before_moved = self.moved.clone();
        let mut union_moved = before_moved.clone();
        let mut arms = Vec::with_capacity(match_expr.arms.len());
        let mut exhaust_info = Vec::with_capacity(match_expr.arms.len());
        let mut result_ty: Option<Type> = expected.cloned();

        for arm in &match_expr.arms {
            self.moved.clone_from(&before_moved);
            self.scopes.push(BTreeMap::new());
            let mut bindings = Vec::new();
            let pattern = self.lower_pattern(&arm.pat, &scrut_ty, &mut bindings);
            for (name, lid) in bindings {
                if name != "_"
                    && let Some(scope) = self.scopes.last_mut()
                {
                    scope.insert(name, lid);
                }
            }
            let guard = arm.guard.as_ref().map(|(_, g)| {
                let (gir, gty) = self.check_expr(g, Some(&Type::Bool));
                if gty != Type::Bool {
                    self.checker.error(g.span(), "`match` guard must be `bool`");
                }
                gir
            });
            let (body_ir, body_ty) = self.check_expr(&arm.body, result_ty.as_ref());
            if let Some(prev) = &result_ty {
                if let Some(unified) = unify_branch_types(prev, &body_ty) {
                    result_ty = Some(unified);
                } else {
                    self.checker
                        .error(arm.body.span(), format!("`match` arm type `{body_ty:?}` disagrees with `{prev:?}`"));
                }
            } else {
                result_ty = Some(body_ty);
            }
            self.scopes.pop();
            union_moved.extend(self.moved.iter().copied());
            exhaust_info.push((pattern.clone(), guard.is_some()));
            arms.push(MatchArm { pattern, guard, body: body_ir });
        }
        self.moved = union_moved;

        check_match_exhaustive(self.checker, match_expr.span(), &scrut_ty, &exhaust_info);
        let final_ty = result_ty.unwrap_or(Type::Unit);
        (Expr::Match { scrutinee: Box::new(scrut_ir), scrutinee_ty: scrut_ty, arms, ty: final_ty.clone() }, final_ty)
    }

    #[allow(clippy::too_many_lines, reason = "exhaustive syn::Pat lowering into Core IR Pattern")]
    fn lower_pattern(&mut self, pat: &Pat, scrut_ty: &Type, bindings: &mut Vec<(String, LocalId)>) -> Pattern {
        match pat {
            Pat::Wild(_) => Pattern::Wild,
            Pat::Paren(p) => self.lower_pattern(&p.pat, scrut_ty, bindings),
            Pat::Ident(ident) => {
                let name = ident.ident.to_string();
                if name == "None" && matches!(scrut_ty, Type::Option(_)) {
                    return Pattern::OptionNone;
                }
                if let Type::Enum(eid) = scrut_ty
                    && let Some(vidx) = self.checker.enums[eid.0].variants.iter().position(|v| v.name == name)
                    && self.checker.enums[eid.0].variants[vidx].fields.is_empty()
                {
                    return Pattern::EnumVariant { enum_id: *eid, variant: vidx, fields: Vec::new() };
                }
                let lid = self.alloc_local(name.clone(), scrut_ty.clone(), ident.mutability.is_some());
                bindings.push((name, lid));
                Pattern::Binding { local: lid, ty: scrut_ty.clone() }
            }
            Pat::Lit(lit) => match (&lit.lit, scrut_ty) {
                (Lit::Bool(b), Type::Bool) => Pattern::Bool(b.value),
                (Lit::Char(c), Type::Char) => Pattern::Char(c.value()),
                (Lit::Int(int_lit), Type::Int(int_ty)) => match parse_int_literal(int_lit, *int_ty, false) {
                    Ok(value) => Pattern::Int { ty: *int_ty, value },
                    Err(msg) => {
                        self.checker.error(lit.span(), msg);
                        Pattern::Wild
                    }
                },
                _ => {
                    self.checker.error(lit.span(), "pattern literal does not match scrutinee type");
                    Pattern::Wild
                }
            },
            Pat::Range(range) => {
                let Type::Int(int_ty) = scrut_ty else {
                    self.checker.error(range.span(), "range patterns require an integer scrutinee");
                    return Pattern::Wild;
                };
                let (Some(start_e), Some(end_e)) = (&range.start, &range.end) else {
                    self.checker.error(range.span(), "open-ended range patterns are outside Quine Slice 1");
                    return Pattern::Wild;
                };
                let Some(start) = eval_pat_int(self.checker, start_e, *int_ty) else {
                    return Pattern::Wild;
                };
                let Some(end) = eval_pat_int(self.checker, end_e, *int_ty) else {
                    return Pattern::Wild;
                };
                let inclusive = matches!(range.limits, syn::RangeLimits::Closed(_));
                Pattern::IntRange { ty: *int_ty, start, end, inclusive }
            }
            Pat::Path(path) => {
                let segs: Vec<String> = path.path.segments.iter().map(|s| s.ident.to_string()).collect();
                let seg_refs: Vec<&str> = segs.iter().map(String::as_str).collect();
                match (seg_refs.as_slice(), scrut_ty) {
                    (["None"] | ["Option", "None"], Type::Option(_)) => Pattern::OptionNone,
                    (["Upgrade", "Now"], Type::Upgrade)
                    | (["Why", "Closed"], Type::Why)
                    | (["Level", "Debug"], Type::Level) => Pattern::Int { ty: IntType::U32, value: 0 },
                    (["Upgrade", "Later"], Type::Upgrade)
                    | (["Why", "Faulted"], Type::Why)
                    | (["Level", "Info"], Type::Level) => Pattern::Int { ty: IntType::U32, value: 1 },
                    (["Level", "Warn"], Type::Level) => Pattern::Int { ty: IntType::U32, value: 2 },
                    (["Level", "Error"], Type::Level) => Pattern::Int { ty: IntType::U32, value: 3 },
                    ([_, vname], Type::Enum(eid)) => {
                        if let Some(vidx) = self.checker.enums[eid.0].variants.iter().position(|v| v.name == *vname) {
                            return Pattern::EnumVariant { enum_id: *eid, variant: vidx, fields: Vec::new() };
                        }
                        self.checker.error(path.span(), format!("unknown enum variant `{vname}`"));
                        Pattern::Wild
                    }
                    ([name], Type::Int(int_ty)) => {
                        if let Some(ConstVal::Int { ty, value }) = self.checker.consts.get(*name)
                            && *ty == *int_ty
                        {
                            return Pattern::Int { ty: *int_ty, value: *value };
                        }
                        self.checker.error(path.span(), format!("unknown constant pattern `{name}`"));
                        Pattern::Wild
                    }
                    _ => {
                        self.checker.error(path.span(), "path pattern does not match scrutinee type");
                        Pattern::Wild
                    }
                }
            }
            Pat::TupleStruct(ts) => {
                let segs: Vec<String> = ts.path.segments.iter().map(|s| s.ident.to_string()).collect();
                let seg_refs: Vec<&str> = segs.iter().map(String::as_str).collect();
                match (seg_refs.as_slice(), scrut_ty) {
                    (["Some"] | ["Option", "Some"], Type::Option(inner)) if ts.elems.len() == 1 => {
                        let inner_pat = self.lower_pattern(&ts.elems[0], inner, bindings);
                        Pattern::OptionSome { inner: Box::new(inner_pat), inner_ty: (**inner).clone() }
                    }
                    (["Ok"] | ["Result", "Ok"], Type::Result { ok, err }) if ts.elems.len() == 1 => {
                        let inner_pat = self.lower_pattern(&ts.elems[0], ok, bindings);
                        Pattern::ResultOk { inner: Box::new(inner_pat), ok_ty: (**ok).clone(), err_ty: (**err).clone() }
                    }
                    (["Err"] | ["Result", "Err"], Type::Result { ok, err }) if ts.elems.len() == 1 => {
                        let inner_pat = self.lower_pattern(&ts.elems[0], err, bindings);
                        Pattern::ResultErr {
                            inner: Box::new(inner_pat),
                            ok_ty: (**ok).clone(),
                            err_ty: (**err).clone(),
                        }
                    }
                    (["Answered", "Yes"], Type::Answered(inner)) if ts.elems.len() == 1 => {
                        let inner_pat = self.lower_pattern(&ts.elems[0], inner, bindings);
                        Pattern::AnsweredYes { inner: Box::new(inner_pat), inner_ty: (**inner).clone() }
                    }
                    (["Answered", "No"], Type::Answered(_)) if ts.elems.len() == 1 => Pattern::AnsweredNo,
                    ([_, vname], Type::Enum(eid)) => {
                        let Some(vidx) = self.checker.enums[eid.0].variants.iter().position(|v| v.name == *vname)
                        else {
                            self.checker.error(ts.path.span(), format!("unknown enum variant `{vname}`"));
                            return Pattern::Wild;
                        };
                        let fdefs = self.checker.enums[eid.0].variants[vidx].fields.clone();
                        let mut fields = Vec::new();
                        for (i, elem) in ts.elems.iter().enumerate() {
                            if let Some(def) = fdefs.get(i) {
                                let p = self.lower_pattern(elem, &def.ty, bindings);
                                fields.push((i, p));
                            }
                        }
                        Pattern::EnumVariant { enum_id: *eid, variant: vidx, fields }
                    }
                    ([sname], Type::Struct(sid)) if self.checker.structs[sid.0].name == *sname => {
                        let fdefs = self.checker.structs[sid.0].fields.clone();
                        let mut fields = Vec::new();
                        for (i, elem) in ts.elems.iter().enumerate() {
                            if let Some(def) = fdefs.get(i) {
                                let p = self.lower_pattern(elem, &def.ty, bindings);
                                fields.push((i, p));
                            }
                        }
                        Pattern::Struct { struct_id: *sid, fields }
                    }
                    _ => {
                        self.checker.error(ts.span(), "tuple struct/variant pattern does not match scrutinee type");
                        Pattern::Wild
                    }
                }
            }
            Pat::Struct(st) => {
                let segs: Vec<String> = st.path.segments.iter().map(|s| s.ident.to_string()).collect();
                match (segs.len(), scrut_ty) {
                    (2, Type::Enum(eid)) => {
                        let Some(vidx) = self.checker.enums[eid.0].variants.iter().position(|v| v.name == segs[1])
                        else {
                            self.checker.error(st.path.span(), format!("unknown enum variant `{}`", segs[1]));
                            return Pattern::Wild;
                        };
                        let fdefs = self.checker.enums[eid.0].variants[vidx].fields.clone();
                        let mut fields = Vec::new();
                        for fp in &st.fields {
                            let syn::Member::Named(ident) = &fp.member else {
                                continue;
                            };
                            let fname = ident.to_string();
                            if let Some((idx, def)) = fdefs.iter().enumerate().find(|(_, f)| f.name == fname) {
                                let p = self.lower_pattern(&fp.pat, &def.ty, bindings);
                                fields.push((idx, p));
                            } else {
                                self.checker.error(ident.span(), format!("unknown variant field `{fname}`"));
                            }
                        }
                        Pattern::EnumVariant { enum_id: *eid, variant: vidx, fields }
                    }
                    (1, Type::Struct(sid)) => {
                        let fdefs = self.checker.structs[sid.0].fields.clone();
                        let mut fields = Vec::new();
                        for fp in &st.fields {
                            let syn::Member::Named(ident) = &fp.member else {
                                continue;
                            };
                            let fname = ident.to_string();
                            if let Some((idx, def)) = fdefs.iter().enumerate().find(|(_, f)| f.name == fname) {
                                let p = self.lower_pattern(&fp.pat, &def.ty, bindings);
                                fields.push((idx, p));
                            } else {
                                self.checker.error(ident.span(), format!("unknown struct field `{fname}`"));
                            }
                        }
                        Pattern::Struct { struct_id: *sid, fields }
                    }
                    _ => {
                        self.checker.error(st.span(), "struct pattern does not match scrutinee type");
                        Pattern::Wild
                    }
                }
            }
            Pat::Tuple(tup) => {
                let Type::Tuple(elem_tys) = scrut_ty else {
                    self.checker.error(tup.span(), "tuple pattern requires a tuple scrutinee");
                    return Pattern::Wild;
                };
                if tup.elems.len() != elem_tys.len() {
                    self.checker.error(tup.span(), "tuple pattern length mismatch");
                    return Pattern::Wild;
                }
                let mut elems = Vec::with_capacity(tup.elems.len());
                for (p, ty) in tup.elems.iter().zip(elem_tys) {
                    elems.push(self.lower_pattern(p, ty, bindings));
                }
                Pattern::Tuple { elems, elem_tys: elem_tys.clone() }
            }
            Pat::Or(or_pat) => {
                let mut cases = Vec::with_capacity(or_pat.cases.len());
                for (i, case) in or_pat.cases.iter().enumerate() {
                    let mut case_bindings = Vec::new();
                    let p = self.lower_pattern(case, scrut_ty, &mut case_bindings);
                    if i == 0 {
                        bindings.extend(case_bindings);
                    } else if !case_bindings.is_empty() {
                        let mut bound_ids = Vec::new();
                        collect_pattern_bindings(&p, &mut bound_ids);
                        if !bound_ids.is_empty() {
                            self.checker
                                .error(case.span(), "bindings inside `|` or-patterns are outside Quine Slice 1");
                        }
                    }
                    cases.push(p);
                }
                Pattern::Or(cases)
            }
            other => {
                self.checker.error(other.span(), "unsupported pattern in Quine Slice 1");
                Pattern::Wild
            }
        }
    }

    fn check_try(&mut self, try_expr: &syn::ExprTry) -> (Expr, Type) {
        let (inner, inner_ty) = self.check_expr(&try_expr.expr, None);
        match (&inner_ty, &self.ret_ty) {
            (Type::Option(ok_ty), Type::Option(_)) => (
                Expr::Try {
                    expr: Box::new(inner),
                    kind: TryKind::Option { inner_ty: (**ok_ty).clone() },
                    ok_ty: (**ok_ty).clone(),
                },
                (**ok_ty).clone(),
            ),
            (Type::Result { ok, err }, Type::Result { err: ret_err, .. }) if err == ret_err => (
                Expr::Try {
                    expr: Box::new(inner),
                    kind: TryKind::ResultSameErr { ok_ty: (**ok).clone(), err_ty: (**err).clone() },
                    ok_ty: (**ok).clone(),
                },
                (**ok).clone(),
            ),
            _ => {
                self.checker.error(
                    try_expr.span(),
                    format!("cannot use `?` on `{inner_ty:?}` inside function returning `{:?}`", self.ret_ty),
                );
                (Expr::Unit, Type::Unit)
            }
        }
    }

    fn check_loop_expr(&mut self, loop_expr: &syn::ExprLoop, expected: Option<&Type>) -> (Expr, Type) {
        let loop_id = LoopId(self.next_loop_id);
        self.next_loop_id += 1;
        let label_name = loop_expr.label.as_ref().map(|l| l.name.ident.to_string());
        self.loops.push(LoopInfo {
            id: loop_id,
            name: label_name,
            break_ty: expected.cloned(),
            allow_value_break: true,
            outer_local_count: self.locals.len(),
        });
        let body = self.check_block(&loop_expr.body, Some(&Type::Unit));
        let info = self.loops.pop().expect("pushed loop");
        let ty = info.break_ty.unwrap_or(Type::Unit);
        (Expr::LoopExpr { label: loop_id, body, ty: ty.clone() }, ty)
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

fn is_untyped_int_expr(expr: &SynExpr) -> bool {
    match expr {
        SynExpr::Lit(lit) => matches!(&lit.lit, Lit::Int(i) if i.suffix().is_empty()),
        SynExpr::Unary(un) if matches!(un.op, syn::UnOp::Neg(_)) => is_untyped_int_expr(&un.expr),
        SynExpr::Paren(p) => is_untyped_int_expr(&p.expr),
        _ => false,
    }
}

fn is_primitive_int_name(name: &str) -> bool {
    matches!(name, "i8" | "u8" | "i16" | "u16" | "i32" | "u32" | "i64" | "u64")
}

fn primitive_int_const(type_name: &str, const_name: &str) -> Option<(IntType, i128)> {
    let ty = int_type_from_suffix(type_name)?;
    match const_name {
        "MIN" => Some((ty, ty.min_value())),
        "MAX" => Some((ty, ty.max_value())),
        "BITS" => Some((IntType::U32, i128::from(ty.bits()))),
        _ => None,
    }
}

fn primitive_float_const(type_name: &str, const_name: &str) -> Option<(FloatType, f64)> {
    let ty = match type_name {
        "f32" => FloatType::F32,
        "f64" => FloatType::F64,
        _ => return None,
    };
    let val = match const_name {
        "NAN" => f64::NAN,
        "INFINITY" => f64::INFINITY,
        "NEG_INFINITY" => f64::NEG_INFINITY,
        _ => return None,
    };
    Some((ty, val))
}

fn default_expr_for(ty: &Type) -> Option<Expr> {
    match ty {
        Type::Unit => Some(Expr::Unit),
        Type::Bool => Some(Expr::Bool(false)),
        Type::Char => Some(Expr::Char('\0')),
        Type::Int(t) => Some(Expr::Int { ty: *t, value: 0 }),
        Type::Float(f) => Some(Expr::Float { ty: *f, value: 0.0 }),
        Type::Option(inner) => Some(Expr::OptionNone { inner_ty: (**inner).clone() }),
        _ => None,
    }
}
