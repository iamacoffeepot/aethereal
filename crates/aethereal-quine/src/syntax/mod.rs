//! Shared `syn`-based syntax and subset validator for Quine and `aethereal-quine-macros` (ADR-0066).
//!
//! Enforces the reject-by-default Quine Rust subset on a parsed [`syn::File`] with exact `proc_macro2::Span`
//! diagnostics so `quine! { ... }` and `aethereal_quine::compile_module` reject the same unsupported constructs.

mod expand;

pub use expand::expand_for_rustc;

#[cfg(feature = "runtime")]
use crate::diagnostic::{Diagnostic, Span};
use proc_macro2::Span as TokenSpan;
use syn::spanned::Spanned;
use syn::{
    Attribute, Block, Expr, FnArg, GenericArgument, Generics, ImplItem, Item, ItemEnum, ItemFn, ItemImpl, ItemStruct,
    Lit, Pat, PathArguments, ReturnType, Stmt, Type, TypePath,
};

/// A syntax or subset validation error anchored to a [`proc_macro2::Span`].
#[derive(Debug, Clone)]
pub struct SyntaxError {
    pub span: TokenSpan,
    pub message: String,
}

#[cfg(feature = "runtime")]
impl SyntaxError {
    /// Converts this syntax error into a Quine [`Diagnostic`] with 1-based line/column coordinates from `span`.
    #[must_use]
    pub fn into_diagnostic(self, source: &str) -> Diagnostic {
        Diagnostic::error(span_from_token(source, self.span), "Q0001", self.message)
    }
}

/// Computes a Quine [`Span`] from a `proc_macro2::Span` (with `span-locations` enabled) and the original source text.
#[cfg(feature = "runtime")]
#[must_use]
pub fn span_from_token(source: &str, token: TokenSpan) -> Span {
    let start_lc = token.start();
    let range = token.byte_range();
    let max_offset = u32::try_from(source.len()).unwrap_or(u32::MAX);
    let start = u32::try_from(range.start).unwrap_or(max_offset).min(max_offset);
    let end = u32::try_from(range.end).unwrap_or(max_offset).min(max_offset);
    Span::new(start, end, u32::try_from(start_lc.line).unwrap_or(1), u32::try_from(start_lc.column + 1).unwrap_or(1))
}

/// Parses `source` as a Rust module and validates that it stays inside the Quine subset.
///
/// # Errors
///
/// Returns one or more [`Diagnostic`]s on parse failure or unsupported Rust constructs.
#[cfg(feature = "runtime")]
pub fn parse_and_validate_str(source: &str) -> Result<syn::File, Vec<Diagnostic>> {
    let file = syn::parse_str::<syn::File>(source).map_err(|err| {
        let syntax = SyntaxError { span: err.span(), message: err.to_string() };
        vec![syntax.into_diagnostic(source)]
    })?;
    if let Err(errors) = validate_file(&file) {
        let diagnostics = errors.into_iter().map(|err| err.into_diagnostic(source)).collect();
        return Err(diagnostics);
    }
    Ok(file)
}

/// Validates that `file` uses only constructs supported by the Quine subset (ADR-0066 §3–§4).
///
/// # Errors
///
/// Returns every [`SyntaxError`] found across the file with its offending [`proc_macro2::Span`].
pub fn validate_file(file: &syn::File) -> Result<(), Vec<SyntaxError>> {
    let mut validator = Validator { errors: Vec::new(), depth: 0 };
    validator.check_file(file);
    if validator.errors.is_empty() {
        Ok(())
    } else {
        Err(validator.errors)
    }
}

const MAX_AST_DEPTH: usize = 128;

struct Validator {
    errors: Vec<SyntaxError>,
    depth: usize,
}

impl Validator {
    fn error(&mut self, span: TokenSpan, message: impl Into<String>) {
        self.errors.push(SyntaxError { span, message: message.into() });
    }

    fn enter(&mut self, span: TokenSpan) -> bool {
        if self.depth >= MAX_AST_DEPTH {
            self.error(span, "nesting exceeds Quine's maximum AST depth");
            return false;
        }
        self.depth += 1;
        true
    }

    fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    fn check_file(&mut self, file: &syn::File) {
        for item in &file.items {
            self.check_item(item);
        }
    }

