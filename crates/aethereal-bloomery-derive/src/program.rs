//! Attribute macro implementation for `#[program(...)]` (ADR-0064).

use crate::docs::{DocArg, normalize_tuple_type, to_pascal_case};
use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::parse::{Parse, ParseStream};
use syn::spanned::Spanned;
use syn::{
    Attribute, Expr, ExprLit, FnArg, GenericArgument, Ident, ImplItem, ImplItemFn, Item, ItemFn, ItemImpl, Lit, LitStr,
    Pat, PatType, Path, PathArguments, ReturnType, Signature, Token, Type,
};

enum ProgramNameArg {
    Literal(LitStr),
    Expr(Box<Expr>),
}

enum ProgramModeArg {
    Pure,
    Sampled,
    SampledEffects(Box<Type>),
}

enum StructNameArg {
    DerivedFromFn,
    Explicit(Ident),
}

enum ParsedMode {
    Unset,
    Sampled,
    Effects(Box<Type>),
}

/// Parsed arguments for `#[program(...)]`.
pub struct ProgramArgs {
    name: ProgramNameArg,
    mode: ProgramModeArg,
    doc: DocArg,
    struct_name: StructNameArg,
    crate_path: Path,
}

impl Parse for ProgramArgs {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut name: Option<ProgramNameArg> = None;
        let mut parsed_mode = ParsedMode::Unset;
        let mut doc = DocArg::Inherited;
        let mut struct_name = StructNameArg::DerivedFromFn;
        let mut crate_path: Option<Path> = None;

        while !input.is_empty() {
            if input.peek(Token![crate]) {
                let kw: Token![crate] = input.parse()?;
                let _eq: Token![=] = input.parse()?;
                if crate_path.is_some() {
                    return Err(syn::Error::new(kw.span(), "duplicate `crate` in `#[program(...)]`"));
                }
                crate_path = Some(input.parse::<Path>()?);
            } else if input.peek(Token![as]) {
                let kw: Token![as] = input.parse()?;
                let _eq: Token![=] = input.parse()?;
                if matches!(struct_name, StructNameArg::Explicit(_)) {
                    return Err(syn::Error::new(kw.span(), "duplicate `as` in `#[program(...)]`"));
                }
                struct_name = StructNameArg::Explicit(input.parse::<Ident>()?);
            } else {
                let key: Ident = input.parse()?;
                match key.to_string().as_str() {
                    "name" => {
                        let _eq: Token![=] = input.parse()?;
                        if name.is_some() {
                            return Err(syn::Error::new(key.span(), "duplicate `name` in `#[program(...)]`"));
                        }
                        name = Some(parse_name_arg(input)?);
                    }
                    "effects" => {
                        let _eq: Token![=] = input.parse()?;
                        let effects_ty = input.parse::<Type>()?;
                        match parsed_mode {
                            ParsedMode::Unset => parsed_mode = ParsedMode::Effects(Box::new(effects_ty)),
                            ParsedMode::Effects(_) => {
                                return Err(syn::Error::new(key.span(), "duplicate `effects` in `#[program(...)]`"));
                            }
                            ParsedMode::Sampled => {
                                return Err(syn::Error::new(
                                    key.span(),
                                    "`effects = ...` cannot be combined with `sampled` in `#[program(...)]`",
                                ));
                            }
                        }
                    }
                    "sampled" => {
                        if input.peek(Token![=]) {
                            return Err(syn::Error::new(
                                key.span(),
                                "`sampled` is a bare flag and takes no value in `#[program(...)]`",
                            ));
                        }
                        match parsed_mode {
                            ParsedMode::Unset => parsed_mode = ParsedMode::Sampled,
                            ParsedMode::Sampled => {
                                return Err(syn::Error::new(key.span(), "duplicate `sampled` in `#[program(...)]`"));
                            }
                            ParsedMode::Effects(_) => {
                                return Err(syn::Error::new(
                                    key.span(),
                                    "`sampled` cannot be combined with `effects = ...` in `#[program(...)]`",
                                ));
                            }
                        }
                    }
                    "doc" => {
                        let _eq: Token![=] = input.parse()?;
                        if matches!(doc, DocArg::Explicit(_)) {
                            return Err(syn::Error::new(key.span(), "duplicate `doc` in `#[program(...)]`"));
                        }
                        doc = DocArg::Explicit(Box::new(input.parse::<Expr>()?));
                    }
                    other => {
                        return Err(syn::Error::new(
                            key.span(),
                            format!(
                                "unknown argument `{other}` in `#[program(...)]`; expected `name`, `effects`, \
                                 `sampled`, `doc`, `as`, or `crate`"
                            ),
                        ));
                    }
                }
            }

            if !input.is_empty() {
                let _comma: Token![,] = input.parse()?;
            }
        }

