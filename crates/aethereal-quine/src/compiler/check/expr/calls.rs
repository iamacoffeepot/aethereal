//! Function calls, method dispatch, built-in primitive/Option/Result methods, and actor turn calls (ADR-0066).

use super::{FnChecker, types_compatible};
use crate::ir::{
    Block, Expr, FieldDef, FloatMethod, FloatType, FuncId, IntMethod, IntType, Place, Projection, Stmt, TurnOp, Type,
};
use proc_macro2::Span as TokenSpan;
use std::collections::BTreeSet;
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::{Expr as SynExpr, Lit, Token};

impl FnChecker<'_, '_> {
    #[allow(clippy::too_many_lines, reason = "checks built-in constructors, associated functions, and user calls")]
    pub(super) fn check_call(&mut self, call: &syn::ExprCall, expected: Option<&Type>) -> (Expr, Type) {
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

    pub(super) fn lower_positional_fields(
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

    pub(super) fn lower_func_call(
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
    pub(super) fn check_method_call(&mut self, mcall: &syn::ExprMethodCall, expected: Option<&Type>) -> (Expr, Type) {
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

    pub(super) fn lookup_user_method(&self, ty: &Type, method: &str) -> Option<FuncId> {
        match ty {
            Type::Struct(sid) => self.checker.struct_methods.get(&(*sid, method.to_owned())).copied(),
            Type::Enum(eid) => self.checker.enum_methods.get(&(*eid, method.to_owned())).copied(),
            _ => None,
        }
    }

    pub(super) fn lower_user_method_call(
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

    pub(super) fn lower_user_method_call_on_val(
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

    pub(super) fn check_int_method(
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

    pub(super) fn check_float_method(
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

    pub(super) fn check_option_method(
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

    pub(super) fn check_result_method(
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

    pub(super) fn check_ctx_method(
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

    pub(super) fn unwrap_ref_arg(&mut self, arg: &SynExpr) -> (Expr, Type) {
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

    pub(super) fn deref_expr(&mut self, ref_expr: Expr, inner_ty: &Type) -> Expr {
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

    pub(super) fn turbofish_kind_id(&mut self, seg: Option<&syn::PathSegment>) -> Option<u64> {
        let seg = seg?;
        let syn::PathArguments::AngleBracketed(args) = &seg.arguments else {
            return None;
        };
        self.turbofish_kind_id_from_args(Some(args))
    }

    pub(super) fn turbofish_kind_id_from_args(
        &mut self,
        args: Option<&syn::AngleBracketedGenericArguments>,
    ) -> Option<u64> {
        let ty = self.turbofish_type_arg(args)?;
        let id = self.checker.kind_id_of_type(&ty)?;
        Some(u64::from_le_bytes(id.plain_bytes()))
    }

    pub(super) fn turbofish_type_arg(&mut self, args: Option<&syn::AngleBracketedGenericArguments>) -> Option<Type> {
        let args = args?;
        let first = args.args.iter().find_map(|arg| match arg {
            syn::GenericArgument::Type(ty) => Some(ty),
            _ => None,
        })?;
        self.checker.resolve_syn_type(first, self.self_ty.as_ref())
    }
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
