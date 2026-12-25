//! `#[kind("…")]` and `#[kind(name = "…")]`: a derived type named as a kind (ADR-0006).

use proc_macro2::TokenStream as TokenStream2;
use quote::{quote, quote_spanned};
use syn::meta;
use syn::parse::{ParseStream, Parser as _};
use syn::token::Group;
use syn::{Attribute, Data, DeriveInput, Expr, ExprLit, Generics, Lit, LitStr, Meta};

/// Whether the derived type is a kind, read from its attributes.
pub enum Declaration {
    /// `#[kind("…")]` or `#[kind(name = "…")]` names it, with this literal.
    Named(LitStr),
    /// No `#[kind]` is written: the derive implements no `Kind`.
    Unnamed,
}

impl Declaration {
    /// The declaration `input` writes, refusing a `#[kind]` that is repeated, misplaced, or holds anything but a name.
    pub fn of(input: &DeriveInput) -> syn::Result<Self> {
        refuse_inner(input)?;
        let mut declaration = Self::Unnamed;

        for attr in input.attrs.iter().filter(|attr| is_kind(attr)) {
            let already = matches!(declaration, Self::Named(_));
            if already {
                return Err(syn::Error::new_spanned(attr, "`kind` is written once on a type"));
            }
            declaration = Self::Named(name_of(attr)?);
        }

        Ok(declaration)
    }

    /// `impl Kind` for a named type. A type with parameters is bounded as its `Schema` is, and keyed by its id, the
    /// trait's default. A type with no parameters is keyed by its name, and bounds nothing on its fields' types, so a
    /// kind that holds a reference to a protocol that takes it is provable. Its id is computed in a constant of its
    /// own, so a name that does not conform stops the build where the kind is defined, though nothing uses it
    /// (ADR-0006).
    pub fn implementation(&self, input: &DeriveInput, schema_generics: &Generics) -> TokenStream2 {
        let Self::Named(literal) = self else {
            return TokenStream2::new();
        };
        let name = &input.ident;
        let (_, ty_generics, _) = input.generics.split_for_impl();
        let (kind_impl, _, kind_where) = schema_generics.split_for_impl();
        let kind_name = quote_spanned! { literal.span() => ::aethereal_data::KindName::new(#literal) };
        let has_parameters = !input.generics.params.is_empty();
        if has_parameters {
            return quote! {
                #[automatically_derived]
                impl #kind_impl ::aethereal_data::Kind for #name #ty_generics #kind_where {
                    const NAME: ::aethereal_data::KindName = #kind_name;
                }
            };
        }

        // The key reads the name through a reference held by a constant, as a constant cannot drop a `KindName`.
        let id = quote_spanned! { name.span() =>
            const _: ::aethereal_data::KindId = ::aethereal_data::KindId::of::<#name>();
        };
        quote! {
            #[automatically_derived]
            impl ::aethereal_data::Kind for #name {
                const NAME: ::aethereal_data::KindName = #kind_name;
                const KEY: ::aethereal_data::KindKey = {
                    const NAME: &::aethereal_data::KindName = &<#name as ::aethereal_data::Kind>::NAME;
                    ::aethereal_data::KindKey::name(NAME)
                };
            }

            #id
        }
    }
}

/// Whether `attr` is `#[kind …]`.
fn is_kind(attr: &Attribute) -> bool {
    attr.path().is_ident("kind")
}

/// The name literal of one `#[kind("…")]` or `#[kind(name = "…")]`, refusing any other key, a value that is not a
/// string literal, and a missing name.
fn name_of(attr: &Attribute) -> syn::Result<LitStr> {
    let Meta::List(_) = &attr.meta else {
        let message = "`kind` needs its name: `#[kind(\"…\")]` or `#[kind(name = \"…\")]`";
        return Err(syn::Error::new_spanned(attr, message));
    };

    attr.parse_args_with(parse_name)
}

/// Parses either a bare string literal (`"…"`) or `name = "…"` inside `#[kind(…)]`.
fn parse_name(input: ParseStream<'_>) -> syn::Result<LitStr> {
    if input.is_empty() {
        return Err(input.error("`kind` needs its name: `#[kind(\"…\")]` or `#[kind(name = \"…\")]`"));
    }

    let is_literal = input.peek(Lit) || input.peek(Group);
    if is_literal {
        let literal = string_literal(input.parse()?)?;
        if !input.is_empty() {
            return Err(input.error("`kind` holds `\"…\"` or `name = \"…\"` and nothing else"));
        }

        return Ok(literal);
    }

    let mut found: Vec<LitStr> = Vec::new();
    meta::parser(|meta| {
        let is_name = meta.path.is_ident("name");
        if !is_name {
            let message = "`kind` holds `\"…\"` or `name = \"…\"` and nothing else";
            return Err(meta.error(message));
        }
        let already = !found.is_empty();
        if already {
            return Err(meta.error("`name` is written once"));
        }
        found.push(string_literal(meta.value()?.parse()?)?);

        Ok(())
    })
    .parse2(input.parse()?)?;

    found.pop().ok_or_else(|| input.error("`kind` needs its name: `#[kind(\"…\")]` or `#[kind(name = \"…\")]`"))
}

/// The string literal `value` is, unwrapping invisible groups a `macro_rules!` fragment wraps it in.
fn string_literal(mut value: Expr) -> syn::Result<LitStr> {
    while let Expr::Group(group) = value {
        value = *group.expr;
    }
    let Expr::Lit(ExprLit { lit: Lit::Str(literal), .. }) = value else {
        return Err(syn::Error::new_spanned(value, "a kind's name is a string literal"));
    };

    Ok(literal)
}

/// Refuses `#[kind]` on a field or a variant; it names the type and is written on the type.
fn refuse_inner(input: &DeriveInput) -> syn::Result<()> {
    let inner: Vec<&Attribute> = match &input.data {
        Data::Struct(data) => data.fields.iter().flat_map(|field| &field.attrs).collect(),
        Data::Enum(data) => {
            let variants = data.variants.iter().flat_map(|variant| &variant.attrs);
            let fields = data.variants.iter().flat_map(|variant| &variant.fields).flat_map(|field| &field.attrs);
            variants.chain(fields).collect()
        }
        Data::Union(_) => Vec::new(),
    };

    for attr in inner {
        if is_kind(attr) {
            return Err(syn::Error::new_spanned(attr, "`kind` names the type and is written on the type"));
        }
    }

    Ok(())
}
