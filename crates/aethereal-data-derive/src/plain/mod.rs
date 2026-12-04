//! The `Plain` and `Bound` derives: one field list into a schema and a codec (ADR-0004).

mod enumeration;
pub mod kind;
mod settings;
mod structure;

use crate::lifetimes::reject_lifetimes;
use kind::Declaration;
use proc_macro2::{Span, TokenStream as TokenStream2, TokenTree};
use quote::{quote, quote_spanned};
use settings::Marked;
use syn::spanned::Spanned;
use syn::{Data, DeriveInput, Generics, Ident, Type};

/// Which derive is being expanded.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Derive {
    /// `Plain`: the schema, the codec, and the statement that the type is only its bytes.
    Plain,
    /// `Bound`: the schema and the codec, for a type that holds a bound value.
    Bound,
}

impl Derive {
    /// The derive's name, for error messages.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Plain => "Plain",
            Self::Bound => "Bound",
        }
    }
}

/// What a struct and an enum each supply to the impls.
pub struct Codec {
    /// The expression of `Schema::SHAPE`.
    pub shape: TokenStream2,
    /// The expression of `Schema::RUST_TYPE`.
    pub rust_type: TokenStream2,
    /// The body of `encode`, ending in its result.
    pub encode: TokenStream2,
    /// The body of `decode`, ending in its result.
    pub decode: TokenStream2,
}

/// Expands a derive into `Schema`, `Encode`, and `Decode` impls, for `Plain` the `Plain` impl, for a type
/// `#[kind(name = "…")]` names the `Kind` impl, and for a struct `#[settings]` marks the `Settings` impl and its
/// field handles.
pub fn expand(input: &DeriveInput, derive: Derive) -> syn::Result<TokenStream2> {
    reject_lifetimes(&input.generics, derive.name())?;
    let declaration = Declaration::of(input)?;
    let marked = Marked::of(input, &declaration)?;

    let codec = match &input.data {
        Data::Struct(data) => structure::expand(input, data, derive, &declaration)?,
        Data::Enum(data) => enumeration::expand(input, data, derive, &declaration)?,
        Data::Union(data) => {
            let token = data.union_token;
            let message = format!("{} derive does not support unions", derive.name());
            return Err(syn::Error::new_spanned(token, message));
        }
    };
    let settings = marked.implementation(input)?;

    Ok(quote! {
        #codec

        #settings
    })
}

/// The impls of one derived type, each bounded by the type of every field.
///
/// The codec is written once over every boundary `__B`, so the type crosses
/// exactly the boundaries all its fields cross. `impl Plain`, which only the
/// `Plain` derive writes, requires every field to be `Plain`, so a field that
/// is not is an error at its type. `impl Kind`, written for a named type, is
/// bounded as `Schema` is. `impl Element` is bounded by nothing: a derived type
/// may be a sequence's element wherever it crosses (ADR-0042).
pub fn impls(
    input: &DeriveInput,
    field_types: &[&Type],
    codec: &Codec,
    derive: Derive,
    declaration: &Declaration,
) -> TokenStream2 {
    let name = &input.ident;
    let (_, ty_generics, _) = input.generics.split_for_impl();
    let over_boundary = over_boundary(&input.generics);
    // A non-generic type states its schema unbounded: a bound on a field's type would be proven where the impl is
    // selected, and a kind whose field reaches a reference to a protocol that takes the kind would need its own `Kind`
    // to prove its own `Schema`. A field that is not `Schema` still fails, where its shape is read.
    let schema_generics = if input.generics.params.is_empty() {
        input.generics.clone()
    } else {
        with_field_bounds(&input.generics, field_types, &quote! { ::aethereal_data::Schema })
    };
    let encode_generics = with_field_bounds(&over_boundary, field_types, &quote! { ::aethereal_data::Encode<__B> });
    let decode_generics = with_field_bounds(&over_boundary, field_types, &quote! { ::aethereal_data::Decode<__B> });
    let plain_generics = with_field_bounds(&input.generics, field_types, &quote! { ::aethereal_data::Plain });
    let (schema_impl, _, schema_where) = schema_generics.split_for_impl();
    let (encode_impl, _, encode_where) = encode_generics.split_for_impl();
    let (decode_impl, _, decode_where) = decode_generics.split_for_impl();
    let (plain_impl, _, plain_where) = plain_generics.split_for_impl();
    let (element_impl, _, element_where) = over_boundary.split_for_impl();
    let Codec { shape, rust_type, encode, decode } = codec;
    let plain = match derive {
        Derive::Plain => quote! {
            #[automatically_derived]
            impl #plain_impl ::aethereal_data::Plain for #name #ty_generics #plain_where {}
        },
        Derive::Bound => TokenStream2::new(),
    };
    let kind = declaration.implementation(input, &schema_generics);

    quote! {
        #[automatically_derived]
        impl #schema_impl ::aethereal_data::Schema for #name #ty_generics #schema_where {
            const SHAPE: ::aethereal_data::Shape = #shape;
            const RUST_TYPE: ::aethereal_data::RustType = #rust_type;
        }

        #[automatically_derived]
        impl #encode_impl ::aethereal_data::Encode<__B> for #name #ty_generics #encode_where {
            fn encode(
                &self,
                out: &mut ::aethereal_data::Writer<'_, __B>,
            ) -> ::core::result::Result<(), ::aethereal_data::EncodeError> {
                #encode
            }
        }

        #[automatically_derived]
        impl #decode_impl ::aethereal_data::Decode<__B> for #name #ty_generics #decode_where {
            fn decode(
                input: &mut ::aethereal_data::Reader<'_, __B>,
            ) -> ::core::result::Result<Self, ::aethereal_data::DecodeError> {
                #decode
            }
        }

        #[automatically_derived]
        impl #element_impl ::aethereal_data::Element<__B> for #name #ty_generics #element_where {}

        #plain

        #kind
    }
}

