//! Typechecker, ownership/borrow checker, and Core IR lowering for Quine (ADR-0066).

pub mod actor;
pub mod expr;
mod imports;
pub mod pat;
mod resolve;
pub mod types;

use crate::catalog::KindCatalog;
use crate::diagnostic::Diagnostic;
use crate::ir::{
    ActorIr, Block, DataBlobId, EnumDef, EnumId, FieldDef, FloatType, Func, FuncId, IntType, LocalDecl, Module,
    StructDef, StructId, Type, VariantDef,
};
use crate::syntax::span_from_token;
use aethereal_data::KindId;
use proc_macro2::Span as TokenSpan;
use std::collections::{BTreeMap, BTreeSet};
use syn::spanned::Spanned;
use syn::{Attribute, Expr, Fields, ImplItem, Item, ItemEnum, ItemFn, ItemImpl, ItemStruct};

/// Compiled constant value folded at check time.
#[derive(Debug, Clone)]
pub enum ConstVal {
    Bool(bool),
    Char(char),
    Int { ty: IntType, value: i128 },
    Float { ty: FloatType, value: f64 },
}

/// Signature metadata of a declared free function or inherent method.
#[derive(Debug, Clone)]
pub struct FuncSig {
    pub id: FuncId,
    pub name: String,
    pub receiver_struct: Option<StructId>,
    pub receiver_enum: Option<EnumId>,
    pub param_tys: Vec<Type>,
    pub ret_ty: Type,
}

/// Shared checker state across a single Quine source module.
pub struct Checker<'a> {
    pub source: &'a str,
    pub catalog: &'a KindCatalog,
    pub errors: Vec<Diagnostic>,
    pub structs: Vec<StructDef>,
    pub enums: Vec<EnumDef>,
    pub struct_by_name: BTreeMap<String, StructId>,
    pub enum_by_name: BTreeMap<String, EnumId>,
    pub type_aliases: BTreeMap<String, Type>,
    pub consts: BTreeMap<String, ConstVal>,
    pub functions: Vec<Func>,
    pub func_sigs: Vec<FuncSig>,
    pub free_fns: BTreeMap<String, FuncId>,
    pub struct_methods: BTreeMap<(StructId, String), FuncId>,
    pub enum_methods: BTreeMap<(EnumId, String), FuncId>,
    pub actors: Vec<ActorIr>,
    pub passive_data: Vec<Vec<u8>>,
    pub passive_dedup: BTreeMap<Vec<u8>, DataBlobId>,
    pub imported_kinds: BTreeMap<String, KindId>,
}

/// Typechecks a syntax-validated [`syn::File`] against `catalog` and lowers it into Core IR [`Module`].
///
/// # Errors
///
/// Returns every type, ownership, schema, or actor diagnostic collected across the module.
pub fn check_module(source: &str, file: &syn::File, catalog: &KindCatalog) -> Result<Module, Vec<Diagnostic>> {
    let mut checker = Checker {
        source,
        catalog,
        errors: Vec::new(),
        structs: Vec::new(),
        enums: Vec::new(),
        struct_by_name: BTreeMap::new(),
        enum_by_name: BTreeMap::new(),
        type_aliases: BTreeMap::new(),
        consts: BTreeMap::new(),
        functions: Vec::new(),
        func_sigs: Vec::new(),
        free_fns: BTreeMap::new(),
        struct_methods: BTreeMap::new(),
        enum_methods: BTreeMap::new(),
        actors: Vec::new(),
        passive_data: Vec::new(),
        passive_dedup: BTreeMap::new(),
        imported_kinds: BTreeMap::new(),
    };

    checker.run(file);
    if !checker.errors.is_empty() {
        return Err(checker.errors);
    }

    Ok(Module {
        structs: checker.structs,
        enums: checker.enums,
        functions: checker.functions,
        actors: checker.actors,
        passive_data: checker.passive_data,
    })
}

/// Resolved function signature `(params, return_type)`.
pub type ResolvedSignature = (Vec<(String, Type, bool)>, Type);

