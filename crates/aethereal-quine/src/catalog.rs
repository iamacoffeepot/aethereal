//! Generated kind, actor, and protocol catalog for Quine (ADR-0066).
//!
//! Populated directly from compiled Rust metadata (`KindDescription::of::<K>()`, `ActorDescription::of::<A>()`,
//! `ProtocolDescription::of::<P>()`) with zero hand-maintained mirrors:
//!
//! - Indexes every kind by `KindId`, `KindName`, full Rust `type_name`, and `(crate_name, short_name)`.
//! - Resolves `use crate_name::TypeName` (and qualified module paths) directly against registered `type_name`s without
//!   snake-case guessing, explicitly rejecting ambiguous duplicate short names within a crate.
//! - Registering one actor via [`KindCatalog::register_actor`] transitively pulls in its actor state, `Config`, and
//!   every message, answer, stage, and context kind its handlers touch.
//! - [`KindCatalog::validate`] verifies completeness so no registered declaration references an unknown 64-bit
//!   `KindId`.

use aethereal_actor::{ActorDescription, ChildOf, Declared, Handler, HandlerKinds, Protocol, ProtocolDescription};
use aethereal_data::{Kind, KindDescription, KindId, KindName, RustType, SchemaNodes, TypeName};
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;

/// A kind registered in [`KindCatalog`], pairing wire schema with exact Rust type metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogKind {
    /// Wire kind name (e.g. `aether.files.read_file`).
    pub name: KindName,
    /// Deterministic 64-bit wire id.
    pub id: KindId,
    /// Flattened wire schema nodes (`SchemaNodes`).
    pub schema: SchemaNodes,
    /// Exact Rust type name (`core::any::type_name::<K>()`).
    pub type_name: TypeName,
    /// Rust-level type metadata outside the `KindId` wire hash.
    pub rust_type: RustType,
}

impl CatalogKind {
    /// Builds a [`CatalogKind`] from a [`KindDescription`].
    #[must_use]
    pub fn from_description(desc: &KindDescription) -> Self {
        Self {
            name: desc.name.clone(),
            id: desc.id,
            schema: SchemaNodes::of(desc.shape),
            type_name: desc.type_name,
            rust_type: *desc.rust_type,
        }
    }
}

/// One handler entry recorded on a [`CatalogActor`] or [`CatalogProtocol`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CatalogHandler {
    /// Handled message, answer, or stage kind id (or `None` for `#[ended]` / fallback).
    pub mail: Option<KindId>,
    /// Reply kind id (for `#[request]`) or context kind id (for `#[answer]`), if any.
    pub answer: Option<KindId>,
}

/// An actor registered in [`KindCatalog`].
#[derive(Debug, Clone)]
pub struct CatalogActor {
    /// Engine declaration (`Declared::of::<A>()`).
    pub declared: &'static Declared,
    /// Actor state kind id.
    pub id: KindId,
    /// Wire actor kind name.
    pub name: KindName,
    /// Exact Rust type name of the actor struct.
    pub type_name: TypeName,
    /// `A::Config` kind id.
    pub config: KindId,
    /// `A::Key` concrete Rust type name.
    pub key: TypeName,
    /// Handler kind/answer pairs in declaration order.
    pub handlers: Vec<CatalogHandler>,
}

/// A protocol registered in [`KindCatalog`].
#[derive(Debug, Clone)]
pub struct CatalogProtocol {
    /// Exact Rust type name of the protocol marker type.
    pub type_name: TypeName,
    /// Message and answer kind pairs carried by this protocol.
    pub handlers: Vec<CatalogHandler>,
}

/// Failure when resolving a Rust `use` path against [`KindCatalog`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveError {
    /// Path had fewer than two segments (must include at least `crate_name::TypeName`).
    InvalidPath { path: String },
    /// No registered kind matched the requested path.
    NotFound { path: String },
    /// Multiple distinct kinds in the same crate share the requested short type name; caller must qualify the module.
    Ambiguous { path: String, candidates: Vec<String> },
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath { path } => write!(f, "invalid Rust use path `{path}`"),
            Self::NotFound { path } => write!(f, "no registered kind matches `{path}`"),
            Self::Ambiguous { path, candidates } => {
                write!(f, "ambiguous Rust use path `{path}`; candidates: {}", candidates.join(", "))
            }
        }
    }
}