    fn check_item(&mut self, item: &Item) {
        match item {
            Item::Use(_) => {}
            Item::Struct(item_struct) => self.check_struct(item_struct),
            Item::Enum(item_enum) => self.check_enum(item_enum),
            Item::Fn(item_fn) => self.check_fn(item_fn),
            Item::Impl(item_impl) => self.check_impl(item_impl),
            Item::Const(item_const) => {
                self.check_no_generics(&item_const.generics, "const");
                self.check_type(&item_const.ty, TypeContext::Value);
                self.check_expr(&item_const.expr);
            }
            Item::Type(item_type) => {
                self.check_no_generics(&item_type.generics, "type alias");
                self.check_type(&item_type.ty, TypeContext::Value);
            }
            Item::Trait(item_trait) => {
                self.error(item_trait.span(), "user-defined `trait` items are outside the Quine subset");
            }
            Item::Mod(item_mod) => {
                self.error(item_mod.span(), "nested `mod` items are outside the Quine subset");
            }
            Item::Static(item_static) => {
                self.error(item_static.span(), "`static` items are outside the Quine subset");
            }
            Item::Union(item_union) => {
                self.error(item_union.span(), "`union` items are outside the Quine subset");
            }
            Item::ForeignMod(foreign) => {
                self.error(foreign.span(), "`extern` blocks are outside the Quine subset");
            }
            Item::Macro(item_macro) => {
                self.error(item_macro.span(), "item macros are outside the Quine subset");
            }
            other => {
                self.error(other.span(), "this item kind is outside the Quine subset");
            }
        }
    }

    fn check_struct(&mut self, item: &ItemStruct) {
        self.check_no_generics(&item.generics, "struct");
        for field in &item.fields {
            self.check_type(&field.ty, TypeContext::Field);
        }
    }

    fn check_enum(&mut self, item: &ItemEnum) {
        self.check_no_generics(&item.generics, "enum");
        for variant in &item.variants {
            for field in &variant.fields {
                self.check_type(&field.ty, TypeContext::Field);
            }
        }
    }

    fn check_fn(&mut self, item: &ItemFn) {
        self.check_signature(&item.sig, false);
        self.check_block(&item.block);
    }

    fn check_impl(&mut self, item: &ItemImpl) {
        if let Some(unsafety) = item.unsafety {
            self.error(unsafety.span(), "`unsafe impl` is outside the Quine subset");
        }
        self.check_no_generics(&item.generics, "impl");
        let is_actor = has_attr(&item.attrs, "actor");
        if let Some((_, trait_path, _)) = &item.trait_ {
            let is_upgrades = trait_path.segments.last().is_some_and(|seg| seg.ident == "Upgrades");
            if !is_upgrades {
                self.error(trait_path.span(), "only inherent `impl` blocks and `impl Upgrades` are supported by Quine");
            }
        }
        self.check_type(&item.self_ty, TypeContext::Value);
        for impl_item in &item.items {
            match impl_item {
                ImplItem::Fn(method) => {
                    self.check_signature(&method.sig, is_actor);
                    self.check_block(&method.block);
                }
                ImplItem::Const(item_const) => {
                    self.check_no_generics(&item_const.generics, "associated const");
                    self.check_type(&item_const.ty, TypeContext::Value);
                    self.check_expr(&item_const.expr);
                }
                other => {
                    self.error(other.span(), "this `impl` item is outside the Quine subset");
                }
            }
        }
    }

    fn check_signature(&mut self, sig: &syn::Signature, in_actor_impl: bool) {
        if let Some(asyncness) = sig.asyncness {
            self.error(asyncness.span(), "`async fn` is outside the Quine subset");
        }
        if let Some(unsafety) = sig.unsafety {
            self.error(unsafety.span(), "`unsafe fn` is outside the Quine subset");
        }
        if let Some(abi) = &sig.abi {
            self.error(abi.span(), "`extern` ABI functions are outside the Quine subset");
        }
        self.check_no_generics(&sig.generics, "function");
        for input in &sig.inputs {
            match input {
                FnArg::Receiver(receiver) => {
                    if let Some((_, Some(lifetime))) = &receiver.reference {
                        self.error(lifetime.span(), "explicit lifetimes are outside the Quine subset");
                    }
                }
                FnArg::Typed(pat_type) => {
                    let ctx = if in_actor_impl {
                        TypeContext::ActorParam
                    } else {
                        TypeContext::Param
                    };
                    self.check_type(&pat_type.ty, ctx);
                    self.check_pat(&pat_type.pat);
                }
            }
        }
        if let ReturnType::Type(_, ret_ty) = &sig.output {
            self.check_type(ret_ty, TypeContext::Return);
        }
    }

