//! `#[derive(Portability)]`: a type's portable form, its fields under their names, which the next version of its code
//! reads by field name, a field marked `#[portable]` read field by field in turn (ADR-0054). `aethereal-actor`
//! re-exports it beside the trait.

use crate::lifetimes::reject_lifetimes;
use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote};
use syn::{Data, DataEnum, DeriveInput, Field, Fields, Generics, Ident, Meta, parse_quote};

/// One field of a portable form: its type in the form, the expression that reads it, and what its type must be.
struct Part {
    declared: TokenStream2,
    read: TokenStream2,
    bound: TokenStream2,
    portable: bool,
}

/// What a type's portable form is: its definition, whether it borrows the old value, the body of its read, and the
/// bounds its fields need.
struct Form {
    definition: TokenStream2,
    borrows: bool,
    read: TokenStream2,
    bounds: Vec<TokenStream2>,
}

/// The portable form of the struct or enum `input` and `impl Portability` linking the two: a type named `Portable` and
/// the type's name, of its fields under the same names, in the same positions, and of the same visibilities, each the
/// result of reading the field.
pub fn expand(input: &DeriveInput) -> syn::Result<TokenStream2> {
    reject_lifetimes(&input.generics, "Portability")?;

    let name = &input.ident;
    let form = format_ident!("Portable{name}");
    let form_doc = format!(
        "The portable form of `{name}`: each of its fields as the value it was read out of held it (ADR-0054)."
    );
    let built = match &input.data {
        Data::Struct(data) => structure(input, &form, &data.fields)?,
        Data::Enum(data) => enumeration(input, &form, data)?,
        Data::Union(_) => {
            let message = "`Portability` reads a value's fields by name: derive it on a struct or an enum";
            return Err(syn::Error::new_spanned(&input.ident, message));
        }
    };
    let (definition, read, bounds) = (built.definition, built.read, built.bounds);
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    let predicates = where_clause.map(|clause| &clause.predicates);
    let form_generics = with_old(&input.generics, built.borrows);
    let (_, form_ty, _) = form_generics.split_for_impl();

    Ok(quote! {
        #[doc = #form_doc]
        #[allow(dead_code, reason = "a version reads its portable form only in a `take_over` it writes")]
        #definition

        #[automatically_derived]
        impl #impl_generics ::aethereal_actor::Portability for #name #ty_generics
        where
            #( #bounds, )*
            #predicates
        {
            type Form<'old> = #form #form_ty;

            fn read_value<'old>(
                old: ::aethereal_actor::OldValue<'old>,
            ) -> ::core::result::Result<::aethereal_actor::Portable<'old, Self>, ::aethereal_actor::TakeOverError> {
                #read
            }
        }
    })
}