impl Error for ResolveError {}

/// Integrity error reported by [`KindCatalog::validate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogError {
    /// A registered actor's config kind id is missing from the catalog.
    MissingConfigKind { actor: KindName, config: KindId },
    /// A handler on a registered actor references a mail/stage/answer/context kind id missing from the catalog.
    MissingHandlerKind { actor: KindName, kind: KindId },
    /// A handler on a registered protocol references a kind id missing from the catalog.
    MissingProtocolKind { protocol: String, kind: KindId },
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingConfigKind { actor, config } => {
                write!(f, "actor `{actor}` references unregistered config kind {config:?}")
            }
            Self::MissingHandlerKind { actor, kind } => {
                write!(f, "actor `{actor}` references unregistered handler kind {kind:?}")
            }
            Self::MissingProtocolKind { protocol, kind } => {
                write!(f, "protocol `{protocol}` references unregistered kind {kind:?}")
            }
        }
    }
}

impl Error for CatalogError {}

/// Registry of host/engine kinds, actors, and protocols available to Quine compilation.
#[derive(Debug, Default, Clone)]
pub struct KindCatalog {
    by_id: BTreeMap<KindId, CatalogKind>,
    by_name: BTreeMap<KindName, KindId>,
    by_full_type: BTreeMap<String, KindId>,
    by_crate_short: BTreeMap<(String, String), BTreeSet<KindId>>,
    actors_by_id: BTreeMap<KindId, CatalogActor>,
    actors_by_type: BTreeMap<String, KindId>,
    protocols_by_type: BTreeMap<String, CatalogProtocol>,
}

impl KindCatalog {
    /// Creates an empty catalog.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a single [`Kind`] `K` from its compile-time [`KindDescription`].
    pub fn register_kind<K: Kind>(&mut self) -> &mut Self {
        self.register_kind_description(&KindDescription::of::<K>());
        self
    }

    /// Registers a [`KindDescription`] directly (used internally for transitive actor/protocol expansion).
    pub fn register_kind_description(&mut self, desc: &KindDescription) -> &mut Self {
        let entry = CatalogKind::from_description(desc);
        let id = entry.id;
        let full_type = normalize_type_name(entry.type_name.as_str());
        if let Some((crate_name, short_name)) = split_crate_and_short(&full_type) {
            self.by_crate_short.entry((crate_name, short_name)).or_default().insert(id);
        }
        self.by_name.insert(entry.name.clone(), id);
        self.by_full_type.insert(full_type, id);
        self.by_id.insert(id, entry);
        self
    }

    /// Registers an actor `A` from `ActorDescription::of::<A>()`, transitively pulling in its actor state, `Config`,
    /// and every message, answer, stage, and context kind its handlers touch.
    pub fn register_actor<A: ChildOf>(&mut self) -> &mut Self {
        let desc = ActorDescription::of::<A>();
        self.register_actor_description(&desc)
    }

    /// Registers an [`ActorDescription`] directly, transitively inserting every kind it references.
    pub fn register_actor_description(&mut self, desc: &ActorDescription) -> &mut Self {
        self.register_kind_description(&desc.actor);
        self.register_kind_description(&desc.config);

        let mut handlers = Vec::with_capacity(desc.handlers.len());
        for handler in desc.handlers {
            self.register_handler_kinds(handler);
            handlers.push(CatalogHandler {
                mail: handler.mail.as_ref().map(|kind| kind.id),
                answer: handler.answer.as_ref().map(|kind| kind.id),
            });
        }

        let actor_id = desc.actor.id;
        let full_type = normalize_type_name(desc.actor.type_name.as_str());
        self.actors_by_type.insert(full_type, actor_id);
        self.actors_by_id.insert(
            actor_id,
            CatalogActor {
                declared: desc.declared,
                id: actor_id,
                name: desc.actor.name.clone(),
                type_name: desc.actor.type_name,
                config: desc.config.id,
                key: desc.key,
                handlers,
            },
        );
        self
    }

