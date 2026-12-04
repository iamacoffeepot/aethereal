//! Token-passthrough expansion for `quine! { ... }` targeting `rustc` (ADR-0066 §3).
//!
//! Preserves all user function bodies and original token spans verbatim, rewriting only zero-dead-token ADR-0059 actor
//! context parameter shorthands inside `#[actor(...)]` blocks:
//! - `&mut Beginning` -> `&mut Beginning<'_, Self>`
//! - `&mut Ending` -> `&mut Ending<'_, Self>`
//! - `&mut Turn` -> `&mut Turn<'_, Self>`
//! - `&mut Turn<Guard>` -> `&mut Turn<'_, Self, Guard>`

use proc_macro2::TokenStream;
use quote::{ToTokens, quote_spanned};
use syn::spanned::Spanned;
use syn::{FnArg, GenericArgument, ImplItem, Item, PathArguments, Type, TypePath};

/// Expands a validated Quine [`syn::File`] for `rustc` without rewriting function bodies.
#[must_use]
pub fn expand_for_rustc(file: &syn::File) -> TokenStream {
    let mut expanded = file.clone();
    for item in &mut expanded.items {
        if let Item::Impl(item_impl) = item
            && is_actor_impl(&item_impl.attrs)
        {
            for impl_item in &mut item_impl.items {
                if let ImplItem::Fn(method) = impl_item {
                    for input in &mut method.sig.inputs {
                        if let FnArg::Typed(pat_type) = input {
                            rewrite_actor_context_type(&mut pat_type.ty);
                        }
                    }
                }
            }
        }
    }
    expanded.to_token_stream()
}

fn is_actor_impl(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| attr.path().segments.last().is_some_and(|seg| seg.ident == "actor"))
}

fn rewrite_actor_context_type(ty: &mut Type) {
    let Type::Reference(reference) = ty else {
        return;
    };
    let Type::Path(TypePath { qself: None, path }) = &mut *reference.elem else {
        return;
    };
    let Some(last) = path.segments.last_mut() else {
        return;
    };
    let span = last.ident.span();
    let ident_str = last.ident.to_string();
    match ident_str.as_str() {
        "Beginning" | "Ending" | "Turn" => match &last.arguments {
            PathArguments::None => {
                let args: syn::AngleBracketedGenericArguments =
                    syn::parse2(quote_spanned! { span => <'_, Self> }).expect("valid angle bracketed args");
                last.arguments = PathArguments::AngleBracketed(args);
            }
            PathArguments::AngleBracketed(existing) if ident_str == "Turn" => {
                let has_lifetime = existing.args.iter().any(|arg| matches!(arg, GenericArgument::Lifetime(_)));
                let type_args: Vec<&Type> = existing
                    .args
                    .iter()
                    .filter_map(|arg| match arg {
                        GenericArgument::Type(inner) => Some(inner),
                        _ => None,
                    })
                    .collect();
                if !has_lifetime && type_args.len() == 1 {
                    let guard = type_args[0];
                    let guard_span = guard.span();
                    let args: syn::AngleBracketedGenericArguments =
                        syn::parse2(quote_spanned! { guard_span => <'_, Self, #guard> })
                            .expect("valid guarded turn args");
                    last.arguments = PathArguments::AngleBracketed(args);
                }
            }
            _ => {}
        },
        _ => {}
    }
}
