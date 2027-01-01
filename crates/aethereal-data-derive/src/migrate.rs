//! `#[derive(Migrate)]`: named-field layout migration over any boundary with default reader offers (ADR-0054, ADR-0063).

use crate::lifetimes::reject_lifetimes;
use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::spanned::Spanned;
use syn::{Data, DataEnum, DeriveInput, Expr, Field, Fields, Generics, Type, parse_quote};

enum FieldDefault {
    Required,
    TraitDefault,
    Expr(Expr),
}

struct FieldSpec {
    default: FieldDefault,
    nested: bool,
}

struct BuiltField {
    read: TokenStream2,
    ty: Type,
    nested: bool,
}

pub fn expand(input: &DeriveInput) -> syn::Result<TokenStream2> {
    reject_lifetimes(&input.generics, "Migrate")?;

    let name = &input.ident;
    let (body, built_fields) = match &input.data {
        Data::Struct(data) => expand_struct(name, &data.fields)?,
        Data::Enum(data) => expand_enum(name, data)?,
        Data::Union(_) => {
            return Err(syn::Error::new_spanned(
                &input.ident,
                "`Migrate` reads fields by name: derive it on a struct or an enum",
            ));
        }
    };

    let mut generics = over_boundary(&input.generics);
    let (_, ty_generics, _) = input.generics.split_for_impl();
    add_bounds(&mut generics, &built_fields);
    let (impl_generics, _, where_clause) = generics.split_for_impl();

    Ok(quote! {
        #[automatically_derived]
        impl #impl_generics ::aethereal_data::Migrate<__B> for #name #ty_generics #where_clause {
            fn migrate_value(
                value: ::aethereal_data::NamedValue<'_>,
                budget: &mut ::aethereal_data::Budget,
            ) -> ::core::result::Result<Self, ::aethereal_data::MigrateError> {
                #body
            }
        }
    })
}

fn over_boundary(generics: &Generics) -> Generics {
    let mut over = generics.clone();
    over.params.push(parse_quote!(__B: ::aethereal_data::Boundary));
    over
}

