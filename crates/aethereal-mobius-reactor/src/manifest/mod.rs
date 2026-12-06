//! A bundle's manifest: what each view or reactor in a compiled `.wasm` declares, read from its `mobius.views` or
//! `mobius.reactors` section without compiling or instantiating it (ADR-0065, §5).

use crate::verify::is_reserved_event;
use crate::{
    ConfigForm, Emission, EmissionSet, Reactor, ReactorName, Subscription, SubscriptionSet, View, ViewName, ViewSet,
};
use aethereal_data::{Budget, DecodeError, IntoKinds, Plain, from_bytes};
use aethereal_mobius_journal::KindSchema;
use aethereal_mobius_journal::framing::BYTES_PER_WRITTEN;
use aethereal_mobius_program::{WasmError, read_wasm_section};
use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;

/// The name of the custom section a view bundle's manifest is written in.
pub const VIEW_SECTION_NAME: &str = "mobius.views";

/// The name of the custom section a reactor bundle's manifest is written in.
pub const REACTOR_SECTION_NAME: &str = "mobius.reactors";

/// What a view bundle declares: each view it holds (ADR-0065).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct ViewBundleManifest {
    /// Its views, in the order its `views!` lists them.
    pub views: Vec<ViewManifest>,
}

impl ViewBundleManifest {
    /// The view named `name`.
    #[must_use]
    pub fn view(&self, name: &ViewName) -> Option<&ViewManifest> {
        self.views.iter().find(|view| view.name == *name)
    }
}

/// What one view declares: its name, what it projects, what it subscribes to, and the kinds it is asked and answers
/// with, described so a reader compiled without them reads them (ADR-0065).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct ViewManifest {
    /// Its name in its bundle.
    pub name: ViewName,
    /// What it projects.
    pub doc: String,
    /// The event kinds and produced artifact kinds it folds.
    pub subscribes: Vec<Subscription>,
    /// The kind it is asked.
    pub query: KindSchema,
    /// The kind it answers with.
    pub answer: KindSchema,
}

impl ViewManifest {
    /// What `V` declares.
    #[must_use]
    pub fn of<V: View>() -> Self {
        Self {
            name: V::NAME,
            doc: String::from(V::DOC),
            subscribes: dedup(V::Subscribes::SUBSCRIPTIONS),
            query: KindSchema::of::<V::Query>(),
            answer: KindSchema::of::<V::Answer>(),
        }
    }
}

/// What a reactor bundle declares: each reactor it holds (ADR-0065).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct ReactorBundleManifest {
    /// Its reactors, in the order its `reactors!` lists them.
    pub reactors: Vec<ReactorManifest>,
}

impl ReactorBundleManifest {
    /// The reactor named `name`.
    #[must_use]
    pub fn reactor(&self, name: &ReactorName) -> Option<&ReactorManifest> {
        self.reactors.iter().find(|reactor| reactor.name == *name)
    }
}

/// What one reactor declares: its name, what it does, what it subscribes to, the views it queries, what it may emit,
/// and the kind of its static deployment config artifact if any (ADR-0065).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct ReactorManifest {
    /// Its name in its bundle.
    pub name: ReactorName,
    /// What it does.
    pub doc: String,
    /// The event kinds and produced artifact kinds it reacts to.
    pub subscribes: Vec<Subscription>,
    /// The views it queries.
    pub reads: Vec<ViewName>,
    /// The events, program requests, or head moves it may emit.
    pub emits: Vec<Emission>,
    /// The static config artifact kind it expects on `ReactorRef::config`, if any.
    pub config: Option<KindSchema>,
}

impl ReactorManifest {
    /// What `R` declares.
    #[must_use]
    pub fn of<R: Reactor>() -> Self {
        Self {
            name: R::NAME,
            doc: String::from(R::DOC),
            subscribes: dedup(R::Subscribes::SUBSCRIPTIONS),
            reads: dedup(R::Reads::VIEWS),
            emits: dedup(R::Emits::EMISSIONS),
            config: <<R::Config as IntoKinds>::Kinds as ConfigForm>::schema(),
        }
    }
}

