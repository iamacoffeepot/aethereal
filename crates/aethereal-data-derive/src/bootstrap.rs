//! `#[derive(Bootstrap)]`: an actor whose config is its settings bootstraps itself from them on every host (ADR-0029).

use crate::plain::kind::Declaration;
use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::DeriveInput;

/// `impl<H: Host> Bootstrap<H>` for the actor `input`: its settings are its config, under the section its kind name's
/// last segment names; it needs nothing, provides nothing, and begins as a singleton from its settings. The name is
/// read from the derive's own `#[kind(name = "…")]`, or, when `#[kind]` is written as an attribute above the derives
/// and has written `Kind` itself, from the kind's name as it is built.
pub fn expand(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let has_parameters = !input.generics.params.is_empty();
    if has_parameters {
        return Err(syn::Error::new_spanned(&input.generics, "a derived `Bootstrap` is for a type with no parameters"));
    }

    let name = &input.ident;
    let section = match Declaration::of(input)? {
        Declaration::Named(literal) => {
            let section = last_segment(&literal.value()).to_owned();
            quote!(#section)
        }
        Declaration::Unnamed => quote! {
            ::aethereal_substrate::__derive::KindName::of::<Self>().last_segment()
        },
    };

    Ok(quote! {
        #[automatically_derived]
        impl<__H: ::aethereal_substrate::Host> ::aethereal_substrate::Bootstrap<__H> for #name {
            const SECTION: &'static str = #section;
            type Settings = <Self as ::aethereal_substrate::__derive::Actor>::Config;
            type Needs = ();
            type Provides = ();

            async fn bootstrap(
                settings: Self::Settings,
                (): (),
                cx: &mut ::aethereal_substrate::Bootstrapping<'_, __H, Self>,
            ) -> ::core::result::Result<(), ::aethereal_substrate::Unbuilt> {
                cx.begin(&(), settings)?;

                ::core::result::Result::Ok(())
            }
        }
    })
}

/// The last segment of the kind name `kind`: what follows its last `.`, or the whole name when it has none.
fn last_segment(kind: &str) -> &str {
    kind.rsplit('.').next().unwrap_or(kind)
}

#[cfg(test)]
mod tests {
    use super::last_segment;

    #[test]
    fn the_section_is_the_last_segment() {
        // Catches a section named by the first segment, or by the whole name with its dots, which `--set` reads as a
        // path's separator.
        assert_eq!(last_segment("aether.example.scene"), "scene");
        assert_eq!(last_segment("scene"), "scene");
    }
}
