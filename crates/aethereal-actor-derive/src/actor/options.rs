//! What `#[actor(…)]` takes: where the actor stands, its key, the types it depends on and spawns, the library whose
//! handlers it takes in, and the feature it runs with (ADR-0059).

use core::mem;
use proc_macro2::{Span, TokenStream};
use quote::quote;
use syn::meta::{self, ParseNestedMeta};
use syn::parse::{Parse, ParseStream, Parser};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::token::Paren;
use syn::{LitInt, LitStr, Path, Token, Type, parenthesized, parse_quote};

/// One entry in `depends(…)`: either a concrete actor type (`StageBus`) or a target narrowed to a protocol
/// (`StageBus as StageGuest`) (ADR-0022, ADR-0059).
pub enum DepEntry {
    /// A concrete actor type, freezing its full public handler surface.
    Concrete(Type),
    /// A target actor type narrowed to a protocol, freezing only that protocol's reliances.
    Protocol { target: Type, protocol: Box<Type> },
}

impl Parse for DepEntry {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let target: Type = input.parse()?;
        if input.peek(Token![as]) {
            let _: Token![as] = input.parse()?;
            let protocol: Type = input.parse()?;
            Ok(Self::Protocol { target, protocol: Box::new(protocol) })
        } else {
            Ok(Self::Concrete(target))
        }
    }
}

/// The options of an actor block, each its default when left out.
pub struct Options {
    /// Its key: `()` for a singleton.
    pub key: Type,
    /// The type it stands beneath: `Top` for a root.
    pub parent: Type,
    /// The types (or narrowed `Target as Protocol` pairs) it reaches by typed path.
    pub depends: Vec<DepEntry>,
    /// The types it spawns.
    pub spawns: Vec<Type>,
    /// Library modules whose handlers and dependencies it takes in beside its own.
    pub libraries: Vec<Path>,
    /// The builds that run it.
    pub run: Run,
    /// Where its turns run: inside the steps, or apart from them (ADR-0072).
    pub color: Color,
    /// Whether each life of this actor stands at a generation path behind a parent-owned logical binding (ADR-0076).
    pub replaceable: bool,
}

/// Where an actor's turns run (ADR-0072).
pub enum Color {
    /// Inside the steps: a sync actor, the default.
    Sync,
    /// Apart from the steps, `#[actor(blocking)]`, each turn ended past `deadline_nanos` when `deadline_millis = …`
    /// sets one.
    Blocking { deadline_nanos: Option<u64> },
}

impl Color {
    /// The type of its turns' color.
    pub fn mode(&self) -> TokenStream {
        match self {
            Self::Sync => quote!(::aethereal_actor::SyncTurn),
            Self::Blocking { .. } => quote!(::aethereal_actor::Blocking),
        }
    }

