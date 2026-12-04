//! Typechecker, ownership/borrow checker, and Core IR lowering for Quine (ADR-0066).

pub mod actor;
pub mod expr;
pub mod pat;
pub mod types;

use crate::catalog::{CatalogKind, KindCatalog};
use crate::diagnostic::Diagnostic;
use crate::ir::{
    ActorIr, Block, DataBlobId, EnumDef, EnumId, FieldDef, FloatType, Func, FuncId, IntType, LocalDecl, Module,
    StructDef, StructId, Type, VariantDef,
};
use crate::syntax::span_from_token;
use aethereal_data::{FieldsNode, Float, Integer, KindId, KindName, SchemaNode, SchemaNodes};
use proc_macro2::Span as TokenSpan;
use std::collections::{BTreeMap, BTreeSet};
use syn::spanned::Spanned;
use syn::{
    Attribute, Expr, Fields, FnArg, ImplItem, Item, ItemEnum, ItemFn, ItemImpl, ItemStruct, ReturnType, UseTree,
};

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

    fn collect_imports(&mut self, file: &syn::File) {
        for item in &file.items {
            if let Item::Use(item_use) = item {
                let mut prefix = Vec::new();
                self.walk_use_tree(&item_use.tree, &mut prefix);
            }
        }
    }

    fn walk_use_tree(&mut self, tree: &UseTree, prefix: &mut Vec<String>) {
        match tree {
            UseTree::Path(path) => {
                prefix.push(path.ident.to_string());
                self.walk_use_tree(&path.tree, prefix);
                prefix.pop();
            }
            UseTree::Name(name) => {
                let ident = name.ident.to_string();
                prefix.push(ident.clone());
                self.resolve_use_leaf(prefix, &ident, name.span());
                prefix.pop();
            }
            UseTree::Rename(rename) => {
                let orig = rename.ident.to_string();
                let alias = rename.rename.to_string();
                prefix.push(orig);
                self.resolve_use_leaf(prefix, &alias, rename.span());
                prefix.pop();
            }
            UseTree::Group(group) => {
                for item in &group.items {
                    self.walk_use_tree(item, prefix);
                }
            }
            UseTree::Glob(glob) => {
                self.error(glob.span(), "glob `use ...::*` imports are outside the Quine subset");
            }
        }
    }

    fn resolve_use_leaf(&mut self, segments: &[String], local_name: &str, span: TokenSpan) {
        let Some(first) = segments.first().map(String::as_str) else {
            return;
        };
        if matches!(first, "aethereal_actor" | "aethereal_data" | "core" | "std") {
            return;
        }
        let seg_refs: Vec<&str> = segments.iter().map(String::as_str).collect();
        match self.catalog.resolve_use(&seg_refs) {
            Ok(kind) => {
                let cloned = kind.clone();
                self.import_catalog_kind(local_name, &cloned, span);
            }
            Err(err) => {
                self.error(span, format!("cannot resolve import: {err}"));
            }
        }
    }

    fn import_catalog_kind(&mut self, local_name: &str, kind: &CatalogKind, span: TokenSpan) {
        self.imported_kinds.insert(local_name.to_owned(), kind.id);
        let root_idx = kind.schema.count().saturating_sub(1);
        match self.import_schema_type(local_name, &kind.schema, root_idx, Some(kind)) {
            Ok(Type::Struct(id)) => {
                self.struct_by_name.insert(local_name.to_owned(), id);
            }
            Ok(Type::Enum(id)) => {
                self.enum_by_name.insert(local_name.to_owned(), id);
            }
            Ok(other) => {
                self.type_aliases.insert(local_name.to_owned(), other);
            }
            Err(msg) => self.error(span, msg),
        }
    }

    #[allow(clippy::too_many_lines, reason = "exhaustive ADR-0003 SchemaNode import into Core IR types")]
    fn import_schema_type(
        &mut self,
        hint_name: &str,
        schema: &SchemaNodes,
        node_idx: u32,
        top_kind: Option<&CatalogKind>,
    ) -> Result<Type, String> {
        let Some(node) = schema.node(node_idx) else {
            return Err(format!("invalid schema node index {node_idx} for `{hint_name}`"));
        };
        match node {
            SchemaNode::Boolean => Ok(Type::Bool),
            SchemaNode::Integer(int) => Ok(Type::Int(match int {
                Integer::I8 => IntType::I8,
                Integer::U8 => IntType::U8,
                Integer::I16 => IntType::I16,
                Integer::U16 => IntType::U16,
                Integer::I32 => IntType::I32,
                Integer::U32 => IntType::U32,
                Integer::I64 => IntType::I64,
                Integer::U64 => IntType::U64,
            })),
            SchemaNode::Float(float) => Ok(Type::Float(match float {
                Float::F32 => FloatType::F32,
                Float::F64 => FloatType::F64,
            })),
            SchemaNode::Tuple { elements } => {
                if elements.is_empty() {
                    return Ok(Type::Unit);
                }
                let mut elems = Vec::with_capacity(elements.len());
                for &elem_idx in elements {
                    elems.push(self.import_schema_type(hint_name, schema, elem_idx, None)?);
                }
                Ok(Type::Tuple(elems))
            }
            SchemaNode::Option(inner) => {
                let inner_ty = self.import_schema_type(hint_name, schema, *inner, None)?;
                Ok(Type::Option(Box::new(inner_ty)))
            }
            SchemaNode::Struct { name, fields } => {
                let mut field_defs = Vec::with_capacity(fields.len());
                let mut all_copy = true;
                for field in fields {
                    let field_ty = self.import_schema_type(&field.name, schema, field.shape, None)?;
                    if !types::is_copy_type(&field_ty, &self.structs, &self.enums) {
                        all_copy = false;
                    }
                    field_defs.push(FieldDef { name: field.name.as_str().to_owned(), ty: field_ty });
                }
                let is_tuple = !field_defs.is_empty() && field_defs[0].name == "0";
                let id = StructId(self.structs.len());
                let def = StructDef {
                    name: if top_kind.is_some() {
                        hint_name.to_owned()
                    } else {
                        name.as_str().to_owned()
                    },
                    is_tuple,
                    is_copy: all_copy,
                    fields: field_defs,
                    kind_name: top_kind.map(|k| k.name.clone()),
                    kind_id: top_kind.map(|k| k.id),
                    schema: top_kind.map(|k| k.schema.clone()),
                };
                self.structs.push(def);
                Ok(Type::Struct(id))
            }
            SchemaNode::Enum { name, variants } => {
                if name == "Result"
                    && variants.len() == 2
                    && variants[0].name == "Ok"
                    && variants[1].name == "Err"
                    && let FieldsNode::Unnamed(ok_fields) = &variants[0].fields
                    && let FieldsNode::Unnamed(err_fields) = &variants[1].fields
                    && ok_fields.len() == 1
                    && err_fields.len() == 1
                {
                    let ok = self.import_schema_type("Ok", schema, ok_fields[0], None)?;
                    let err = self.import_schema_type("Err", schema, err_fields[0], None)?;
                    return Ok(Type::Result { ok: Box::new(ok), err: Box::new(err) });
                }
                let mut variant_defs = Vec::with_capacity(variants.len());
                let mut all_copy = true;
                for variant in variants {
                    let (is_named, fields) = match &variant.fields {
                        FieldsNode::Named(named) => {
                            let mut out = Vec::with_capacity(named.len());
                            for field in named {
                                let ty = self.import_schema_type(&field.name, schema, field.shape, None)?;
                                if !types::is_copy_type(&ty, &self.structs, &self.enums) {
                                    all_copy = false;
                                }
                                out.push(FieldDef { name: field.name.as_str().to_owned(), ty });
                            }
                            (true, out)
                        }
                        FieldsNode::Unnamed(unnamed) => {
                            let mut out = Vec::with_capacity(unnamed.len());
                            for (i, &shape) in unnamed.iter().enumerate() {
                                let ty = self.import_schema_type(&variant.name, schema, shape, None)?;
                                if !types::is_copy_type(&ty, &self.structs, &self.enums) {
                                    all_copy = false;
                                }
                                out.push(FieldDef { name: i.to_string(), ty });
                            }
                            (false, out)
                        }
                    };
                    variant_defs.push(VariantDef {
                        name: variant.name.as_str().to_owned(),
                        selector: variant.selector,
                        is_named,
                        fields,
                    });
                }
                let id = EnumId(self.enums.len());
                let def = EnumDef {
                    name: if top_kind.is_some() {
                        hint_name.to_owned()
                    } else {
                        name.as_str().to_owned()
                    },
                    is_copy: all_copy,
                    variants: variant_defs,
                    kind_name: top_kind.map(|k| k.name.clone()),
                    kind_id: top_kind.map(|k| k.id),
                    schema: top_kind.map(|k| k.schema.clone()),
                };
                self.enums.push(def);
                Ok(Type::Enum(id))
            }
            SchemaNode::Reference { .. } => Ok(Type::ActorRef),
            other => Err(format!("catalog kind `{hint_name}` uses Slice 2+ schema node `{other:?}`")),
        }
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

    fn check_type_cycles(&mut self, file: &syn::File) {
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

    fn has_cycle_struct(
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

    fn has_cycle_enum(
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

    fn has_cycle_ty(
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

    fn resolve_ctx_handle(ty: &syn::Type) -> Option<Type> {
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

    fn resolve_type_path(&mut self, type_path: &syn::TypePath, self_ty: Option<&Type>) -> Option<Type> {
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

    fn one_type_arg(&mut self, seg: &syn::PathSegment, self_ty: Option<&Type>) -> Option<Type> {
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

    fn two_type_args(&mut self, seg: &syn::PathSegment, self_ty: Option<&Type>) -> Option<(Type, Type)> {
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

    fn parse_kind_attr(&mut self, attrs: &[Attribute]) -> Option<KindName> {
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

    fn parse_selector_attr(&mut self, attrs: &[Attribute]) -> Option<u32> {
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

fn is_str_type(ty: &syn::Type) -> bool {
    let syn::Type::Path(tp) = ty else {
        return false;
    };
    tp.path.is_ident("str")
}
