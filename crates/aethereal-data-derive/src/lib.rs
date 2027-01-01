//! The derives of `aethereal-data`: `Plain`, `Bound`, and `Key` (ADR-0004), and a kind named on the first two (ADR-0006);
//! `Bootstrap`, which the substrate re-exports, for an actor whose config is its settings (ADR-0029); and `Portability`
//! and `Upgrades`, which the actor crate re-exports, for a state read by field name into its next version's form and
//! taken over on live upgrade (ADR-0054). It also writes `text!` and `fixed!`, a `Str` and a `FixedStr` from a string
//! literal alone (ADR-0062).

use proc_macro::TokenStream;
use syn::{DeriveInput, parse_macro_input};

mod attribute;
mod bootstrap;
mod key;
mod lifetimes;
mod literal;
mod migrate;
mod plain;
mod portability;
mod upgrades;

/// Derives `Schema`, the codec, and `Plain` from one field list (ADR-0004).
///
/// A struct becomes a `Struct` shape with its fields in declared order;
/// an enum becomes an `Enum` shape with a selector before each variant's
/// fields. The codec is written over every boundary and bounded by each
/// field's type. Every field must be `Plain`. `#[kind("…")]` or
/// `#[kind(name = "…")]` on the type also writes `Kind` (ADR-0006), and
/// `#[settings]` on a struct writes `Settings`, a handle for each named
/// field, and the flags `#[flag]` suggests (ADR-0028). `#[flag]` on a field
/// of any other struct writes `Flagged`, the command line a tool's input is
/// typed with, where `#[flag(position)]` also fills a field by the next
/// bare word (ADR-0053).
#[proc_macro_derive(Plain, attributes(plain, kind, settings, flag))]
pub fn derive_plain(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match plain::expand(&input, plain::Derive::Plain) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Derives `Schema` and the codec from one field list, for a type that holds a bound value (ADR-0004).
///
/// It writes the codec `Plain` writes, over every boundary and bounded by each
/// field's type, so the type crosses exactly the boundaries all its fields
/// cross. It does not state `Plain`. `#[kind("…")]` or `#[kind(name = "…")]`
/// on the type also writes `Kind` (ADR-0006), and `#[settings]` writes
/// `Settings` as it does on `Plain` (ADR-0028).
#[proc_macro_derive(Bound, attributes(plain, kind, settings, flag))]
pub fn derive_bound(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match plain::expand(&input, plain::Derive::Bound) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Names a type as a kind, written above its derive, and with `erase(without = "…")` writes it erased in the builds
/// without the feature (ADR-0006).
///
/// `#[aethereal_data::kind("…")]` or `#[aethereal_data::kind(name = "…")]`, by its path, above `#[derive(Plain)]` or
/// `#[derive(Bound)]`, writes the `Kind` the derive's own `#[kind(…)]` would; imported, its name would be ambiguous
/// with that helper. With `erase(without = "<feature>")` beside it, the type is written twice: as it is, in the builds
/// with the feature, and with each `Handle<R>` and `Given<R>` it holds wrapping `aethereal_actor::Erased`, and each
/// `Held<A>` and `ActorRef<T>` wrapping `()`, in the builds without, so a build without the feature need not have the
/// resources and actors it names. Those four are laid out alike whatever they wrap, so the kind's id is one in every
/// build. `#[kind(erase(without = "<feature>"))]` erases a type that is no kind of its own but is held by one.
#[proc_macro_attribute]
pub fn kind(attribute: TokenStream, item: TokenStream) -> TokenStream {
    attribute::expand(attribute.into(), item.into()).unwrap_or_else(syn::Error::into_compile_error).into()
}

/// Derives `Key` for a struct with exactly one field (ADR-0004).
///
/// The comparison impls delegate to the single field, so the struct orders
/// like its field does.
#[proc_macro_derive(Key)]
pub fn derive_key(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match key::expand(&input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Derives `Bootstrap<H>` for every host `H`, for an actor whose config is its settings (ADR-0029).
///
/// The actor's config is plain data with `#[settings]`, read from the section its kind name's last segment names
/// (`aether.example.scene` reads `scene`); a program lists it with `.root` when the config has a `Default`, and with
/// `.root_with` otherwise. It needs nothing, provides nothing, and begins as a singleton
/// from its settings. Use it through `aethereal_substrate::Bootstrap`, which re-exports it beside the trait.
#[proc_macro_derive(Bootstrap, attributes(kind))]
pub fn derive_bootstrap(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match bootstrap::expand(&input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Derives `Portability` for a state, or a struct or an enum inside one: its portable form, a type named `Portable` and
/// the type's name, of its fields under the same names and visibilities, each read by field name, a field marked
/// `#[portable]` into its own type's portable form (ADR-0054).
///
/// Use it through `aethereal_actor::Portability`, which re-exports it beside the trait.
#[proc_macro_derive(Portability, attributes(portable))]
pub fn derive_portability(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match portability::expand(&input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Derives `Upgrades` for an actor struct that also derives `Portability` (ADR-0054).
///
/// Container `#[upgrade(…)]` supports `now` (the default), `when = <path>` for custom readiness, and
/// `after = <path>` for a post-construction hook returning `()` or `Result<(), TakeOverError>`. Field `#[upgrade(…)]`
/// supports `required`, `default = <expr>`, `reset`, `reset = <expr>`, and `map = <expr>`; unmarked fields fall back
/// to `Default::default()` when absent or mismatched.
///
/// Use it through `aethereal_actor::Upgrades`, which re-exports it beside the trait.
#[proc_macro_derive(Upgrades, attributes(upgrade))]
pub fn derive_upgrades(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match upgrades::expand(&input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Writes `aethereal_data::text!`: called as `__text!($crate; "literal", arguments…)`, never by name.
#[doc(hidden)]
#[proc_macro]
pub fn __text(input: TokenStream) -> TokenStream {
    literal::text(input.into()).unwrap_or_else(syn::Error::into_compile_error).into()
}

/// Writes `aethereal_data::fixed!`: called as `__fixed!($crate; "literal")`, never by name.
#[doc(hidden)]
#[proc_macro]
pub fn __fixed(input: TokenStream) -> TokenStream {
    literal::fixed(input.into()).unwrap_or_else(syn::Error::into_compile_error).into()
}

/// Derives `Migrate<B>` for a struct or enum so values written under another layout of its kind project field-by-field
/// by name through `NamedSchema` and `NamedFields` (ADR-0054, ADR-0063).
#[proc_macro_derive(Migrate, attributes(migrate))]
pub fn derive_migrate(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match migrate::expand(&input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}