    fn check_no_generics(&mut self, generics: &Generics, kind: &str) {
        if !generics.params.is_empty() {
            self.error(generics.span(), format!("generic parameters on `{kind}` are outside the Quine subset"));
        }
        if let Some(where_clause) = &generics.where_clause {
            self.error(where_clause.span(), format!("`where` clauses on `{kind}` are outside the Quine subset"));
        }
    }

    fn check_type(&mut self, ty: &Type, ctx: TypeContext) {
        if !self.enter(ty.span()) {
            return;
        }
        match ty {
            Type::Path(type_path) => self.check_type_path(type_path, ctx),
            Type::Tuple(tuple) => {
                for elem in &tuple.elems {
                    self.check_type(elem, TypeContext::Field);
                }
            }
            Type::Reference(reference) => {
                if let Some(lifetime) = &reference.lifetime {
                    self.error(lifetime.span(), "explicit lifetimes are outside the Quine subset");
                }
                match ctx {
                    TypeContext::Param | TypeContext::ActorParam => {
                        let inner_ctx = if matches!(ctx, TypeContext::ActorParam) && is_ctx_handle(&reference.elem) {
                            TypeContext::ActorCtxHandle
                        } else {
                            TypeContext::Value
                        };
                        self.check_type(&reference.elem, inner_ctx);
                    }
                    TypeContext::Return => {
                        self.error(
                            reference.span(),
                            "returning references is outside the Quine subset (non-escaping borrows only)",
                        );
                    }
                    TypeContext::Field => {
                        self.error(
                            reference.span(),
                            "storing references in structs, enums, or tuples is outside the Quine subset",
                        );
                    }
                    TypeContext::Value | TypeContext::ActorCtxHandle => {
                        self.error(reference.span(), "nested or stored references are outside the Quine subset");
                    }
                }
            }
            Type::Never(_) => {}
            Type::Paren(paren) => self.check_type(&paren.elem, ctx),
            Type::Group(group) => self.check_type(&group.elem, ctx),
            Type::Ptr(ptr) => self.error(ptr.span(), "raw pointers are outside the Quine subset"),
            Type::TraitObject(obj) => self.error(obj.span(), "`dyn Trait` objects are outside the Quine subset"),
            Type::ImplTrait(imp) => self.error(imp.span(), "`impl Trait` types are outside the Quine subset"),
            Type::BareFn(bare) => self.error(bare.span(), "function pointer types are outside the Quine subset"),
            other => self.error(other.span(), "this type form is outside the Quine subset"),
        }
        self.leave();
    }

    fn check_type_path(&mut self, type_path: &TypePath, ctx: TypeContext) {
        if let Some(qself) = &type_path.qself {
            self.error(qself.ty.span(), "qualified trait paths are outside the Quine subset");
            return;
        }
        let Some(last) = type_path.path.segments.last() else {
            return;
        };
        let name = last.ident.to_string();
        if matches!(name.as_str(), "Box" | "Rc" | "Arc" | "HashMap" | "HashSet") {
            self.error(last.ident.span(), format!("`{name}` is outside the Quine subset"));
            return;
        }
        if let PathArguments::AngleBracketed(args) = &last.arguments {
            for arg in &args.args {
                match arg {
                    GenericArgument::Type(inner) => self.check_type(inner, TypeContext::Value),
                    GenericArgument::Lifetime(lt) => {
                        let allowed_elided = matches!(ctx, TypeContext::ActorCtxHandle) && lt.ident == "_";
                        if !allowed_elided {
                            self.error(lt.span(), "explicit lifetimes are outside the Quine subset");
                        }
                    }
                    other => self.error(other.span(), "this generic argument is outside the Quine subset"),
                }
            }
        } else if !matches!(last.arguments, PathArguments::None) {
            self.error(last.arguments.span(), "parenthesized trait bounds are outside the Quine subset");
        }
    }