impl Checker<'_> {
    pub fn error(&mut self, span: TokenSpan, message: impl Into<String>) {
        self.errors.push(Diagnostic::error(span_from_token(self.source, span), "Q0002", message.into()));
    }

    pub fn intern_blob(&mut self, bytes: &[u8]) -> DataBlobId {
        if let Some(&id) = self.passive_dedup.get(bytes) {
            return id;
        }
        let id = DataBlobId(self.passive_data.len());
        let owned = bytes.to_vec();
        self.passive_data.push(owned.clone());
        self.passive_dedup.insert(owned, id);
        id
    }

    fn run(&mut self, file: &syn::File) {
        self.collect_imports(file);
        self.declare_types(file);
        if !self.errors.is_empty() {
            return;
        }
        self.resolve_type_aliases(file);
        self.populate_type_fields(file);
        if !self.errors.is_empty() {
            return;
        }
        self.check_type_cycles(file);
        self.validate_copy_and_schemas(file);
        if !self.errors.is_empty() {
            return;
        }
        self.collect_consts(file);

        let mut pending_bodies = Vec::new();
        self.collect_signatures(file, &mut pending_bodies);
        let pending_actors = actor::collect_actors(self, file, &mut pending_bodies);
        if !self.errors.is_empty() {
            return;
        }

        for pending in pending_bodies {
            expr::lower_function_body(self, pending);
        }
        if !self.errors.is_empty() {
            return;
        }

        actor::finalize_actors(self, pending_actors);
    }

    fn declare_types(&mut self, file: &syn::File) {
        for item in &file.items {
            match item {
                Item::Struct(item_struct) => {
                    let name = item_struct.ident.to_string();
                    if self.struct_by_name.contains_key(&name) || self.enum_by_name.contains_key(&name) {
                        self.error(item_struct.ident.span(), format!("duplicate type `{name}`"));
                        continue;
                    }
                    let kind_name = self.parse_kind_attr(&item_struct.attrs);
                    let is_copy = has_derive(&item_struct.attrs, "Copy");
                    let is_tuple = matches!(item_struct.fields, Fields::Unnamed(_));
                    let id = StructId(self.structs.len());
                    self.structs.push(StructDef {
                        name: name.clone(),
                        is_tuple,
                        is_copy,
                        fields: Vec::new(),
                        kind_name,
                        kind_id: None,
                        schema: None,
                    });
                    self.struct_by_name.insert(name, id);
                }
                Item::Enum(item_enum) => {
                    let name = item_enum.ident.to_string();
                    if self.struct_by_name.contains_key(&name) || self.enum_by_name.contains_key(&name) {
                        self.error(item_enum.ident.span(), format!("duplicate type `{name}`"));
                        continue;
                    }
                    let kind_name = self.parse_kind_attr(&item_enum.attrs);
                    let is_copy = has_derive(&item_enum.attrs, "Copy");
                    let id = EnumId(self.enums.len());
                    self.enums.push(EnumDef {
                        name: name.clone(),
                        is_copy,
                        variants: Vec::new(),
                        kind_name,
                        kind_id: None,
                        schema: None,
                    });
                    self.enum_by_name.insert(name, id);
                }
                _ => {}
            }
        }
    }

    fn resolve_type_aliases(&mut self, file: &syn::File) {
        for item in &file.items {
            if let Item::Type(item_type) = item {
                let name = item_type.ident.to_string();
                if let Some(ty) = self.resolve_syn_type(&item_type.ty, None) {
                    self.type_aliases.insert(name, ty);
                }
            }
        }
    }

    fn populate_type_fields(&mut self, file: &syn::File) {
        for item in &file.items {
            match item {
                Item::Struct(item_struct) => self.populate_struct(item_struct),
                Item::Enum(item_enum) => self.populate_enum(item_enum),
                _ => {}
            }
        }
    }

    fn populate_struct(&mut self, item: &ItemStruct) {
        let name = item.ident.to_string();
        let Some(&id) = self.struct_by_name.get(&name) else {
            return;
        };
        let mut fields = Vec::new();
        for (idx, field) in item.fields.iter().enumerate() {
            let field_name = field.ident.as_ref().map_or_else(|| idx.to_string(), ToString::to_string);
            if let Some(ty) = self.resolve_syn_type(&field.ty, Some(&Type::Struct(id))) {
                fields.push(FieldDef { name: field_name, ty });
            }
        }
        self.structs[id.0].fields = fields;
    }

    fn populate_enum(&mut self, item: &ItemEnum) {
        let name = item.ident.to_string();
        let Some(&id) = self.enum_by_name.get(&name) else {
            return;
        };
        let mut variants = Vec::new();
        let mut used_selectors = BTreeSet::new();
        for (idx, variant) in item.variants.iter().enumerate() {
            let explicit_selector = self.parse_selector_attr(&variant.attrs);
            if variant.discriminant.is_some() && explicit_selector.is_none() {
                self.error(
                    variant.ident.span(),
                    "enum variant discriminant requires an explicit `#[plain(selector = N)]` attribute",
                );
            }
            let selector = explicit_selector.unwrap_or_else(|| u32::try_from(idx).unwrap_or(u32::MAX));
            if !used_selectors.insert(selector) {
                self.error(variant.ident.span(), format!("duplicate enum variant selector `{selector}`"));
            }
            let is_named = matches!(variant.fields, Fields::Named(_));
            let mut fields = Vec::new();
            for (field_idx, field) in variant.fields.iter().enumerate() {
                let field_name = field.ident.as_ref().map_or_else(|| field_idx.to_string(), ToString::to_string);
                if let Some(ty) = self.resolve_syn_type(&field.ty, Some(&Type::Enum(id))) {
                    fields.push(FieldDef { name: field_name, ty });
                }
            }
            variants.push(VariantDef { name: variant.ident.to_string(), selector, is_named, fields });
        }
        self.enums[id.0].variants = variants;
    }

    fn validate_copy_and_schemas(&mut self, file: &syn::File) {
        for item in &file.items {
            match item {
                Item::Struct(s) => {
                    let Some(&id) = self.struct_by_name.get(&s.ident.to_string()) else {
                        continue;
                    };
                    if self.structs[id.0].is_copy {
                        let bad = self.structs[id.0]
                            .fields
                            .iter()
                            .find(|field| !types::is_copy_type(&field.ty, &self.structs, &self.enums))
                            .map(|field| field.name.clone());
                        if let Some(field_name) = bad {
                            self.error(
                                s.ident.span(),
                                format!("`#[derive(Copy)]` struct `{}` has non-`Copy` field `{field_name}`", s.ident),
                            );
                        }
                    }
                    if let Some(kind_name) = self.structs[id.0].kind_name.clone()
                        && self.structs[id.0].schema.is_none()
                    {
                        match types::build_schema_nodes(&Type::Struct(id), &self.structs, &self.enums) {
                            Ok(schema) => {
                                let kind_id = KindId::from_description(&kind_name, &schema);
                                self.structs[id.0].kind_id = Some(kind_id);
                                self.structs[id.0].schema = Some(schema);
                            }
                            Err(msg) => self.error(s.ident.span(), msg),
                        }
                    }
                }
                Item::Enum(e) => {
                    let Some(&id) = self.enum_by_name.get(&e.ident.to_string()) else {
                        continue;
                    };
                    if self.enums[id.0].is_copy {
                        let mut bad = None;
                        for variant in &self.enums[id.0].variants {
                            for field in &variant.fields {
                                if !types::is_copy_type(&field.ty, &self.structs, &self.enums) {
                                    bad = Some(variant.name.clone());
                                    break;
                                }
                            }
                        }
                        if let Some(variant_name) = bad {
                            self.error(
                                e.ident.span(),
                                format!(
                                    "`#[derive(Copy)]` enum `{}` has non-`Copy` field in variant `{variant_name}`",
                                    e.ident
                                ),
                            );
                        }
                    }
                    if let Some(kind_name) = self.enums[id.0].kind_name.clone()
                        && self.enums[id.0].schema.is_none()
                    {
                        match types::build_schema_nodes(&Type::Enum(id), &self.structs, &self.enums) {
                            Ok(schema) => {
                                let kind_id = KindId::from_description(&kind_name, &schema);
                                self.enums[id.0].kind_id = Some(kind_id);
                                self.enums[id.0].schema = Some(schema);
                            }
                            Err(msg) => self.error(e.ident.span(), msg),
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn collect_consts(&mut self, file: &syn::File) {
        for item in &file.items {
            if let Item::Const(item_const) = item {
                let Some(ty) = self.resolve_syn_type(&item_const.ty, None) else {
                    continue;
                };
                if let Some(val) = self.eval_const_expr(&item_const.expr, &ty) {
                    self.consts.insert(item_const.ident.to_string(), val);
                }
            }
        }
    }

    pub fn eval_const_expr(&mut self, expr: &Expr, expected: &Type) -> Option<ConstVal> {
        match expr {
            Expr::Paren(paren) => self.eval_const_expr(&paren.expr, expected),
            Expr::Lit(lit) => match (&lit.lit, expected) {
                (syn::Lit::Bool(b), Type::Bool) => Some(ConstVal::Bool(b.value)),
                (syn::Lit::Char(c), Type::Char) => Some(ConstVal::Char(c.value())),
                (syn::Lit::Int(int_lit), Type::Int(int_ty)) => {
                    let val = expr::parse_int_literal(int_lit, *int_ty, false).map_err(|msg| {
                        self.error(int_lit.span(), msg);
                    });
                    val.ok().map(|value| ConstVal::Int { ty: *int_ty, value })
                }
                (syn::Lit::Float(float_lit), Type::Float(float_ty)) => {
                    let Ok(value) = float_lit.base10_parse::<f64>() else {
                        self.error(float_lit.span(), "invalid floating-point constant");
                        return None;
                    };
                    Some(ConstVal::Float { ty: *float_ty, value })
                }
                _ => {
                    self.error(lit.span(), "const initializer does not match declared type");
                    None
                }
            },
            Expr::Unary(un) if matches!(un.op, syn::UnOp::Neg(_)) => {
                if let Expr::Lit(lit) = &*un.expr
                    && let syn::Lit::Int(int_lit) = &lit.lit
                    && let Type::Int(int_ty) = expected
                {
                    return match expr::parse_int_literal(int_lit, *int_ty, true) {
                        Ok(value) => Some(ConstVal::Int { ty: *int_ty, value }),
                        Err(msg) => {
                            self.error(un.span(), msg);
                            None
                        }
                    };
                }
                let inner = self.eval_const_expr(&un.expr, expected)?;
                match inner {
                    ConstVal::Int { ty, value } if ty.is_signed() => {
                        let neg = -value;
                        if neg < ty.min_value() || neg > ty.max_value() {
                            self.error(un.span(), "constant negation overflows integer range");
                            return None;
                        }
                        Some(ConstVal::Int { ty, value: neg })
                    }
                    ConstVal::Float { ty, value } => Some(ConstVal::Float { ty, value: -value }),
                    _ => {
                        self.error(un.span(), "cannot negate this constant type");
                        None
                    }
                }
            }
            Expr::Path(path) if path.path.segments.len() == 1 => {
                let name = path.path.segments[0].ident.to_string();
                if let Some(val) = self.consts.get(&name).cloned() {
                    return Some(val);
                }
                self.error(path.span(), format!("unknown constant `{name}`"));
                None
            }
            _ => {
                self.error(expr.span(), "unsupported constant expression in Quine Slice 1");
                None
            }
        }
    }

    fn collect_signatures<'b>(&mut self, file: &'b syn::File, pending: &mut Vec<expr::PendingFunc<'b>>) {
        for item in &file.items {
            match item {
                Item::Fn(item_fn) => {
                    self.register_free_fn(item_fn, pending);
                }
                Item::Impl(item_impl) => {
                    let is_actor = has_attr(&item_impl.attrs, "actor");
                    let is_trait = item_impl.trait_.is_some();
                    if is_actor || is_trait {
                        continue;
                    }
                    self.register_inherent_impl(item_impl, pending);
                }
                _ => {}
            }
        }
    }

    fn register_free_fn<'b>(&mut self, item_fn: &'b ItemFn, pending: &mut Vec<expr::PendingFunc<'b>>) {
        let name = item_fn.sig.ident.to_string();
        if self.free_fns.contains_key(&name) {
            self.error(item_fn.sig.ident.span(), format!("duplicate function `{name}`"));
            return;
        }
        let Some((params, ret_ty)) = self.resolve_fn_signature(&item_fn.sig, None) else {
            return;
        };
        let func_id = self.push_func_sig(name.clone(), None, None, &params, ret_ty.clone());
        self.free_fns.insert(name, func_id);
        pending.push(expr::PendingFunc {
            func_id,
            self_ty: None,
            params,
            ret_ty,
            block: &item_fn.block,
            actor_ctx_struct: None,
        });
    }

    fn register_inherent_impl<'b>(&mut self, item_impl: &'b ItemImpl, pending: &mut Vec<expr::PendingFunc<'b>>) {
        let Some(self_ty) = self.resolve_syn_type(&item_impl.self_ty, None) else {
            return;
        };
        let (recv_struct, recv_enum, owner_name) = match &self_ty {
            Type::Struct(id) => (Some(*id), None, self.structs[id.0].name.clone()),
            Type::Enum(id) => (None, Some(*id), self.enums[id.0].name.clone()),
            _ => {
                self.error(item_impl.self_ty.span(), "inherent `impl` target must be a struct or enum");
                return;
            }
        };
        for impl_item in &item_impl.items {
            if let ImplItem::Fn(method) = impl_item {
                let short_name = method.sig.ident.to_string();
                let full_name = format!("{owner_name}::{short_name}");
                let Some((params, ret_ty)) = self.resolve_fn_signature(&method.sig, Some(&self_ty)) else {
                    continue;
                };
                let func_id = self.push_func_sig(full_name, recv_struct, recv_enum, &params, ret_ty.clone());
                if let Some(sid) = recv_struct {
                    self.struct_methods.insert((sid, short_name), func_id);
                } else if let Some(eid) = recv_enum {
                    self.enum_methods.insert((eid, short_name), func_id);
                }
                pending.push(expr::PendingFunc {
                    func_id,
                    self_ty: Some(self_ty.clone()),
                    params,
                    ret_ty,
                    block: &method.block,
                    actor_ctx_struct: None,
                });
            }
        }
    }

    pub fn push_func_sig(
        &mut self,
        name: String,
        receiver_struct: Option<StructId>,
        receiver_enum: Option<EnumId>,
        params: &[(String, Type, bool)],
        ret_ty: Type,
    ) -> FuncId {
        let id = FuncId(self.functions.len());
        let param_tys: Vec<Type> = params.iter().map(|(_, ty, _)| ty.clone()).collect();
        let locals: Vec<LocalDecl> = params
            .iter()
            .map(|(pname, ty, mutable)| LocalDecl {
                name: pname.clone(),
                ty: ty.clone(),
                mutable: *mutable,
                addr_taken: false,
            })
            .collect();
        self.func_sigs.push(FuncSig {
            id,
            name: name.clone(),
            receiver_struct,
            receiver_enum,
            param_tys,
            ret_ty: ret_ty.clone(),
        });
        self.functions.push(Func {
            name,
            param_count: params.len(),
            ret_ty: ret_ty.clone(),
            locals,
            body: Block { stmts: Vec::new(), tail: None, ty: ret_ty },
        });
        id
    }
}

#[must_use]
pub fn has_attr(attrs: &[Attribute], name: &str) -> bool {
    attrs.iter().any(|attr| attr.path().segments.last().is_some_and(|seg| seg.ident == name))
}

fn has_derive(attrs: &[Attribute], trait_name: &str) -> bool {
    for attr in attrs {
        if !attr.path().is_ident("derive") {
            continue;
        }
        let mut found = false;
        let _ = attr.parse_nested_meta(|meta| {
            if meta.path.segments.last().is_some_and(|seg| seg.ident == trait_name) {
                found = true;
            }
            Ok(())
        });
        if found {
            return true;
        }
    }
    false
}
