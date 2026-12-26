//! A part written out: its event enum, its props, and its `impl Part`.
//!
//! ```text
//! pub enum TagEditorEvent { Add, Remove(<TagEditor as EventArg<{hash("remove")}, 0>>::Type), Action0 }
//! pub struct TagEditorProps { pub palette: Palette }
//!
//! impl Part for TagEditor {
//!     fn build<E: Event>(&self, props, segment, prefix, screen, wrap: impl Fn(TagEditorEvent) -> E + Copy) -> Node {
//!         let TagEditorProps { palette } = props;
//!         <its root at `segment`, each event `wrap(TagEditorEvent::…)`, each path asked by `prefix` and its own>
//!     }
//!
//!     fn on(&mut self, raised: Raised<TagEditorEvent>) -> Option<TagOut> {
//!         match raised.event() {
//!             TagEditorEvent::Add => PartMethod::call(Self::add, self, (), raised).and_then(PartResult::into_output),
//!             …
//!         }
//!     }
//! }
//! ```
//!
//! A part that hands nothing up has `()` for its output, and its methods and closures return `()`: what they return
//! is not read, so a value one returns by mistake is rustc's error rather than dropped.

use super::Declared;
use crate::markup::{Emitter, Owner, Scope};
use crate::spans;
use crate::view::check::{Variant, closures};
use crate::view::emit::{Output, Taker, arm, definitions};
use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::Visibility;

/// The expansion of `declared`, its props in `scope`, whose events call `variants`.
pub fn part(declared: &Declared, scope: &Scope, variants: &[Variant]) -> TokenStream {
    let Declared { visibility, part, props, output, root } = declared;
    let visibility = match visibility {
        Visibility::Inherited => quote!(pub),
        written => quote!(#written),
    };
    let events = format_ident!("{part}Event", span = part.span());
    let carried = format_ident!("{part}Props", span = part.span());
    let definitions = definitions(part, variants);
    let (output, handed) =
        output.as_ref().map_or_else(|| (quote!(()), Output::Nothing), |output| (quote!(#output), Output::Handed));
    let arms = variants.iter().map(|variant| arm(&events, variant, Taker::Part(handed)));
    let closures = closures(variants);
    let [given, segment, prefix, screen, wrap] =
        ["props", "segment", "prefix", "screen", "wrap"].map(|name| format_ident!("{name}", span = spans::hidden()));
    let emitter = Emitter::new(Owner::Part {
        events: &events,
        closures: &closures,
        wrap: &wrap,
        screen: &screen,
        prefix: &prefix,
    });
    let tree = emitter.part(root, scope, &segment);
    let names: Vec<_> = props.iter().map(|prop| &prop.name).collect();
    let fields = props.iter().map(|prop| {
        let name = &prop.name;
        let kind = &prop.kind;
        quote!(pub #name: #kind)
    });
    let documented_events = format!(
        "The events of `{part}`'s markup, one for each method they call, each part it places, and each closure they run."
    );
    let documented_props = format!("What `{part}`'s holder hands it at each build, one field for each of its props.");

    quote! {
        #[doc = #documented_events]
        #[derive(Debug, Clone, Copy, PartialEq)]
        #[allow(clippy::derive_partial_eq_without_eq, clippy::enum_variant_names)]
        #visibility enum #events {
            #(#definitions,)*
        }

        #[doc = #documented_props]
        #visibility struct #carried {
            #(#fields,)*
        }

        impl ::aethereal_ui::Part for #part {
            type Props = #carried;
            type Event = #events;
            type Output = #output;

            #[allow(
                unused_variables,
                clippy::clone_on_copy,
                clippy::redundant_clone,
                clippy::vec_init_then_push,
                clippy::needless_pass_by_value
            )]
            fn build<E: ::aethereal_ui::Event>(
                &self,
                #given: #carried,
                #segment: ::aethereal_ui::Segment,
                #prefix: &[::aethereal_ui::Segment],
                #screen: &::aethereal_ui::Screen,
                #wrap: impl Fn(#events) -> E + Copy,
            ) -> ::aethereal_ui::Node {
                let #carried { #(#names,)* } = #given;
                #tree
            }

            fn on(&mut self, raised: ::aethereal_ui::Raised<#events>) -> ::core::option::Option<#output> {
                match ::aethereal_ui::Raised::event(&raised) {
                    #(#arms)*
                }
            }
        }
    }
}