    /// The actor's deadline, as `DEADLINE_NANOS` is written: none for a sync actor, or a blocking one that sets none.
    pub fn deadline(&self) -> TokenStream {
        match self {
            Self::Blocking { deadline_nanos: Some(nanos) } => quote!(::core::option::Option::Some(#nanos)),
            Self::Sync | Self::Blocking { deadline_nanos: None } => quote!(::core::option::Option::None),
        }
    }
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

/// One option as it is written.
enum Written {
    Key(Type),
    Parent(Type),
    Depends(Vec<DepEntry>),
    Spawns(Vec<Type>),
    With(Vec<Path>),
    Run(LitStr),
    Blocking,
    Deadline(LitInt),
    Replaceable(Span),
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
            return Ok(Self::Depends(dep_entries(meta)?));
        }
        if meta.path.is_ident("spawns") {
            return Ok(Self::Spawns(types(meta)?));
        }
        if meta.path.is_ident("with") {
            return Ok(Self::With(libraries(meta)?));
        }
        if meta.path.is_ident("run") {
            return Ok(Self::Run(feature(meta)?));
        }
        if meta.path.is_ident("blocking") {
            return Ok(Self::Blocking);
        }
        if meta.path.is_ident("deadline_millis") {
            return Ok(Self::Deadline(meta.value()?.parse()?));
        }
        if meta.path.is_ident("replaceable") {
            return Ok(Self::Replaceable(meta.path.span()));
        }

        Err(meta.error(
            "`#[actor]` takes `key = K`, `parent = P`, `depends(…)`, `spawns(…)`, `with(…)`, `run(with = \"…\")`, \
             `blocking`, `deadline_millis = N`, and `replaceable`",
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
            libraries: Vec::new(),
            run: Run::Always,
            color: Color::Sync,
            replaceable: false,
        };
        let mut is_blocking = false;
        let mut deadline = None;
        let mut spawns = None;
        let mut has_parent = false;
        let mut replaceable_span = None;
        for option in written {
            match option {
                Written::Key(key) => options.key = key,
                Written::Parent(parent) => {
                    has_parent = true;
                    options.parent = parent;
                }
                Written::Depends(depends) => options.depends = depends,
                Written::Spawns(listed) => {
                    spawns = listed.first().cloned();
                    options.spawns = listed;
                }
                Written::With(libraries) => options.libraries = libraries,
                Written::Run(feature) => options.run = Run::With(feature),
                Written::Blocking => is_blocking = true,
                Written::Deadline(millis) => deadline = Some(millis),
                Written::Replaceable(span) => {
                    options.replaceable = true;
                    replaceable_span = Some(span);
                }
            }
        }
        if let Some(span) = replaceable_span {
            let is_top = !has_parent || is_top_type(&options.parent);
            if is_top {
                let message = "`replaceable` requires a non-`Top` parent (`#[actor(parent = P, replaceable)]`): a root                                has no parent actor to own its binding (ADR-0076)";
                return Err(syn::Error::new(span, message));
            }
        }
        options.color = color(is_blocking, deadline.as_ref(), spawns.as_ref())?;

        Ok(options)
    }
}

/// Where an actor's turns run, as `blocking` and `deadline_millis` say, refusing what a blocking actor cannot do: a
/// spawn, `spawned`, which reads the live table beside the steps, and a deadline on a sync actor, whose turns the steps
/// time (ADR-0072).
fn color(is_blocking: bool, deadline: Option<&LitInt>, spawned: Option<&Type>) -> syn::Result<Color> {
    if !is_blocking {
        if let Some(deadline) = deadline {
            let message = "`deadline_millis` is a blocking actor's, `#[actor(blocking, deadline_millis = …)]`: a sync \
                           actor's turns are timed by the steps they run in";
            return Err(syn::Error::new_spanned(deadline, message));
        }
        return Ok(Color::Sync);
    }

    if let Some(spawned) = spawned {
        let message = "a blocking actor spawns nothing: its turns run apart from the steps, on a snapshot of the table, \
                       so a sync actor spawns what it needs";
        return Err(syn::Error::new_spanned(spawned, message));
    }
    let deadline_nanos = match deadline {
        None => None,
        Some(millis) => Some(nanos(millis)?),
    };

    Ok(Color::Blocking { deadline_nanos })
}

/// The nanoseconds `millis` milliseconds are, refusing a count that is not a whole number of milliseconds, is nought,
/// or whose nanoseconds a `u64` does not hold.
fn nanos(millis: &LitInt) -> syn::Result<u64> {
    let count: u64 = millis.base10_parse()?;
    let too_long = || syn::Error::new_spanned(millis, "a deadline's nanoseconds are held in a `u64`");
    if count == 0 {
        return Err(syn::Error::new_spanned(millis, "a deadline gives a turn some time: at least one millisecond"));
    }

    count.checked_mul(1_000_000).ok_or_else(too_long)
}

/// The dependency entries in the parentheses after `depends`.
fn dep_entries(meta: &ParseNestedMeta<'_>) -> syn::Result<Vec<DepEntry>> {
    let content;
    parenthesized!(content in meta.input);
    let entries = Punctuated::<DepEntry, Token![,]>::parse_terminated(&content)?;

    Ok(entries.into_iter().collect())
}

/// The types in the parentheses after `meta`'s name.
fn types(meta: &ParseNestedMeta<'_>) -> syn::Result<Vec<Type>> {
    let content;
    parenthesized!(content in meta.input);
    let types = Punctuated::<Type, Token![,]>::parse_terminated(&content)?;

    Ok(types.into_iter().collect())
}

/// One or more library modules in the parentheses after `with`.
fn libraries(meta: &ParseNestedMeta<'_>) -> syn::Result<Vec<Path>> {
    let content;
    parenthesized!(content in meta.input);
    let paths: Vec<Path> = Punctuated::<Path, Token![,]>::parse_terminated(&content)?.into_iter().collect();
    if paths.is_empty() {
        return Err(meta.error("`with(…)` names one or more library modules whose handlers the actor takes in"));
    }

    Ok(paths)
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

/// Whether `ty` is syntactically `Top` (bare or path-qualified).
fn is_top_type(ty: &Type) -> bool {
    let Type::Path(path) = ty else {
        return false;
    };

    path.qself.is_none() && path.path.segments.last().is_some_and(|segment| segment.ident == "Top")
}