    /// Registers a protocol `P` from `ProtocolDescription::of::<P>()`, transitively pulling in every message and
    /// answer kind carried by `P`.
    pub fn register_protocol<P: Protocol>(&mut self) -> &mut Self {
        let desc = ProtocolDescription::of::<P>();
        self.register_protocol_description(&desc)
    }

    /// Registers a [`ProtocolDescription`] directly, transitively inserting every kind it carries.
    pub fn register_protocol_description(&mut self, desc: &ProtocolDescription) -> &mut Self {
        let mut handlers = Vec::with_capacity(desc.handlers.len());
        for handler in desc.handlers {
            self.register_handler_kinds(handler);
            handlers.push(CatalogHandler {
                mail: handler.mail.as_ref().map(|kind| kind.id),
                answer: handler.answer.as_ref().map(|kind| kind.id),
            });
        }
        let full_type = normalize_type_name(desc.type_name.as_str());
        self.protocols_by_type.insert(full_type, CatalogProtocol { type_name: desc.type_name, handlers });
        self
    }

    fn register_handler_kinds(&mut self, handler: &HandlerKinds) {
        if let Some(mail) = &handler.mail {
            self.register_kind_description(mail);
        }
        if let Some(answer) = &handler.answer {
            self.register_kind_description(answer);
        }
    }

    /// Looks up a registered kind by wire [`KindId`].
    #[must_use]
    pub fn get_by_id(&self, id: KindId) -> Option<&CatalogKind> {
        self.by_id.get(&id)
    }

    /// Looks up a registered kind by wire [`KindName`].
    #[must_use]
    pub fn get_by_name(&self, name: &KindName) -> Option<&CatalogKind> {
        let id = self.by_name.get(name)?;
        self.by_id.get(id)
    }

    /// Looks up a registered actor by wire [`KindId`].
    #[must_use]
    pub fn actor_by_id(&self, id: KindId) -> Option<&CatalogActor> {
        self.actors_by_id.get(&id)
    }

    /// Looks up a registered actor by Rust [`TypeName`].
    #[must_use]
    pub fn actor_by_type(&self, type_name: TypeName) -> Option<&CatalogActor> {
        let id = self.actors_by_type.get(&normalize_type_name(type_name.as_str()))?;
        self.actors_by_id.get(id)
    }

    /// Looks up a registered protocol by Rust [`TypeName`].
    #[must_use]
    pub fn protocol_by_type(&self, type_name: TypeName) -> Option<&CatalogProtocol> {
        self.protocols_by_type.get(&normalize_type_name(type_name.as_str()))
    }

    /// Resolves a Rust `use` path (e.g. `&["aethereal_files", "ReadFile"]` or
    /// `&["aethereal_overlay", "ticket", "Paint"]`) against registered kinds' recorded `type_name::<K>()`.
    ///
    /// - First checks for an exact full-path match (`path.join("::")`).
    /// - Otherwise resolves by `(crate_name, short_type_name)`, returning [`ResolveError::Ambiguous`] if multiple
    ///   distinct kinds in that crate share the same short type name.
    ///
    /// # Errors
    ///
    /// Returns [`ResolveError::InvalidPath`], [`ResolveError::NotFound`], or [`ResolveError::Ambiguous`].
    pub fn resolve_use(&self, segments: &[&str]) -> Result<&CatalogKind, ResolveError> {
        let joined = segments.join("::");
        if segments.len() < 2 {
            return Err(ResolveError::InvalidPath { path: joined });
        }

        // 1. Exact full type_name match (always unambiguous).
        if let Some(id) = self.by_full_type.get(&joined)
            && let Some(kind) = self.by_id.get(id)
        {
            return Ok(kind);
        }

        // 2. Suffix-qualified match when the user writes a partial module path inside a crate
        //    (e.g. `my_crate::sub::Type` matching `my_crate::inner::sub::Type`), or `(crate, Type)`.
        let crate_name = segments[0];
        let short_name = segments[segments.len() - 1];
        let Some(ids) = self.by_crate_short.get(&(crate_name.to_owned(), short_name.to_owned())) else {
            return Err(ResolveError::NotFound { path: joined });
        };

        let matching: Vec<&CatalogKind> = if segments.len() == 2 {
            ids.iter().filter_map(|id| self.by_id.get(id)).collect()
        } else {
            let suffix = format!("::{}", segments[1..].join("::"));
            ids.iter()
                .filter_map(|id| self.by_id.get(id))
                .filter(|kind| {
                    let norm = normalize_type_name(kind.type_name.as_str());
                    norm == joined || (norm.starts_with(crate_name) && norm.ends_with(&suffix))
                })
                .collect()
        };

        match matching.as_slice() {
            [] => Err(ResolveError::NotFound { path: joined }),
            [only] => Ok(*only),
            many => {
                let mut candidates: Vec<String> =
                    many.iter().map(|kind| normalize_type_name(kind.type_name.as_str())).collect();
                candidates.sort();
                Err(ResolveError::Ambiguous { path: joined, candidates })
            }
        }
    }

