//! Token-passthrough `quine! { ... }` procedural macro (ADR-0066).
//!
//! Runs Quine's shared syntax/subset validator (`aethereal_quine::syntax::validate_file`) at `rustc` compile time and
//! passes every function body's original tokens and spans verbatim to `rustc`, expanding only zero-dead-token ADR-0059
//! actor context parameters (`&mut Turn`, `&mut Turn<Guard>`, `&mut Beginning`, `&mut Ending`).

#![forbid(unsafe_code)]

use aethereal_quine::syntax::{expand_for_rustc, validate_file};
use proc_macro::TokenStream;

/// Checks that the enclosed Rust items conform to the Quine subset and passes them through to `rustc`.
#[proc_macro]
pub fn quine(input: TokenStream) -> TokenStream {
    let tokens = proc_macro2::TokenStream::from(input);
    let file = match syn::parse2::<syn::File>(tokens) {
        Ok(file) => file,
        Err(err) => return err.into_compile_error().into(),
    };
    if let Err(errors) = validate_file(&file) {
        let mut combined: Option<syn::Error> = None;
        for error in errors {
            let syn_err = syn::Error::new(error.span, error.message);
            if let Some(existing) = &mut combined {
                existing.combine(syn_err);
            } else {
                combined = Some(syn_err);
            }
        }
        if let Some(err) = combined {
            return err.into_compile_error().into();
        }
    }
    expand_for_rustc(&file).into()
}