fn add_bounds(generics: &mut Generics, fields: &[BuiltField]) {
    let predicates = &mut generics.make_where_clause().predicates;
    predicates.push(parse_quote!(for<'__migrate> __B::ReaderOffers<'__migrate>: ::core::default::Default));

    let mut plain_seen = Vec::new();
    let mut nested_seen = Vec::new();
    for field in fields {
        let ty = &field.ty;
        let written = quote!(#ty).to_string();
        if field.nested {
            if nested_seen.contains(&written) {
                continue;
            }
            nested_seen.push(written);
            let span = ty.span();
            predicates.push(syn::parse_quote_spanned!(span => #ty: ::aethereal_data::Migrate<__B>));
        } else {
            if plain_seen.contains(&written) {
                continue;
            }
            plain_seen.push(written);
            let span = ty.span();
            predicates
                .push(syn::parse_quote_spanned!(span => #ty: ::aethereal_data::Decode<__B> + ::aethereal_data::Schema));
        }
    }
}

fn expand_struct(name: &syn::Ident, fields: &Fields) -> syn::Result<(TokenStream2, Vec<BuiltField>)> {
    let (construction, built) = build_fields(quote!(#name), fields)?;
    let fields_pat = if matches!(fields, Fields::Unit) {
        quote!(_)
    } else {
        quote!(fields)
    };
    let body = quote! {
        let ::aethereal_data::NamedValue::Struct(#fields_pat) = value else {
            return ::core::result::Result::Err(::aethereal_data::MigrateError::Decode(
                ::aethereal_data::DecodeError::NotAStruct,
            ));
        };
        ::core::result::Result::Ok(#construction)
    };
    Ok((body, built))
}

fn expand_enum(name: &syn::Ident, data: &DataEnum) -> syn::Result<(TokenStream2, Vec<BuiltField>)> {
    let type_label = name.to_string();
    let mut arms = Vec::with_capacity(data.variants.len());
    let mut all_built = Vec::new();

    for variant in &data.variants {
        let ident = &variant.ident;
        let label = ident.to_string();
        let (construction, built) = build_fields(quote!(#name::#ident), &variant.fields)?;
        all_built.extend(built);
        arms.push(quote! {
            #label => ::core::result::Result::Ok(#construction),
        });
    }

    let fields_pat = if all_built.is_empty() {
        quote!(_)
    } else {
        quote!(fields)
    };
    let body = quote! {
        let ::aethereal_data::NamedValue::Variant { name, selector, fields: #fields_pat } = value else {
            return ::core::result::Result::Err(::aethereal_data::MigrateError::Decode(
                ::aethereal_data::DecodeError::NotAnEnum,
            ));
        };
        match name {
            #( #arms )*
            _ => ::core::result::Result::Err(::aethereal_data::MigrateError::UnknownVariant {
                of: #type_label,
                selector,
            }),
        }
    };
    Ok((body, all_built))
}

fn build_fields(constructor: TokenStream2, fields: &Fields) -> syn::Result<(TokenStream2, Vec<BuiltField>)> {
    match fields {
        Fields::Unit => Ok((constructor, Vec::new())),
        Fields::Named(named) => {
            let mut built = Vec::with_capacity(named.named.len());
            let mut inits = Vec::with_capacity(named.named.len());
            for field in &named.named {
                let ident = field.ident.as_ref().expect("named field has ident");
                let key = ident.to_string();
                let item = build_one_field(field, &key)?;
                let read = &item.read;
                inits.push(quote!(#ident: #read));
                built.push(item);
            }
            Ok((quote!(#constructor { #( #inits, )* }), built))
        }
        Fields::Unnamed(unnamed) => {
            let mut built = Vec::with_capacity(unnamed.unnamed.len());
            let mut inits = Vec::with_capacity(unnamed.unnamed.len());
            for (index, field) in unnamed.unnamed.iter().enumerate() {
                let key = index.to_string();
                let item = build_one_field(field, &key)?;
                inits.push(item.read.clone());
                built.push(item);
            }
            Ok((quote!(#constructor ( #( #inits, )* )), built))
        }
    }
}

fn build_one_field(field: &Field, key: &str) -> syn::Result<BuiltField> {
    let spec = parse_field_spec(field)?;
    let ty = field.ty.clone();
    let fetch = if spec.nested {
        quote!(::aethereal_data::migrate_nested::<#ty, __B>(&fields, #key, budget)?)
    } else {
        quote!(::aethereal_data::migrate_field::<#ty, __B>(&fields, #key, budget)?)
    };
    let read = match spec.default {
        FieldDefault::Required => {
            quote!(#fetch.ok_or(::aethereal_data::MigrateError::Missing { field: #key })?)
        }
        FieldDefault::TraitDefault => {
            quote!(#fetch.unwrap_or_else(::core::default::Default::default))
        }
        FieldDefault::Expr(expr) => {
            quote!(#fetch.unwrap_or_else(|| #expr))
        }
    };
    Ok(BuiltField { read, ty, nested: spec.nested })
}

fn parse_field_spec(field: &Field) -> syn::Result<FieldSpec> {
    let mut default = FieldDefault::Required;
    let mut saw_default = false;
    let mut nested = false;

    for attr in &field.attrs {
        if !attr.path().is_ident("migrate") {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("default") {
                if saw_default {
                    return Err(syn::Error::new(meta.path.span(), "duplicate `default` in `#[migrate(...)]`"));
                }
                saw_default = true;
                if meta.input.peek(syn::Token![=]) {
                    let value = meta.value()?;
                    let expr: Expr = value.parse()?;
                    default = FieldDefault::Expr(expr);
                } else {
                    default = FieldDefault::TraitDefault;
                }
                return Ok(());
            }
            if meta.path.is_ident("nested") {
                if nested {
                    return Err(syn::Error::new(meta.path.span(), "duplicate `nested` in `#[migrate(...)]`"));
                }
                nested = true;
                return Ok(());
            }
            Err(syn::Error::new(
                meta.path.span(),
                "expected `default`, `default = <expr>`, or `nested` inside `#[migrate(...)]`",
            ))
        })?;
    }

    Ok(FieldSpec { default, nested })
}