    fn check_block(&mut self, block: &Block) {
        if !self.enter(block.span()) {
            return;
        }
        for stmt in &block.stmts {
            self.check_stmt(stmt);
        }
        self.leave();
    }

    fn check_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Local(local) => {
                self.check_pat(&local.pat);
                if let Some(init) = &local.init {
                    self.check_expr(&init.expr);
                    if let Some((_, diverge)) = &init.diverge {
                        self.check_expr(diverge);
                    }
                }
            }
            Stmt::Expr(expr, _) => self.check_expr(expr),
            Stmt::Item(item) => {
                self.error(item.span(), "items inside function bodies are outside the Quine subset");
            }
            Stmt::Macro(stmt_macro) => {
                self.error(stmt_macro.span(), "macros inside function bodies are outside the Quine Slice 1 subset");
            }
        }
    }

    fn check_pat(&mut self, pat: &Pat) {
        if !self.enter(pat.span()) {
            return;
        }
        match pat {
            Pat::Ident(ident) => {
                if let Some(by_ref) = ident.by_ref {
                    self.error(by_ref.span(), "`ref` bindings are outside the Quine subset");
                }
                if let Some((_, subpat)) = &ident.subpat {
                    self.check_pat(subpat);
                }
            }
            Pat::Wild(_) | Pat::Lit(_) | Pat::Path(_) | Pat::Rest(_) => {}
            Pat::Tuple(tuple) => {
                for elem in &tuple.elems {
                    self.check_pat(elem);
                }
            }
            Pat::TupleStruct(ts) => {
                for elem in &ts.elems {
                    self.check_pat(elem);
                }
            }
            Pat::Struct(st) => {
                for field in &st.fields {
                    self.check_pat(&field.pat);
                }
            }
            Pat::Or(or_pat) => {
                for case in &or_pat.cases {
                    self.check_pat(case);
                }
            }
            Pat::Type(pat_type) => {
                self.check_pat(&pat_type.pat);
                self.check_type(&pat_type.ty, TypeContext::Value);
            }
            Pat::Paren(paren) => self.check_pat(&paren.pat),
            Pat::Range(range) => {
                if let Some(start) = &range.start {
                    self.check_expr(start);
                }
                if let Some(end) = &range.end {
                    self.check_expr(end);
                }
            }
            other => self.error(other.span(), "this pattern form is outside the Quine subset"),
        }
        self.leave();
    }

    #[allow(clippy::too_many_lines, reason = "exhaustive syn::Expr subset validator dispatch")]
    fn check_expr(&mut self, expr: &Expr) {
        if !self.enter(expr.span()) {
            return;
        }
        match expr {
            Expr::Lit(_) | Expr::Path(_) | Expr::Continue(_) => {}
            Expr::Binary(bin) => {
                if matches!(bin.op, syn::BinOp::Rem(_) | syn::BinOp::RemAssign(_))
                    && (is_float_literal(&bin.left) || is_float_literal(&bin.right))
                {
                    self.error(bin.op.span(), "float remainder `%` is outside the Quine subset");
                }
                self.check_expr(&bin.left);
                self.check_expr(&bin.right);
            }
            Expr::Unary(un) => self.check_expr(&un.expr),
            Expr::Assign(assign) => {
                self.check_expr(&assign.left);
                self.check_expr(&assign.right);
            }
            Expr::Call(call) => {
                self.check_expr(&call.func);
                for arg in &call.args {
                    self.check_expr(arg);
                }
            }
            Expr::MethodCall(call) => {
                self.check_expr(&call.receiver);
                if let Some(turbofish) = &call.turbofish {
                    for arg in &turbofish.args {
                        if let GenericArgument::Type(ty) = arg {
                            self.check_type(ty, TypeContext::Value);
                        } else {
                            self.error(arg.span(), "this turbofish argument is outside the Quine subset");
                        }
                    }
                }
                for arg in &call.args {
                    self.check_expr(arg);
                }
            }
            Expr::Field(field) => self.check_expr(&field.base),
            Expr::Paren(paren) => self.check_expr(&paren.expr),
            Expr::Group(group) => self.check_expr(&group.expr),
            Expr::Cast(cast) => {
                self.check_expr(&cast.expr);
                self.check_type(&cast.ty, TypeContext::Value);
            }
            Expr::Reference(reference) => self.check_expr(&reference.expr),
            Expr::Tuple(tuple) => {
                for elem in &tuple.elems {
                    self.check_expr(elem);
                }
            }
            Expr::Struct(struct_expr) => {
                if let Some(rest) = &struct_expr.rest {
                    self.check_expr(rest);
                }
                for field in &struct_expr.fields {
                    self.check_expr(&field.expr);
                }
            }
            Expr::Block(block_expr) => self.check_block(&block_expr.block),
            Expr::If(if_expr) => {
                self.check_expr(&if_expr.cond);
                self.check_block(&if_expr.then_branch);
                if let Some((_, else_branch)) = &if_expr.else_branch {
                    self.check_expr(else_branch);
                }
            }
            Expr::Let(let_expr) => {
                self.check_pat(&let_expr.pat);
                self.check_expr(&let_expr.expr);
            }
            Expr::Match(match_expr) => {
                self.check_expr(&match_expr.expr);
                for arm in &match_expr.arms {
                    self.check_pat(&arm.pat);
                    if let Some((_, guard)) = &arm.guard {
                        self.check_expr(guard);
                    }
                    self.check_expr(&arm.body);
                }
            }
            Expr::While(while_expr) => {
                self.check_expr(&while_expr.cond);
                self.check_block(&while_expr.body);
            }
            Expr::Loop(loop_expr) => self.check_block(&loop_expr.body),
            Expr::ForLoop(for_loop) => {
                self.check_pat(&for_loop.pat);
                self.check_expr(&for_loop.expr);
                self.check_block(&for_loop.body);
            }
            Expr::Range(range) => {
                if let Some(start) = &range.start {
                    self.check_expr(start);
                }
                if let Some(end) = &range.end {
                    self.check_expr(end);
                }
            }
            Expr::Return(ret) => {
                if let Some(expr) = &ret.expr {
                    self.check_expr(expr);
                }
            }
            Expr::Break(brk) => {
                if let Some(expr) = &brk.expr {
                    self.check_expr(expr);
                }
            }
            Expr::Try(try_expr) => self.check_expr(&try_expr.expr),
            Expr::Unsafe(unsafe_expr) => {
                self.error(unsafe_expr.span(), "`unsafe` blocks are outside the Quine subset");
            }
            Expr::Async(async_expr) => {
                self.error(async_expr.span(), "`async` blocks are outside the Quine subset");
            }
            Expr::Await(await_expr) => {
                self.error(await_expr.span(), "`.await` is outside the Quine subset");
            }
            Expr::Closure(closure) => {
                self.error(closure.span(), "closures are outside the Quine Slice 1 subset");
            }
            Expr::Macro(expr_macro) => {
                self.error(expr_macro.span(), "expression macros are outside the Quine Slice 1 subset");
            }
            other => {
                self.error(other.span(), "this expression form is outside the Quine subset");
            }
        }
        self.leave();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TypeContext {
    Value,
    Field,
    Param,
    ActorParam,
    ActorCtxHandle,
    Return,
}

fn has_attr(attrs: &[Attribute], name: &str) -> bool {
    attrs.iter().any(|attr| attr.path().segments.last().is_some_and(|seg| seg.ident == name))
}

fn is_ctx_handle(ty: &Type) -> bool {
    let Type::Path(TypePath { qself: None, path }) = ty else {
        return false;
    };
    let Some(last) = path.segments.last() else {
        return false;
    };
    matches!(last.ident.to_string().as_str(), "Turn" | "Beginning" | "Ending")
}

fn is_float_literal(expr: &Expr) -> bool {
    match expr {
        Expr::Lit(lit) => matches!(lit.lit, Lit::Float(_)),
        Expr::Unary(un) => is_float_literal(&un.expr),
        Expr::Paren(paren) => is_float_literal(&paren.expr),
        _ => false,
    }
}