/// Deduplicates `items` preserving declaration order.
fn dedup<T: Copy + PartialEq>(items: &[T]) -> Vec<T> {
    let mut out = Vec::with_capacity(items.len());
    for &item in items {
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

/// The manifest the `.wasm` bytes `wasm` declare in their `mobius.views` section: refused when the bytes are not a
/// module, the section is missing or does not read, a kind's description does not describe the kind it names, or two
/// views share a name (ADR-0065).
///
/// # Errors
///
/// The first of those the bytes break.
pub fn read_view_manifest(wasm: &[u8]) -> Result<ViewBundleManifest, ManifestError> {
    let manifest = section::<ViewBundleManifest>(wasm, VIEW_SECTION_NAME)?;
    let misstated = manifest.views.iter().find(|view| {
        let query_consistent = view.query.is_consistent();
        let answer_consistent = view.answer.is_consistent();

        !(query_consistent && answer_consistent)
    });
    if let Some(view) = misstated {
        return Err(ManifestError::Misstated { view: view.name });
    }

    let mut named = BTreeSet::new();
    let repeated = manifest.views.iter().find(|view| !named.insert(view.name));
    if let Some(view) = repeated {
        return Err(ManifestError::RepeatedView { view: view.name });
    }

    Ok(manifest)
}

/// The manifest the `.wasm` bytes `wasm` declare in their `mobius.reactors` section: refused when the bytes are not
/// a module, the section is missing or does not read, a reactor's config schema is inconsistent or it declares a
/// host-reserved event emission, or two reactors share a name (ADR-0065).
///
/// # Errors
///
/// The first of those the bytes break.
pub fn read_reactor_manifest(wasm: &[u8]) -> Result<ReactorBundleManifest, ManifestError> {
    let manifest = section::<ReactorBundleManifest>(wasm, REACTOR_SECTION_NAME)?;
    let misstated = manifest.reactors.iter().find(|reactor| {
        let config_consistent = reactor.config.as_ref().is_none_or(KindSchema::is_consistent);
        let emits_reserved =
            reactor.emits.iter().any(|emission| matches!(*emission, Emission::Event(key) if is_reserved_event(key)));

        !config_consistent || emits_reserved
    });
    if let Some(reactor) = misstated {
        return Err(ManifestError::MisstatedReactor { reactor: reactor.name });
    }

    let mut named = BTreeSet::new();
    let repeated = manifest.reactors.iter().find(|reactor| !named.insert(reactor.name));
    if let Some(reactor) = repeated {
        return Err(ManifestError::RepeatedReactor { reactor: reactor.name });
    }

    Ok(manifest)
}

/// The `T` the custom section `name` of the module `wasm` holds.
fn section<T: Plain>(wasm: &[u8], name: &'static str) -> Result<T, ManifestError> {
    let section = read_wasm_section(wasm, name)?.ok_or(ManifestError::Missing { section: name })?;

    from_bytes::<T>(section, &mut Budget::new(section.len().saturating_mul(BYTES_PER_WRITTEN)))
        .map_err(|error| ManifestError::Undecodable { section: name, error })
}

/// Why a bundle's manifest is not read (ADR-0065).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestError {
    /// The bytes are not a module, or its sections do not read.
    Wasm(WasmError),
    /// The module has no section of the name.
    Missing {
        /// The section's name.
        section: &'static str,
    },
    /// The section does not read as a manifest.
    Undecodable {
        /// The section's name.
        section: &'static str,
        /// Why it does not read.
        error: DecodeError,
    },
    /// A view's query or answer description does not describe the kind it names.
    Misstated {
        /// The view.
        view: ViewName,
    },
    /// A reactor's config schema does not describe the kind it names, or it declares a host-reserved emission.
    MisstatedReactor {
        /// The reactor.
        reactor: ReactorName,
    },
    /// Two views share a name.
    RepeatedView {
        /// The name.
        view: ViewName,
    },
    /// Two reactors share a name.
    RepeatedReactor {
        /// The name.
        reactor: ReactorName,
    },
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Wasm(error) => error.fmt(f),
            Self::Missing { section } => write!(f, "the module has no `{section}` section"),
            Self::Undecodable { section, error } => write!(f, "the `{section}` section does not read: {error}"),
            Self::Misstated { view } => write!(f, "view {view} describes a kind it is asked or answers as another"),
            Self::MisstatedReactor { reactor } => {
                write!(f, "reactor {reactor} declares an inconsistent config schema or a host-reserved emission")
            }
            Self::RepeatedView { view } => write!(f, "two views are named {view}"),
            Self::RepeatedReactor { reactor } => write!(f, "two reactors are named {reactor}"),
        }
    }
}

impl Error for ManifestError {}

impl From<WasmError> for ManifestError {
    fn from(error: WasmError) -> Self {
        Self::Wasm(error)
    }
}

#[cfg(test)]
mod tests;
