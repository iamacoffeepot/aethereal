//! Value expression checking: literals, paths, operators, casts, borrows, places, and aggregates (ADR-0066).

use super::{FnChecker, types_compatible};
use crate::check::ConstVal;
use crate::check::pat::{int_type_from_suffix, parse_int_literal};
use crate::ir::{
    BinOp, Block, Expr, FieldDef, FloatType, IntType, LogicalOp, Place, Projection, Stmt, TurnOp, Type, UnOp,
};
use proc_macro2::Span as TokenSpan;
use std::collections::BTreeMap;
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::{Expr as SynExpr, FieldValue, Lit, Token};

impl FnChecker<'_, '_> {
    pub(super) fn check_expr(&mut self, expr: &SynExpr, expected: Option<&Type>) -> (Expr, Type) {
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

    pub(super) fn check_lit(&mut self, lit: &Lit, span: TokenSpan, expected: Option<&Type>) -> (Expr, Type) {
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

    pub(super) fn check_path_expr(&mut self, path_expr: &syn::ExprPath, expected: Option<&Type>) -> (Expr, Type) {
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

    pub(super) fn check_unary(&mut self, un: &syn::ExprUnary, expected: Option<&Type>) -> (Expr, Type) {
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
    pub(super) fn check_binary(&mut self, bin: &syn::ExprBinary, expected: Option<&Type>) -> (Expr, Type) {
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

    pub(super) fn check_int_pair(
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

    pub(super) fn check_cast(&mut self, cast: &syn::ExprCast) -> (Expr, Type) {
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

    pub(super) fn check_reference(&mut self, reference: &syn::ExprReference) -> (Expr, Type) {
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

    pub(super) fn check_field(&mut self, field: &syn::ExprField) -> (Expr, Type) {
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

    pub(super) fn resolve_place(&mut self, expr: &SynExpr, mark_addr_taken: bool) -> Option<(Place, bool)> {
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

    pub(super) fn field_projection(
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

    pub(super) fn check_tuple(&mut self, tuple: &syn::ExprTuple, expected: Option<&Type>) -> (Expr, Type) {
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

    pub(super) fn check_struct_lit(&mut self, lit: &syn::ExprStruct) -> (Expr, Type) {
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

    pub(super) fn lower_named_fields(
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
