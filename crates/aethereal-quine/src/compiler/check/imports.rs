//! `use` import resolution and `KindCatalog` schema-to-IR type import (ADR-0066).

use super::{Checker, types};
use crate::catalog::CatalogKind;
use crate::ir::{EnumDef, EnumId, FieldDef, FloatType, IntType, StructDef, StructId, Type, VariantDef};
use aethereal_data::{FieldsNode, Float, Integer, SchemaNode, SchemaNodes};
use proc_macro2::Span as TokenSpan;
use syn::spanned::Spanned;
use syn::{Item, UseTree};

impl Checker<'_> {
    pub(super) fn collect_imports(&mut self, file: &syn::File) {
        for item in &file.items {
            if let Item::Use(item_use) = item {
                let mut prefix = Vec::new();
                self.walk_use_tree(&item_use.tree, &mut prefix);
            }
        }
    }

    pub(super) fn walk_use_tree(&mut self, tree: &UseTree, prefix: &mut Vec<String>) {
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

    pub(super) fn resolve_use_leaf(&mut self, segments: &[String], local_name: &str, span: TokenSpan) {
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

    pub(super) fn import_catalog_kind(&mut self, local_name: &str, kind: &CatalogKind, span: TokenSpan) {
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
    pub(super) fn import_schema_type(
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
}