/// `generics` with the `'old` lifetime first, when `borrows`.
fn with_old(generics: &Generics, borrows: bool) -> Generics {
    let mut generics = generics.clone();
    if borrows {
        generics.params.insert(0, parse_quote!('old));
    }

    generics
}

/// The read of one value's fields, `fields`, into the form `construction` builds of them, handed over beside every
/// field of the old value.
fn handed_over(fields: &TokenStream2, construction: &TokenStream2) -> TokenStream2 {
    quote! {
        let fields = #fields;
        let form = #construction;
        ::core::result::Result::Ok(::aethereal_actor::Portable { form, values: fields.finish() })
    }
}

/// A struct's form: a struct of its fields, each read by its name, named or held by position as the struct's are.
fn structure(input: &DeriveInput, form: &Ident, fields: &Fields) -> syn::Result<Form> {
    let vis = &input.vis;
    let parts = parts(fields)?;
    let borrows = parts.iter().any(|part| part.portable);
    let generics = with_old(&input.generics, borrows);
    let (impl_generics, _, _) = generics.split_for_impl();
    let where_clause = form_where(&generics, &parts);
    let declared: Vec<_> = parts.iter().map(|part| &part.declared).collect();
    let reads: Vec<_> = parts.iter().map(|part| &part.read).collect();

    let (definition, construction) = match fields {
        Fields::Named(named) => {
            let docs = named.named.iter().map(|field| field_doc(field.ident.as_ref().map(ToString::to_string)));
            let idents: Vec<_> = named.named.iter().map(|field| &field.ident).collect();
            let field_vis = named.named.iter().map(|field| &field.vis);
            let definition = quote! {
                #vis struct #form #impl_generics #where_clause { #( #[doc = #docs] #field_vis #idents: #declared, )* }
            };

            (definition, quote! { #form { #( #idents: #reads, )* } })
        }
        Fields::Unnamed(unnamed) => {
            let docs = (0..unnamed.unnamed.len()).map(|position| field_doc(Some(position.to_string())));
            let field_vis = unnamed.unnamed.iter().map(|field| &field.vis);
            let definition = quote! {
                #vis struct #form #impl_generics ( #( #[doc = #docs] #field_vis #declared, )* ) #where_clause;
            };

            (definition, quote! { #form ( #( #reads, )* ) })
        }
        Fields::Unit => (quote! { #vis struct #form #impl_generics #where_clause; }, quote! { #form }),
    };

    let read = handed_over(&quote! { old.fields()? }, &construction);
    let bounds = parts.into_iter().map(|part| part.bound).collect();

    Ok(Form { definition, borrows, read, bounds })
}

/// An enum's form: an enum of its variants, the one the old value holds matched by its name, and its fields each read
/// by its name, named or held by position as the variant's are.
fn enumeration(input: &DeriveInput, form: &Ident, data: &DataEnum) -> syn::Result<Form> {
    let vis = &input.vis;
    let type_name = input.ident.to_string();
    let mut all = Vec::new();
    let mut variants = Vec::new();
    let mut arms = Vec::new();
    for variant in &data.variants {
        let ident = &variant.ident;
        let label = ident.to_string();
        let parts = parts(&variant.fields)?;
        let declared: Vec<_> = parts.iter().map(|part| &part.declared).collect();
        let reads: Vec<_> = parts.iter().map(|part| &part.read).collect();
        let (declaration, construction) = match &variant.fields {
            Fields::Named(named) => {
                let docs = named.named.iter().map(|field| field_doc(field.ident.as_ref().map(ToString::to_string)));
                let idents: Vec<_> = named.named.iter().map(|field| &field.ident).collect();
                let declaration = quote! { #ident { #( #[doc = #docs] #idents: #declared, )* } };

                (declaration, quote! { #form::#ident { #( #idents: #reads, )* } })
            }
            Fields::Unnamed(_) => (quote! { #ident ( #( #declared, )* ) }, quote! { #form::#ident ( #( #reads, )* ) }),
            Fields::Unit => (quote! { #ident }, quote! { #form::#ident }),
        };
        variants.push(declaration);
        let read = handed_over(&quote! { variant.fields() }, &construction);
        arms.push(quote! { #label => { #read } });
        all.extend(parts);
    }

    let borrows = all.iter().any(|part| part.portable);
    let generics = with_old(&input.generics, borrows);
    let (impl_generics, _, _) = generics.split_for_impl();
    let where_clause = form_where(&generics, &all);
    let definition = quote! { #vis enum #form #impl_generics #where_clause { #( #variants, )* } };
    let read = quote! {
        let variant = old.variant()?;
        match variant.name() {
            #( #arms )*
            _ => ::core::result::Result::Err(variant.unknown(#type_name)),
        }
    };
    let bounds = all.into_iter().map(|part| part.bound).collect();

    Ok(Form { definition, borrows, read, bounds })
}

/// The form's where clause: the type's own, and each `#[portable]` field's type implementing `Portability`, which the
/// form names its form of.
fn form_where(generics: &Generics, parts: &[Part]) -> TokenStream2 {
    let predicates = generics.where_clause.as_ref().map(|clause| &clause.predicates);
    let portable = parts.iter().filter(|part| part.portable).map(|part| &part.bound);

    quote! { where #( #portable, )* #predicates }
}

/// Each of `fields`' parts, a field held by position named by its position.
fn parts(fields: &Fields) -> syn::Result<Vec<Part>> {
    fields
        .iter()
        .enumerate()
        .map(|(position, field)| {
            let label = field.ident.as_ref().map_or_else(|| position.to_string(), ToString::to_string);
            part(field, &label)
        })
        .collect()
}

/// The part of the field `field`, read under `label`: into its type's portable form when it is marked `#[portable]`,
/// and whole otherwise.
fn part(field: &Field, label: &str) -> syn::Result<Part> {
    let ty = &field.ty;
    let portable = is_portable(field)?;
    let error = quote! { ::aethereal_actor::TakeOverError };
    let part = if portable {
        Part {
            declared: quote! {
                ::core::result::Result<::core::option::Option<::aethereal_actor::Portable<'old, #ty>>, #error>
            },
            read: quote! { fields.nested::<#ty>(#label)? },
            bound: quote! { #ty: ::aethereal_actor::Portability },
            portable,
        }
    } else {
        Part {
            declared: quote! { ::core::result::Result<::core::option::Option<#ty>, #error> },
            read: quote! { fields.read::<#ty>(#label)? },
            bound: quote! {
                #ty: ::aethereal_actor::__derive::Decode<::aethereal_actor::Within> + ::aethereal_actor::__derive::Schema
            },
            portable,
        }
    };

    Ok(part)
}

/// Whether `field` is marked `#[portable]`, read field by field into its type's portable form.
fn is_portable(field: &Field) -> syn::Result<bool> {
    let mut portable = false;
    for attribute in field.attrs.iter().filter(|attribute| attribute.path().is_ident("portable")) {
        let Meta::Path(_) = &attribute.meta else {
            return Err(syn::Error::new_spanned(attribute, "`#[portable]` takes no arguments"));
        };
        if portable {
            return Err(syn::Error::new_spanned(attribute, "`#[portable]` is written once on a field"));
        }
        portable = true;
    }

    Ok(portable)
}

/// The doc of the field `label` in the form.
fn field_doc(label: Option<String>) -> String {
    let label = label.unwrap_or_default();

    format!(
        "`{label}`: `Ok(Some)` as the old value held it, `Ok(None)` when it had none of that name, and \
         `Err(TakeOverError::Mismatch)` when it held one of another layout."
    )
}
