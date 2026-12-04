//! Type/signature resolution, cycle detection, and ADR-0006/ADR-0002 attribute parsing (ADR-0066).

use super::{Checker, ResolvedSignature};
use crate::ir::{EnumId, FloatType, IntType, StructId, Type};
use aethereal_data::{KindId, KindName};
use std::collections::BTreeSet;
use syn::spanned::Spanned;
use syn::{Attribute, FnArg, Item, ReturnType};

impl Checker<'_> {
    pub(super) fn check_type_cycles(&mut self, file: &syn::File) {
        let mut visiting_structs = BTreeSet::new();
        let mut visiting_enums = BTreeSet::new();
        let mut safe_structs = BTreeSet::new();
        let mut safe_enums = BTreeSet::new();
        for item in &file.items {
            match item {
                Item::Struct(s) => {
                    if let Some(&id) = self.struct_by_name.get(&s.ident.to_string())
                        && self.has_cycle_struct(
                            id,
                            &mut visiting_structs,
                            &mut visiting_enums,
                            &mut safe_structs,
                            &mut safe_enums,
                        )
                    {
                        self.error(s.ident.span(), format!("recursive struct `{}` has infinite size", s.ident));
                    }
                }
                Item::Enum(e) => {
                    if let Some(&id) = self.enum_by_name.get(&e.ident.to_string())
                        && self.has_cycle_enum(
                            id,
                            &mut visiting_structs,
                            &mut visiting_enums,
                            &mut safe_structs,
                            &mut safe_enums,
                        )
                    {
                        self.error(e.ident.span(), format!("recursive enum `{}` has infinite size", e.ident));
                    }
                }
                _ => {}
            }
        }
    }

    pub(super) fn has_cycle_struct(
        &self,
        id: StructId,
        vis_s: &mut BTreeSet<StructId>,
        vis_e: &mut BTreeSet<EnumId>,
        safe_s: &mut BTreeSet<StructId>,
        safe_e: &mut BTreeSet<EnumId>,
    ) -> bool {
        if safe_s.contains(&id) {
            return false;
        }
        if !vis_s.insert(id) {
            return true;
        }
        for field in &self.structs[id.0].fields {
            if self.has_cycle_ty(&field.ty, vis_s, vis_e, safe_s, safe_e) {
                return true;
            }
        }
        vis_s.remove(&id);
        safe_s.insert(id);
        false
    }

    pub(super) fn has_cycle_enum(
        &self,
        id: EnumId,
        vis_s: &mut BTreeSet<StructId>,
        vis_e: &mut BTreeSet<EnumId>,
        safe_s: &mut BTreeSet<StructId>,
        safe_e: &mut BTreeSet<EnumId>,
    ) -> bool {
        if safe_e.contains(&id) {
            return false;
        }
        if !vis_e.insert(id) {
            return true;
        }
        for variant in &self.enums[id.0].variants {
            for field in &variant.fields {
                if self.has_cycle_ty(&field.ty, vis_s, vis_e, safe_s, safe_e) {
                    return true;
                }
            }
        }
        vis_e.remove(&id);
        safe_e.insert(id);
        false
    }

    pub(super) fn has_cycle_ty(
        &self,
        ty: &Type,
        vis_s: &mut BTreeSet<StructId>,
        vis_e: &mut BTreeSet<EnumId>,
        safe_s: &mut BTreeSet<StructId>,
        safe_e: &mut BTreeSet<EnumId>,
    ) -> bool {
        match ty {
            Type::Struct(id) => self.has_cycle_struct(*id, vis_s, vis_e, safe_s, safe_e),
            Type::Enum(id) => self.has_cycle_enum(*id, vis_s, vis_e, safe_s, safe_e),
            Type::Tuple(elems) => elems.iter().any(|elem| self.has_cycle_ty(elem, vis_s, vis_e, safe_s, safe_e)),
            Type::Option(inner) | Type::Answered(inner) | Type::Held(inner) => {
                self.has_cycle_ty(inner, vis_s, vis_e, safe_s, safe_e)
            }
            Type::Result { ok, err } => {
                self.has_cycle_ty(ok, vis_s, vis_e, safe_s, safe_e)
                    || self.has_cycle_ty(err, vis_s, vis_e, safe_s, safe_e)
            }
            _ => false,
        }
    }

    pub fn resolve_fn_signature(&mut self, sig: &syn::Signature, self_ty: Option<&Type>) -> Option<ResolvedSignature> {
        let mut params = Vec::new();
        for input in &sig.inputs {
            match input {
                FnArg::Receiver(recv) => {
                    let Some(owner) = self_ty else {
                        self.error(recv.span(), "`self` parameter is only allowed in `impl` blocks");
                        return None;
                    };
                    let ty = if recv.reference.is_some() {
                        Type::Ref { mutable: recv.mutability.is_some(), inner: Box::new(owner.clone()) }
                    } else {
                        owner.clone()
                    };
                    let is_mut = recv.reference.is_none() && recv.mutability.is_some();
                    params.push((String::from("self"), ty, is_mut));
                }
                FnArg::Typed(pat_type) => {
                    let ty = self.resolve_syn_type(&pat_type.ty, self_ty)?;
                    let (pname, is_mut) = match &*pat_type.pat {
                        syn::Pat::Ident(ident) => (ident.ident.to_string(), ident.mutability.is_some()),
                        syn::Pat::Wild(_) => (String::from("_"), false),
                        syn::Pat::Tuple(_) => (String::from("__tuple_arg"), false),
                        other => {
                            self.error(other.span(), "unsupported parameter pattern in Quine");
                            return None;
                        }
                    };
                    params.push((pname, ty, is_mut));
                }
            }
        }
        let ret_ty = match &sig.output {
            ReturnType::Default => Type::Unit,
            ReturnType::Type(_, ty) => self.resolve_syn_type(ty, self_ty)?,
        };
        Some((params, ret_ty))
    }

    pub fn resolve_syn_type(&mut self, ty: &syn::Type, self_ty: Option<&Type>) -> Option<Type> {
        match ty {
            syn::Type::Tuple(tuple) => {
                if tuple.elems.is_empty() {
                    return Some(Type::Unit);
                }
                let mut elems = Vec::with_capacity(tuple.elems.len());
                for elem in &tuple.elems {
                    elems.push(self.resolve_syn_type(elem, self_ty)?);
                }
                Some(Type::Tuple(elems))
            }
            syn::Type::Never(_) => Some(Type::Never),
            syn::Type::Paren(paren) => self.resolve_syn_type(&paren.elem, self_ty),
            syn::Type::Group(group) => self.resolve_syn_type(&group.elem, self_ty),
            syn::Type::Reference(reference) => {
                if is_str_type(&reference.elem) {
                    return Some(Type::StaticStr);
                }
                if let Some(ctx_ty) = Self::resolve_ctx_handle(&reference.elem) {
                    return Some(ctx_ty);
                }
                let inner = self.resolve_syn_type(&reference.elem, self_ty)?;
                Some(Type::Ref { mutable: reference.mutability.is_some(), inner: Box::new(inner) })
            }
            syn::Type::Path(type_path) => self.resolve_type_path(type_path, self_ty),
            other => {
                self.error(other.span(), "unsupported type in Quine");
                None
            }
        }
    }

    pub(super) fn resolve_ctx_handle(ty: &syn::Type) -> Option<Type> {
        let syn::Type::Path(tp) = ty else {
            return None;
        };
        let last = tp.path.segments.last()?;
        match last.ident.to_string().as_str() {
            "Turn" => Some(Type::TurnCtx),
            "Beginning" => Some(Type::BeginningCtx),
            "Ending" => Some(Type::EndingCtx),
            _ => None,
        }
    }

    pub(super) fn resolve_type_path(&mut self, type_path: &syn::TypePath, self_ty: Option<&Type>) -> Option<Type> {
        let last = type_path.path.segments.last()?;
        let name = last.ident.to_string();
        match name.as_str() {
            "Self" => self_ty.cloned().or_else(|| {
                self.error(last.span(), "`Self` is only valid inside a struct, enum, or `impl` block");
                None
            }),
            "bool" => Some(Type::Bool),
            "char" => Some(Type::Char),
            "i8" => Some(Type::Int(IntType::I8)),
            "u8" => Some(Type::Int(IntType::U8)),
            "i16" => Some(Type::Int(IntType::I16)),
            "u16" => Some(Type::Int(IntType::U16)),
            "i32" => Some(Type::Int(IntType::I32)),
            "u32" => Some(Type::Int(IntType::U32)),
            "i64" => Some(Type::Int(IntType::I64)),
            "u64" => Some(Type::Int(IntType::U64)),
            "f32" => Some(Type::Float(FloatType::F32)),
            "f64" => Some(Type::Float(FloatType::F64)),
            "Time" => Some(Type::Time),
            "WallTime" => Some(Type::WallTime),
            "Level" => Some(Type::Level),
            "Upgrade" => Some(Type::Upgrade),
            "Why" => Some(Type::Why),
            "Fault" => Some(Type::Fault),
            "TakeOverError" => Some(Type::TakeOverError),
            "ErasedActorRef" | "Seated" | "ActorRef" | "ProtocolRef" => Some(Type::ActorRef),
            "Ended" => Some(Type::Ended),
            "Option" => {
                let inner = self.one_type_arg(last, self_ty)?;
                Some(Type::Option(Box::new(inner)))
            }
            "Result" => {
                let (ok, err) = self.two_type_args(last, self_ty)?;
                Some(Type::Result { ok: Box::new(ok), err: Box::new(err) })
            }
            "Held" => {
                let inner = self.one_type_arg(last, self_ty)?;
                Some(Type::Held(Box::new(inner)))
            }
            "Later" | "Reply" => self.one_type_arg(last, self_ty),
            "Answered" => {
                let inner = self.one_type_arg(last, self_ty)?;
                Some(Type::Answered(Box::new(inner)))
            }
            "Portable" => {
                let inner = self.one_type_arg(last, self_ty)?;
                if let Type::Struct(id) = inner {
                    Some(Type::Portable(id))
                } else {
                    self.error(last.span(), "`Portable<T>` requires a struct actor state type");
                    None
                }
            }
            _ => {
                if let Some(&id) = self.struct_by_name.get(&name) {
                    return Some(Type::Struct(id));
                }
                if let Some(&id) = self.enum_by_name.get(&name) {
                    return Some(Type::Enum(id));
                }
                if let Some(alias) = self.type_aliases.get(&name) {
                    return Some(alias.clone());
                }
                self.error(last.span(), format!("unknown type `{name}`"));
                None
            }
        }
    }

    pub(super) fn one_type_arg(&mut self, seg: &syn::PathSegment, self_ty: Option<&Type>) -> Option<Type> {
        let syn::PathArguments::AngleBracketed(args) = &seg.arguments else {
            self.error(seg.span(), format!("`{}` expects 1 type argument", seg.ident));
            return None;
        };
        let mut tys = args.args.iter().filter_map(|arg| match arg {
            syn::GenericArgument::Type(ty) => Some(ty),
            _ => None,
        });
        let Some(first) = tys.next() else {
            self.error(seg.span(), format!("`{}` expects 1 type argument", seg.ident));
            return None;
        };
        if tys.next().is_some() {
            self.error(seg.span(), format!("`{}` expects 1 type argument", seg.ident));
            return None;
        }
        self.resolve_syn_type(first, self_ty)
    }

    pub(super) fn two_type_args(&mut self, seg: &syn::PathSegment, self_ty: Option<&Type>) -> Option<(Type, Type)> {
        let syn::PathArguments::AngleBracketed(args) = &seg.arguments else {
            self.error(seg.span(), format!("`{}` expects 2 type arguments", seg.ident));
            return None;
        };
        let mut tys = args.args.iter().filter_map(|arg| match arg {
            syn::GenericArgument::Type(ty) => Some(ty),
            _ => None,
        });
        let (Some(first), Some(second), None) = (tys.next(), tys.next(), tys.next()) else {
            self.error(seg.span(), format!("`{}` expects 2 type arguments", seg.ident));
            return None;
        };
        let a = self.resolve_syn_type(first, self_ty)?;
        let b = self.resolve_syn_type(second, self_ty)?;
        Some((a, b))
    }

    #[must_use]
    pub fn kind_id_of_type(&self, ty: &Type) -> Option<KindId> {
        match ty {
            Type::Struct(id) => self.structs[id.0].kind_id,
            Type::Enum(id) => self.enums[id.0].kind_id,
            _ => None,
        }
    }

    pub(super) fn parse_kind_attr(&mut self, attrs: &[Attribute]) -> Option<KindName> {
        let mut found: Option<KindName> = None;
        for attr in attrs {
            if !attr.path().is_ident("kind") {
                continue;
            }
            let mut parsed_name: Option<String> = None;
            let parse_res = attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("name") {
                    let lit: syn::LitStr = meta.value()?.parse()?;
                    parsed_name = Some(lit.value());
                    Ok(())
                } else {
                    Err(meta.error("expected `name = \"...\"` inside `#[kind(...)]`"))
                }
            });
            if let Err(err) = parse_res {
                self.error(err.span(), err.to_string());
                continue;
            }
            let Some(raw_name) = parsed_name else {
                self.error(attr.span(), "`#[kind(...)]` requires `name = \"...\"`");
                continue;
            };
            match KindName::parse(&raw_name) {
                Ok(kind_name) => {
                    if found.is_some() {
                        self.error(attr.span(), "duplicate `#[kind(...)]` attribute");
                    } else {
                        found = Some(kind_name);
                    }
                }
                Err(_) => {
                    self.error(attr.span(), format!("invalid ADR-0006 kind name `{raw_name}`"));
                }
            }
        }
        found
    }

    pub(super) fn parse_selector_attr(&mut self, attrs: &[Attribute]) -> Option<u32> {
        for attr in attrs {
            if !attr.path().is_ident("plain") {
                continue;
            }
            let mut sel: Option<u32> = None;
            let res = attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("selector") {
                    let lit: syn::LitInt = meta.value()?.parse()?;
                    sel = Some(lit.base10_parse::<u32>()?);
                    Ok(())
                } else {
                    Err(meta.error("expected `selector = N` inside `#[plain(...)]`"))
                }
            });
            if let Err(err) = res {
                self.error(err.span(), err.to_string());
            }
            if sel.is_some() {
                return sel;
            }
        }
        None
    }
}

fn is_str_type(ty: &syn::Type) -> bool {
    let syn::Type::Path(tp) = ty else {
        return false;
    };
    tp.path.is_ident("str")
}