        let Some(name) = name else {
            return Err(syn::Error::new(input.span(), "`#[program(...)]` requires `name = \"...\"` or `name = EXPR`"));
        };
        let mode = match parsed_mode {
            ParsedMode::Unset => ProgramModeArg::Pure,
            ParsedMode::Sampled => ProgramModeArg::Sampled,
            ParsedMode::Effects(ty) => ProgramModeArg::SampledEffects(ty),
        };
        let crate_path = crate_path.unwrap_or_else(|| syn::parse_quote!(::aethereal_bloomery_program));

        Ok(Self { name, mode, doc, struct_name, crate_path })
    }
}

/// Target item annotated with `#[program(...)]`: either a free function or an inherent `impl` block.
pub enum ProgramItem {
    Fn(ItemFn),
    Impl(ItemImpl),
}

impl Parse for ProgramItem {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let item = Item::parse(input)?;
        match item {
            Item::Fn(func) => Ok(Self::Fn(func)),
            Item::Impl(block) => Ok(Self::Impl(block)),
            other => Err(syn::Error::new(
                other.span(),
                "`#[program]` belongs on a `fn` or an inherent `impl MyProgram { ... }` block",
            )),
        }
    }
}

enum EnvParam {
    Omitted,
    Named(Pat),
}

struct RunSignature {
    input_pat: Pat,
    input_ty: Type,
    env_param: EnvParam,
    result_ty: Type,
}

/// Expands `#[program(...)]` for either the free-function or inherent-`impl` form.
pub fn expand(args: ProgramArgs, item: ProgramItem) -> syn::Result<TokenStream2> {
    match item {
        ProgramItem::Fn(func) => expand_fn(args, &func),
        ProgramItem::Impl(block) => expand_impl(args, block),
    }
}

fn expand_fn(args: ProgramArgs, func: &ItemFn) -> syn::Result<TokenStream2> {
    validate_free_fn_sig(&func.sig)?;

    let mut typed_args = Vec::with_capacity(func.sig.inputs.len());
    for arg in &func.sig.inputs {
        match arg {
            FnArg::Typed(pat_ty) => typed_args.push(pat_ty),
            FnArg::Receiver(recv) => {
                return Err(syn::Error::new(recv.span(), "`#[program]` free function cannot take `self`"));
            }
        }
    }
    let sig = extract_run_signature(&func.sig, typed_args.into_iter())?;

    let mut doc_attrs = Vec::new();
    let mut cfg_attrs = Vec::new();
    let mut run_attrs = Vec::new();
    for attr in &func.attrs {
        if attr.path().is_ident("doc") {
            doc_attrs.push(attr.clone());
        } else if attr.path().is_ident("cfg") {
            cfg_attrs.push(attr.clone());
        } else {
            run_attrs.push(attr.clone());
        }
    }

    let struct_name = match args.struct_name {
        StructNameArg::Explicit(ident) => ident,
        StructNameArg::DerivedFromFn => {
            let pascal = to_pascal_case(&func.sig.ident.to_string());
            Ident::new(&pascal, func.sig.ident.span())
        }
    };
    let struct_doc_tokens = if doc_attrs.is_empty() {
        args.doc.fallback_item_doc_attr()
    } else {
        quote!(#( #doc_attrs )*)
    };

    let crate_path = &args.crate_path;
    let name_tokens = render_name(&args.name, crate_path);
    let doc_const = args.doc.resolve_const(&func.attrs);
    let mode_tokens = render_mode(args.mode, crate_path);
    let vis = &func.vis;
    let input_pat = &sig.input_pat;
    let input_ty = &sig.input_ty;
    let env_pat = render_env_pat(&sig.env_param);
    let result_ty = &sig.result_ty;
    let block = &func.block;

    Ok(quote! {
        #( #cfg_attrs )*
        #struct_doc_tokens
        #[derive(::core::fmt::Debug, ::core::clone::Clone, ::core::marker::Copy, ::core::default::Default)]
        #vis struct #struct_name;

        #( #cfg_attrs )*
        impl #crate_path::Program for #struct_name {
            const NAME: #crate_path::ProgramName = #name_tokens;
            #doc_const
            type Mode = #mode_tokens;
            type Input = #input_ty;
            type Result = #result_ty;

            #( #run_attrs )*
            async fn run(
                &self,
                #input_pat: &Self::Input,
                #env_pat: &mut #crate_path::Env<Self::Mode>,
            ) -> ::core::result::Result<Self::Result, #crate_path::FaultError> #block
        }
    })
}

