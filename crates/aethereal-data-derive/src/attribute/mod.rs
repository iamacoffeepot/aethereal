//! `#[kind(…)]` written as an attribute, above the type's derive: it writes the type's `Kind` itself, and with
//! `erase(without = "…")` writes the type twice, as it is in the builds with the feature and erased in those without
//! (ADR-0006).
//!
//! ```text
//! #[kind(name = "…", erase(without = "host"))] #[derive(Bound)] struct S { gpu: Handle<Gpu>, … }
//!     ──> #[cfg(feature = "host")] #[derive(Bound)] struct S { gpu: Handle<Gpu>, … }
//!         #[cfg(not(feature = "host"))] #[derive(Bound)] struct S { gpu: Handle<::aethereal_actor::Erased>, … }
//!         impl Kind for S, once for each
//! ```
//!
//! Either copy is laid out alike, as only what a layout-invariant wrapper wraps differs ([`erase`]), so the kind is
//! one kind in every build: a guest built without the feature names the kind its host runs.

mod erase;
#[cfg(test)]
mod tests;

use crate::plain::kind::Declaration;
use crate::plain::with_field_bounds;
use erase::Erasures;
use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::quote;
use syn::meta::{self, ParseNestedMeta};
use syn::parse::Parser;
use syn::token::Paren;
use syn::{Data, DeriveInput, Expr, ExprLit, Fields, Lit, LitStr, Type};

/// What `#[kind(…)]` written as an attribute says.
struct Options {
    /// The kind's name: none for a type that is no kind of its own but is erased as a kind that holds it is.
    name: Option<LitStr>,
    /// The feature whose builds hold the type as written, when it is erased in the others.
    erase: Option<LitStr>,
}

/// The type `item`, written as `#[kind(attribute)]` says, with its `Kind`.
pub fn expand(attribute: TokenStream2, item: TokenStream2) -> syn::Result<TokenStream2> {
    let options = Options::parse(attribute)?;
    let input: DeriveInput = syn::parse2(item)?;
    refuse_helper(&input)?;

    let Some(feature) = &options.erase else {
        let kind = kind(&input, options.name.as_ref());
        return Ok(quote! {
            #input

            #kind
        });
    };

    let mut erased = input.clone();
    let mut erasures = Erasures::default();
    for ty in field_types(&mut erased.data)? {
        erase::erase(ty, &mut erasures)?;
    }
    if erasures.count == 0 {
        let message = "`erase` rewrites the `Handle`, `Given`, `Held`, and `ActorRef` the type holds, and it holds none: \
                       write the type without it";
        return Err(syn::Error::new_spanned(&input.ident, message));
    }
    let written_kind = kind(&input, options.name.as_ref());
    let erased_kind = kind(&erased, options.name.as_ref());

    Ok(quote! {
        #[cfg(feature = #feature)]
        #input

        #[cfg(feature = #feature)]
        const _: () = {
            #written_kind
        };

        #[cfg(not(feature = #feature))]
        #erased

        #[cfg(not(feature = #feature))]
        const _: () = {
            #erased_kind
        };
    })
}

impl Options {
    /// The options `attribute` writes, refusing an unknown or repeated one, an `erase` with no `without`, and a
    /// `#[kind]` that says nothing.
    fn parse(attribute: TokenStream2) -> syn::Result<Self> {
        let mut options = Self { name: None, erase: None };
        meta::parser(|meta| {
            if meta.path.is_ident("name") {
                if options.name.is_some() {
                    return Err(meta.error("`name` is written once"));
                }
                options.name = Some(literal(meta.value()?.parse()?)?);
                return Ok(());
            }
            if meta.path.is_ident("erase") {
                if options.erase.is_some() {
                    return Err(meta.error("`erase` is written once"));
                }
                options.erase = Some(without(&meta)?);
                return Ok(());
            }

            Err(meta.error("`kind` holds `name = \"…\"` and `erase(without = \"…\")`"))
        })
        .parse2(attribute)?;

        let says_nothing = options.name.is_none() && options.erase.is_none();
        if says_nothing {
            let message = "`kind` needs its name, `#[kind(name = \"…\")]`, or what it erases, `#[kind(erase(without = \
                           \"…\"))]`";
            return Err(syn::Error::new(Span::call_site(), message));
        }

        Ok(options)
    }
}

/// The feature of `erase(without = "…")`: written out, as which builds hold the type as written is the crate's to
/// choose, never a default.
fn without(meta: &ParseNestedMeta<'_>) -> syn::Result<LitStr> {
    let message = "`erase` names the feature whose builds hold the type as written: `erase(without = \"…\")`";
    if !meta.input.peek(Paren) {
        return Err(meta.error(message));
    }
    let mut found: Option<LitStr> = None;
    meta.parse_nested_meta(|inner| {
        if !inner.path.is_ident("without") {
            return Err(inner.error(message));
        }
        if found.is_some() {
            return Err(inner.error("`erase` names one feature, `erase(without = \"…\")`"));
        }
        found = Some(literal(inner.value()?.parse()?)?);

        Ok(())
    })?;

    found.ok_or_else(|| meta.error(message))
}

/// The string literal `value` is, through the invisible groups a `macro_rules!` fragment wraps it in.
fn literal(mut value: Expr) -> syn::Result<LitStr> {
    while let Expr::Group(group) = value {
        value = *group.expr;
    }
    let Expr::Lit(ExprLit { lit: Lit::Str(literal), .. }) = value else {
        return Err(syn::Error::new_spanned(value, "a string literal"));
    };

    Ok(literal)
}

/// `impl Kind` for `input`, named `name`, bounded as its derived `Schema` is: nothing when it has no name.
fn kind(input: &DeriveInput, name: Option<&LitStr>) -> TokenStream2 {
    let Some(name) = name else {
        return TokenStream2::new();
    };
    let schema_generics = if input.generics.params.is_empty() {
        input.generics.clone()
    } else {
        let mut types: Vec<&Type> = Vec::new();
        match &input.data {
            Data::Struct(data) => types.extend(data.fields.iter().map(|field| &field.ty)),
            Data::Enum(data) => types.extend(data.variants.iter().flat_map(|variant| &variant.fields).map(|f| &f.ty)),
            Data::Union(_) => {}
        }
        with_field_bounds(&input.generics, &types, &quote! { ::aethereal_data::Schema })
    };

    Declaration::Named(name.clone()).implementation(input, &schema_generics)
}

/// Every field type of `data`, to be erased.
fn field_types(data: &mut Data) -> syn::Result<Vec<&mut Type>> {
    let fields: Vec<&mut Fields> = match data {
        Data::Struct(data) => vec![&mut data.fields],
        Data::Enum(data) => data.variants.iter_mut().map(|variant| &mut variant.fields).collect(),
        Data::Union(data) => {
            let message = "a kind is a struct or an enum, never a union";
            return Err(syn::Error::new_spanned(data.union_token, message));
        }
    };

    Ok(fields.into_iter().flat_map(|fields| fields.iter_mut().map(|field| &mut field.ty)).collect())
}

/// Refuses a second `#[kind]` beneath this one, which its derive would read as a name of its own.
fn refuse_helper(input: &DeriveInput) -> syn::Result<()> {
    let helper = input.attrs.iter().find(|attr| attr.path().is_ident("kind"));

    helper.map_or(Ok(()), |attr| Err(syn::Error::new_spanned(attr, "`kind` is written once on a type")))
}
