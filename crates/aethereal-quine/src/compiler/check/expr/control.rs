//! Control-flow expression checking: `if`/`if let`, `match`, pattern lowering, `?`, and `loop` expressions (ADR-0066).

use super::{FnChecker, LoopInfo, unify_branch_types};
use crate::check::ConstVal;
use crate::check::pat::{check_match_exhaustive, collect_pattern_bindings, eval_pat_int, parse_int_literal};
use crate::ir::{Block, Expr, IntType, LocalId, LoopId, MatchArm, Pattern, TryKind, Type};
use std::collections::BTreeMap;
use syn::spanned::Spanned;
use syn::{Expr as SynExpr, Lit, Pat};

impl FnChecker<'_, '_> {
    pub(super) fn check_if(&mut self, if_expr: &syn::ExprIf, expected: Option<&Type>) -> (Expr, Type) {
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

    pub(super) fn check_match(&mut self, match_expr: &syn::ExprMatch, expected: Option<&Type>) -> (Expr, Type) {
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
    pub(super) fn lower_pattern(
        &mut self,
        pat: &Pat,
        scrut_ty: &Type,
        bindings: &mut Vec<(String, LocalId)>,
    ) -> Pattern {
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

    pub(super) fn check_try(&mut self, try_expr: &syn::ExprTry) -> (Expr, Type) {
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

    pub(super) fn check_loop_expr(&mut self, loop_expr: &syn::ExprLoop, expected: Option<&Type>) -> (Expr, Type) {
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