fn expand_impl(args: ProgramArgs, mut impl_block: ItemImpl) -> syn::Result<TokenStream2> {
    if impl_block.trait_.is_some() {
        return Err(syn::Error::new(
            impl_block.impl_token.span(),
            "`#[program]` belongs on an inherent `impl MyProgram { ... }` block, not a trait impl",
        ));
    }
    if let StructNameArg::Explicit(ident) = args.struct_name {
        return Err(syn::Error::new(
            ident.span(),
            "`as = ...` is only valid on a `#[program]` function; an `impl` block already names its struct",
        ));
    }

    let mut run_fn: Option<ImplItemFn> = None;
    let mut kept_items = Vec::with_capacity(impl_block.items.len());
    for item in impl_block.items.drain(..) {
        match item {
            ImplItem::Fn(method) if method.sig.ident == "run" => {
                if run_fn.is_some() {
                    return Err(syn::Error::new(
                        method.sig.span(),
                        "multiple `run` methods in `#[program]` impl block",
                    ));
                }
                run_fn = Some(method);
            }
            other => kept_items.push(other),
        }
    }

    let Some(run_fn) = run_fn else {
        return Err(syn::Error::new(
            impl_block.span(),
            "`#[program]` on an `impl` block requires a `fn run(&self, input: &InputType [, env: &mut Env<_>]) -> Result<OutputType, FaultError>` method",
        ));
    };

    let mut inputs = run_fn.sig.inputs.iter();
    match inputs.next() {
        Some(FnArg::Receiver(recv)) if recv.reference.is_some() && recv.mutability.is_none() => {}
        _ => {
            return Err(syn::Error::new(
                run_fn.sig.span(),
                "`#[program]` `run` method on an `impl` block must take `&self`",
            ));
        }
    }
    let mut typed_args = Vec::new();
    for arg in inputs {
        match arg {
            FnArg::Typed(pat_ty) => typed_args.push(pat_ty),
            FnArg::Receiver(recv) => {
                return Err(syn::Error::new(recv.span(), "unexpected receiver parameter in `run`"));
            }
        }
    }
    let sig = extract_run_signature(&run_fn.sig, typed_args.into_iter())?;

    let cfg_attrs: Vec<Attribute> = impl_block.attrs.iter().filter(|a| a.path().is_ident("cfg")).cloned().collect();
    let doc_const = args.doc.resolve_const(&impl_block.attrs);
    let self_ty = (*impl_block.self_ty).clone();
    let (impl_generics, _, where_clause) = impl_block.generics.split_for_impl();

    impl_block.items = kept_items;
    let inherent = if impl_block.items.is_empty() {
        quote!()
    } else {
        quote!(#impl_block)
    };

    let crate_path = &args.crate_path;
    let name_tokens = render_name(&args.name, crate_path);
    let mode_tokens = render_mode(args.mode, crate_path);
    let input_pat = &sig.input_pat;
    let input_ty = &sig.input_ty;
    let env_pat = render_env_pat(&sig.env_param);
    let result_ty = &sig.result_ty;
    let run_attrs = &run_fn.attrs;
    let block = &run_fn.block;

    Ok(quote! {
        #inherent

        #( #cfg_attrs )*
        impl #impl_generics #crate_path::Program for #self_ty #where_clause {
            const NAME: #crate_path::ProgramName = #name_tokens;
            #doc_const
            type Mode = #mode_tokens;
            type Input = #input_ty;
            type Result = #result_ty;

            #( #run_attrs )*
            async fn run(
                &self,
                #input_pat: &Self::Input,
                #env_pat: &mut #crate_path::Env<Self::Mode>,
            ) -> ::core::result::Result<Self::Result, #crate_path::FaultError> #block
        }
    })
}

