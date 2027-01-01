//! `#[derive(ToolSpec)]` implementation.

use crate::docs::{extract_doc, to_snake_case};
use proc_macro2::TokenStream;
use quote::quote;
use syn::parse::ParseStream;
use syn::spanned::Spanned;
use syn::{DeriveInput, Expr, Ident, LitStr, Token, Type};

struct SpecAttrs {
    name: Option<LitStr>,
    doc: Option<Expr>,
    input: Option<Type>,
    output: Option<Type>,
}

fn parse_spec_attrs(input: &DeriveInput) -> syn::Result<SpecAttrs> {
    let mut parsed = SpecAttrs { name: None, doc: None, input: None, output: None };

    for attr in &input.attrs {
        if !attr.path().is_ident("tool") {
            continue;
        }
        attr.parse_args_with(|stream: ParseStream<'_>| {
            while !stream.is_empty() {
                let key: Ident = stream.parse()?;
                stream.parse::<Token![=]>()?;
                match key.to_string().as_str() {
                    "name" => {
                        if parsed.name.is_some() {
                            return Err(syn::Error::new(key.span(), "duplicate `name` in `#[tool(...)]`"));
                        }
                        parsed.name = Some(stream.parse()?);
                    }
                    "doc" => {
                        if parsed.doc.is_some() {
                            return Err(syn::Error::new(key.span(), "duplicate `doc` in `#[tool(...)]`"));
                        }
                        parsed.doc = Some(stream.parse()?);
                    }
                    "input" => {
                        if parsed.input.is_some() {
                            return Err(syn::Error::new(key.span(), "duplicate `input` in `#[tool(...)]`"));
                        }
                        parsed.input = Some(stream.parse()?);
                    }
                    "output" => {
                        if parsed.output.is_some() {
                            return Err(syn::Error::new(key.span(), "duplicate `output` in `#[tool(...)]`"));
                        }
                        parsed.output = Some(stream.parse()?);
                    }
                    other => {
                        return Err(syn::Error::new(
                            key.span(),
                            format!(
                                "unknown `#[tool(...)]` key `{other}`; expected `output`, `name`, `doc`, or `input`"
                            ),
                        ));
                    }
                }

                if stream.peek(Token![,]) {
                    stream.parse::<Token![,]>()?;
                }
            }
            Ok(())
        })?;
    }

    Ok(parsed)
}

pub fn expand(input: &DeriveInput) -> syn::Result<TokenStream> {
    let attrs = parse_spec_attrs(input)?;
    let ident = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();

    let output_ty = attrs.output.ok_or_else(|| {
        syn::Error::new(input.ident.span(), "`#[derive(ToolSpec)]` requires `#[tool(output = OutType)]`")
    })?;

    let name_lit = attrs.name.unwrap_or_else(|| {
        let snake = to_snake_case(&ident.to_string());
        LitStr::new(&snake, ident.span())
    });

    let doc_tokens = match attrs.doc {
        Some(expr) => quote!(#expr),
        None => {
            let doc = extract_doc(&input.attrs).ok_or_else(|| {
                syn::Error::new(
                    input.ident.span(),
                    "`#[derive(ToolSpec)]` requires a `///` doc comment or `#[tool(doc = ...)]`",
                )
            })?;
            let lit = LitStr::new(&doc, input.span());
            quote!(#lit)
        }
    };

    let input_ty = attrs.input.map_or_else(|| quote!(Self), |ty| quote!(#ty));

    Ok(quote! {
        impl #impl_generics ::aethereal_tools::ToolSpec for #ident #ty_generics #where_clause {
            const NAME: &'static str = #name_lit;
            const DOC: &'static str = #doc_tokens;
            type Input = #input_ty;
            type Output = #output_ty;
        }
    })
}