    /// Number of unique kinds registered in this catalog.
    #[must_use]
    pub fn kind_count(&self) -> usize {
        self.by_id.len()
    }

    /// Number of actors registered in this catalog.
    #[must_use]
    pub fn actor_count(&self) -> usize {
        self.actors_by_id.len()
    }

    /// Number of protocols registered in this catalog.
    #[must_use]
    pub fn protocol_count(&self) -> usize {
        self.protocols_by_type.len()
    }

    /// Verifies that every `KindId` referenced by every registered actor's `Declared` handlers and config and every
    /// registered protocol exists in this catalog.
    ///
    /// # Errors
    ///
    /// Returns every missing `KindId` reference found across all registered actors and protocols.
    pub fn validate(&self) -> Result<(), Vec<CatalogError>> {
        let mut errors = Vec::new();

        for actor in self.actors_by_id.values() {
            if !self.by_id.contains_key(&actor.config) {
                errors.push(CatalogError::MissingConfigKind { actor: actor.name.clone(), config: actor.config });
            }
            for handler in actor.declared.handlers() {
                match *handler {
                    Handler::Kind { kind, answer } => {
                        if !self.by_id.contains_key(&kind) {
                            errors.push(CatalogError::MissingHandlerKind { actor: actor.name.clone(), kind });
                        }
                        if let Some(ans) = answer.id()
                            && !self.by_id.contains_key(&ans)
                        {
                            errors.push(CatalogError::MissingHandlerKind { actor: actor.name.clone(), kind: ans });
                        }
                    }
                    Handler::Answer { kind, context } => {
                        if !self.by_id.contains_key(&kind) {
                            errors.push(CatalogError::MissingHandlerKind { actor: actor.name.clone(), kind });
                        }
                        if !self.by_id.contains_key(&context) {
                            errors.push(CatalogError::MissingHandlerKind { actor: actor.name.clone(), kind: context });
                        }
                    }
                    Handler::Stage(kind) => {
                        if !self.by_id.contains_key(&kind) {
                            errors.push(CatalogError::MissingHandlerKind { actor: actor.name.clone(), kind });
                        }
                    }
                    Handler::Ended | Handler::Others => {}
                }
            }
        }

        for protocol in self.protocols_by_type.values() {
            for handler in &protocol.handlers {
                if let Some(kind) = handler.mail
                    && !self.by_id.contains_key(&kind)
                {
                    errors.push(CatalogError::MissingProtocolKind {
                        protocol: protocol.type_name.as_str().to_owned(),
                        kind,
                    });
                }
                if let Some(kind) = handler.answer
                    && !self.by_id.contains_key(&kind)
                {
                    errors.push(CatalogError::MissingProtocolKind {
                        protocol: protocol.type_name.as_str().to_owned(),
                        kind,
                    });
                }
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

/// Strips generic arguments (if any) from a `core::any::type_name::<T>()` string for crate/path indexing.
fn normalize_type_name(raw: &str) -> String {
    raw.split('<').next().unwrap_or(raw).trim().to_owned()
}

/// Splits a normalized Rust path `"crate_name::mod::Type"` into `("crate_name", "Type")`.
fn split_crate_and_short(normalized: &str) -> Option<(String, String)> {
    let (first, _) = normalized.split_once("::")?;
    let (_, last) = normalized.rsplit_once("::")?;
    if first.is_empty() || last.is_empty() {
        return None;
    }
    Some((first.to_owned(), last.to_owned()))
}