fn parse_name_arg(input: ParseStream<'_>) -> syn::Result<ProgramNameArg> {
    let expr = input.parse::<Expr>()?;
    match expr {
        Expr::Lit(ExprLit { attrs, lit: Lit::Str(lit) }) if attrs.is_empty() => Ok(ProgramNameArg::Literal(lit)),
        other => Ok(ProgramNameArg::Expr(Box::new(other))),
    }
}

fn validate_free_fn_sig(sig: &Signature) -> syn::Result<()> {
    if let Some(constness) = sig.constness {
        return Err(syn::Error::new(constness.span(), "`#[program]` function cannot be `const`"));
    }
    if let Some(unsafety) = sig.unsafety {
        return Err(syn::Error::new(unsafety.span(), "`#[program]` function cannot be `unsafe`"));
    }
    if let Some(abi) = &sig.abi {
        return Err(syn::Error::new(abi.span(), "`#[program]` function cannot declare an `extern` ABI"));
    }
    if let Some(variadic) = &sig.variadic {
        return Err(syn::Error::new(variadic.span(), "`#[program]` function cannot be variadic"));
    }
    if !sig.generics.params.is_empty() || sig.generics.where_clause.is_some() {
        return Err(syn::Error::new(
            sig.generics.span(),
            "`#[program]` free functions cannot have generic parameters; use `#[program]` on an `impl` block instead",
        ));
    }

    Ok(())
}

fn extract_run_signature<'a>(
    sig: &Signature,
    mut typed: impl Iterator<Item = &'a PatType>,
) -> syn::Result<RunSignature> {
    let first = typed
        .next()
        .ok_or_else(|| syn::Error::new(sig.span(), "`#[program]` requires an `input: &InputType` parameter"))?;
    let input_ty = match &*first.ty {
        Type::Reference(reference) if reference.mutability.is_none() => (*reference.elem).clone(),
        other => {
            return Err(syn::Error::new(
                other.span(),
                "`#[program]` input parameter must be a shared reference `&InputType`",
            ));
        }
    };

    let env_param = match typed.next() {
        None => EnvParam::Omitted,
        Some(second) => {
            let is_mut_ref = matches!(&*second.ty, Type::Reference(r) if r.mutability.is_some());
            if !is_mut_ref {
                return Err(syn::Error::new(
                    second.ty.span(),
                    "`#[program]` environment parameter must be `&mut Env<_>`",
                ));
            }
            EnvParam::Named((*second.pat).clone())
        }
    };

    if let Some(extra) = typed.next() {
        return Err(syn::Error::new(
            extra.span(),
            "`#[program]` accepts at most two parameters: `(input: &InputType)` or `(input: &InputType, env: &mut Env<_>)`",
        ));
    }

    let result_ty = match &sig.output {
        ReturnType::Default => {
            return Err(syn::Error::new(sig.span(), "`#[program]` must return `Result<OutputType, FaultError>`"));
        }
        ReturnType::Type(_, ret_ty) => extract_result_ok_type(ret_ty)?,
    };

    Ok(RunSignature { input_pat: (*first.pat).clone(), input_ty, env_param, result_ty })
}

