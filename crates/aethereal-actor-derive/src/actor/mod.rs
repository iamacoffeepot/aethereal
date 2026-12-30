//! `#[actor]`: an actor written as one block (ADR-0059).
//!
//! ```text
//! #[actor(options)] impl Name { … } ──> options: key, parent, depends, spawns, with, run(with = "feature")
//!                                   └─> block: begin, end, each handler by its role word, the other items
//!                                         ──> ChildOf, Takes and Carries for each kind taken, and, behind the
//!                                             feature `run` names, Actor, one impl for each handler, and impl
//!                                             Name of the rest
//! ```

mod block;
mod each;
mod emit;
mod handler;
mod lists;
mod options;
mod role;

use block::Block;
use options::{Options, Run};
use proc_macro2::TokenStream;
use quote::ToTokens;
use role::Role;
use syn::ItemImpl;

/// The impls `#[actor(attribute)]` writes for the block `item`.
pub fn expand(attribute: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let options = Options::parse(attribute)?;
    let block = Block::read(syn::parse2::<ItemImpl>(item)?)?;
    gated(&block, &options)?;

    Ok(emit::emit(&block, &options))
}

/// Refuses a handler gated on anything but the feature the actor runs with: a `#[tell]` or a `#[request]` of an actor
/// that runs only `with` a feature may be kept to it, `#[cfg(feature = "…")]`, as one only a sender in the builds
/// that run it reaches, whose kind the others need not have. Every other handler is in every build that runs the
/// actor, as its `Handles` lists it there.
fn gated(block: &Block, options: &Options) -> syn::Result<()> {
    for handler in &block.handlers {
        for gate in handler.gates() {
            let Run::With(feature) = &options.run else {
                let message = "a handler is kept to a feature only on an actor that runs with it: \
                               `#[actor(run(with = \"…\"))]`";
                return Err(syn::Error::new_spanned(gate, message));
            };
            let is_mail = matches!(handler.role, Role::Request | Role::Tell);
            let expected = quote::quote!(cfg(feature = #feature)).to_string();
            let is_feature = gate.meta.to_token_stream().to_string() == expected;
            let is_kept = is_mail && is_feature;
            if !is_kept {
                let message = format!(
                    "a `#[tell]` or a `#[request]` is kept only to the feature its actor runs with, `#[{expected}]`: \
                     every other handler is in each build that runs the actor"
                );
                return Err(syn::Error::new_spanned(gate, message));
            }
        }
    }

    Ok(())
}