/// The generics with the boundary parameter `__B` added after the type's own.
fn over_boundary(generics: &Generics) -> Generics {
    let mut over = generics.clone();
    over.params.push(syn::parse_quote!(__B: ::aethereal_data::Boundary));

    over
}

/// The generics with `bound` required of every field's type, once for each type, spanned at the first field of it.
fn with_field_bounds(generics: &Generics, field_types: &[&Type], bound: &TokenStream2) -> Generics {
    let mut bounded = generics.clone();
    let predicates = &mut bounded.make_where_clause().predicates;

    let mut bounded_types = Vec::new();
    for field_type in field_types {
        // A type two fields share is bounded once: a bound written twice reads as a slip, as Clippy says.
        let written = quote! { #field_type }.to_string();
        if bounded_types.contains(&written) {
            continue;
        }
        bounded_types.push(written);
        let span = field_type.span();
        let spanned_bound: TokenStream2 = bound.clone().into_iter().map(|token| respan(token, span)).collect();
        predicates.push(syn::parse_quote_spanned!(span => #field_type: #spanned_bound));
    }

    bounded
}

/// `token` placed at `span`, so an unmet bound is reported at the field's type.
fn respan(mut token: TokenTree, span: Span) -> TokenTree {
    token.set_span(span);

    token
}

/// One `Field` entry naming `field_type`'s shape.
pub fn shape_field(name: &str, field_type: &Type) -> TokenStream2 {
    let shape = quote_spanned! { field_type.span() => <#field_type as ::aethereal_data::Schema>::SHAPE };
    quote! {
        ::aethereal_data::Field {
            name: #name,
            shape: #shape,
        }
    }
}

/// One `FieldType` entry naming `field_type`'s concrete Rust type.
pub fn rust_type_field(name: &str, field_type: &Type) -> TokenStream2 {
    let rust_type = quote_spanned! { field_type.span() => &<#field_type as ::aethereal_data::Schema>::RUST_TYPE };
    quote! {
        ::aethereal_data::FieldType {
            name: #name,
            rust_type: #rust_type,
        }
    }
}

/// Encodes the value held in `value`, spanned at the field's type.
pub fn encode_call(value: &TokenStream2, field_type: &Type) -> TokenStream2 {
    let span = field_type.span();
    quote_spanned! { span =>
        <#field_type as ::aethereal_data::Encode<__B>>::encode(#value, out)?;
    }
}

/// Decodes into `decode_ident`, spanned at the field's type.
pub fn decode_binding(decode_ident: &Ident, field_type: &Type) -> TokenStream2 {
    let span = field_type.span();
    quote_spanned! { span =>
        let #decode_ident = <#field_type as ::aethereal_data::Decode<__B>>::decode(input)?;
    }
}
