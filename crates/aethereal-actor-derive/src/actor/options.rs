//! What `#[actor(…)]` takes: where the actor stands, its key, the types it depends on and spawns, the library whose
//! handlers it takes in, and the feature it runs with (ADR-0059).

use core::mem;
use proc_macro2::TokenStream;
use quote::quote;
use syn::meta::{self, ParseNestedMeta};
use syn::parse::Parser;
use syn::punctuated::Punctuated;
use syn::token::Paren;
use syn::{LitStr, Path, Token, Type, parenthesized, parse_quote};

/// The options of an actor block, each its default when left out.
pub struct Options {
    /// Its key: `()` for a singleton.
    pub key: Type,
    /// The type it stands beneath: `Top` for a root.
    pub parent: Type,
    /// The types it reaches by typed path.
    pub depends: Vec<Type>,
    /// The types it spawns.
    pub spawns: Vec<Type>,
    /// Whose handlers it takes in beside its own.
    pub library: Library,
    /// The builds that run it.
    pub run: Run,
}

/// The builds that run an actor, beside those that only address it.
pub enum Run {
    /// Every build: the actor's type is its addressable marker and its runnable actor alike.
    Always,
    /// Only a build with this feature, `run(with = "…")`: every other build has its addressable marker alone, its
    /// place, its key, and what it takes, so it is sent to, asked, and depended on, but never spawned (ADR-0059).
    With(LitStr),
}

impl Run {
    /// The attribute that keeps an item to the builds that run the actor: none when every build does.
    pub fn gate(&self) -> TokenStream {
        match self {
            Self::Always => TokenStream::new(),
            Self::With(feature) => quote!(#[cfg(feature = #feature)]),
        }
    }
}

/// Whose handlers an actor takes in beside its own.
pub enum Library {
    /// Only its own.
    Own,
    /// The library module at this path, whose `handles!` and `depends!` merge its lists with the actor's.
    With(Path),
}

/// One option as it is written.
enum Written {
    Key(Type),
    Parent(Type),
    Depends(Vec<Type>),
    Spawns(Vec<Type>),
    With(Path),
    Run(LitStr),
}

impl Written {
    /// The option `meta` names, read.
    fn read(meta: &ParseNestedMeta<'_>) -> syn::Result<Self> {
        if meta.path.is_ident("key") {
            return Ok(Self::Key(meta.value()?.parse()?));
        }
        if meta.path.is_ident("parent") {
            return Ok(Self::Parent(meta.value()?.parse()?));
        }
        if meta.path.is_ident("depends") {
            return Ok(Self::Depends(types(meta)?));
        }
        if meta.path.is_ident("spawns") {
            return Ok(Self::Spawns(types(meta)?));
        }
        if meta.path.is_ident("with") {
            return Ok(Self::With(library(meta)?));
        }
        if meta.path.is_ident("run") {
            return Ok(Self::Run(feature(meta)?));
        }

        Err(meta.error(
            "`#[actor]` takes `key = K`, `parent = P`, `depends(…)`, `spawns(…)`, `with(…)`, and `run(with = \"…\")`",
        ))
    }

    /// Whether it is the same option as `other`, whatever each holds.
    fn same_option(&self, other: &Self) -> bool {
        mem::discriminant(self) == mem::discriminant(other)
    }
}

impl Options {
    /// The options `attribute` writes, refusing one written twice or one it does not know.
    pub fn parse(attribute: TokenStream) -> syn::Result<Self> {
        let mut written: Vec<Written> = Vec::new();
        meta::parser(|meta| {
            let option = Written::read(&meta)?;
            if written.iter().any(|earlier| earlier.same_option(&option)) {
                return Err(meta.error("an option of `#[actor]` is written once"));
            }
            written.push(option);

            Ok(())
        })
        .parse2(attribute)?;

        let mut options = Self {
            key: parse_quote!(()),
            parent: parse_quote!(::aethereal_actor::Top),
            depends: Vec::new(),
            spawns: Vec::new(),
            library: Library::Own,
            run: Run::Always,
        };
        for option in written {
            match option {
                Written::Key(key) => options.key = key,
                Written::Parent(parent) => options.parent = parent,
                Written::Depends(depends) => options.depends = depends,
                Written::Spawns(spawns) => options.spawns = spawns,
                Written::With(library) => options.library = Library::With(library),
                Written::Run(feature) => options.run = Run::With(feature),
            }
        }

        Ok(options)
    }
}

/// The types in the parentheses after `meta`'s name.
fn types(meta: &ParseNestedMeta<'_>) -> syn::Result<Vec<Type>> {
    let content;
    parenthesized!(content in meta.input);
    let types = Punctuated::<Type, Token![,]>::parse_terminated(&content)?;

    Ok(types.into_iter().collect())
}

/// The one library module in the parentheses after `with`.
fn library(meta: &ParseNestedMeta<'_>) -> syn::Result<Path> {
    let content;
    parenthesized!(content in meta.input);
    let paths = Punctuated::<Path, Token![,]>::parse_terminated(&content)?;
    let mut paths = paths.into_iter();
    let Some(library) = paths.next() else {
        return Err(meta.error("`with(…)` names the library module whose handlers the actor takes in"));
    };
    if let Some(second) = paths.next() {
        return Err(syn::Error::new_spanned(second, "an actor takes in one library's handlers, `with(library)`"));
    }

    Ok(library)
}

/// The one feature in `run(with = "…")`, the builds that run the actor: written out, as which builds only address an
/// actor is the crate's to choose, never a default.
fn feature(meta: &ParseNestedMeta<'_>) -> syn::Result<LitStr> {
    let message = "`run(with = \"…\")` names the feature whose builds run the actor, as every other build only \
                   addresses it";
    if !meta.input.peek(Paren) {
        return Err(meta.error(message));
    }
    let mut found: Option<LitStr> = None;
    meta.parse_nested_meta(|inner| {
        if !inner.path.is_ident("with") {
            return Err(inner.error(message));
        }
        if found.is_some() {
            return Err(inner.error("`run` names one feature, `run(with = \"…\")`"));
        }
        found = Some(inner.value()?.parse()?);

        Ok(())
    })?;

    found.ok_or_else(|| meta.error(message))
}