fn extract_result_ok_type(ty: &Type) -> syn::Result<Type> {
    if let Type::Path(type_path) = ty {
        if let Some(last) = type_path.path.segments.last() {
            let is_result_ident = last.ident == "Result" || last.ident.to_string().ends_with("Result");
            if is_result_ident {
                if let PathArguments::AngleBracketed(angle) = &last.arguments {
                    let arg_count = angle.args.len();
                    if arg_count == 1 || arg_count == 2 {
                        if let Some(GenericArgument::Type(ok_ty)) = angle.args.first() {
                            return Ok(ok_ty.clone());
                        }
                    }
                }
            }
        }
    }

    Err(syn::Error::new(
        ty.span(),
        "`#[program]` must return `Result<OutputType, FaultError>` (or a single-argument `Result<OutputType>` alias)",
    ))
}

fn render_name(name: &ProgramNameArg, crate_path: &Path) -> TokenStream2 {
    match name {
        ProgramNameArg::Literal(lit) => quote!(#crate_path::ProgramName::new(#lit)),
        ProgramNameArg::Expr(expr) => quote!(#expr),
    }
}

fn render_mode(mode: ProgramModeArg, crate_path: &Path) -> TokenStream2 {
    match mode {
        ProgramModeArg::Pure => quote!(#crate_path::Pure),
        ProgramModeArg::Sampled => quote!(#crate_path::Sampled<()>),
        ProgramModeArg::SampledEffects(ty) => {
            let tuple = normalize_tuple_type(*ty);
            quote!(#crate_path::Sampled<#tuple>)
        }
    }
}

fn render_env_pat(env_param: &EnvParam) -> TokenStream2 {
    match env_param {
        EnvParam::Omitted => quote!(_),
        EnvParam::Named(pat) => quote!(#pat),
    }
}

#[cfg(test)]
mod tests {
    use super::{ProgramArgs, ProgramItem, expand};
    use quote::quote;

    fn expand_tokens(attr: proc_macro2::TokenStream, item: proc_macro2::TokenStream) -> syn::Result<String> {
        let args: ProgramArgs = syn::parse2(attr)?;
        let item: ProgramItem = syn::parse2(item)?;

        expand(args, item).map(|tokens| tokens.to_string())
    }

    #[test]
    fn rejects_as_override_on_impl_form() {
        let err = expand_tokens(
            quote!(name = "scale", as = CustomScale),
            quote! {
                impl Scale {
                    fn run(&self, input: &Number) -> Result<Answer, FaultError> {
                        Ok(Answer)
                    }
                }
            },
        )
        .expect_err("`as = ...` on impl must fail");
        assert!(err.to_string().contains("`as = ...` is only valid on a `#[program]` function"));
    }

    #[test]
    fn rejects_sampled_combined_with_effects() {
        let sampled_first = syn::parse2::<ProgramArgs>(quote!(name = "a", sampled, effects = ClockNow))
            .err()
            .map(|err| err.to_string());
        assert!(sampled_first.as_deref().is_some_and(|msg| msg.contains("cannot be combined")));

        let effects_first = syn::parse2::<ProgramArgs>(quote!(name = "a", effects = ClockNow, sampled))
            .err()
            .map(|err| err.to_string());
        assert!(effects_first.as_deref().is_some_and(|msg| msg.contains("cannot be combined")));
    }

    #[test]
    fn rejects_non_shared_ref_input_and_non_result_return() {
        let owned_input = expand_tokens(
            quote!(name = "bad-input"),
            quote! {
                fn bad_input(input: Number) -> Result<Answer, FaultError> {
                    Ok(Answer)
                }
            },
        )
        .expect_err("owned input must fail");
        assert!(owned_input.to_string().contains("shared reference `&InputType`"));

        let bad_return = expand_tokens(
            quote!(name = "bad-ret"),
            quote! {
                fn bad_ret(input: &Number) -> Answer {
                    Answer
                }
            },
        )
        .expect_err("non-Result return must fail");
        assert!(bad_return.to_string().contains("must return `Result<OutputType, FaultError>`"));
    }
}
