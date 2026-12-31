//! Listing what the store holds (ADR-0039, ADR-0037).

use aethereal_data::Digest;

use crate::StoreName;
use aethereal_data::Plain;

/// The most entries [`ListStored`] answers when no `limit` is given.
pub const DEFAULT_LIST_LIMIT: u32 = 20;

/// Which entries of the store [`ListStored`] lists.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.store.stored_shown")]
pub enum StoredShown {
    /// Entries a name points at, that are pinned, or that an engine holds (the default).
    #[default]
    Kept,
    /// Every entry in the store, including unnamed, unpinned, unheld ones waiting to be pruned.
    All,
}

/// List entries in the store: asked of [`Store`](crate::Store), and answered [`Stored`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.store.list_stored")]
pub struct ListStored {
    /// The most entries answered, newest first: none for 20.
    #[flag(short = 'n')]
    pub limit: Option<u32>,
    /// `kept` for entries that are named, pinned, or held; `all` for every entry in the store: none for `kept`.
    #[flag(short = 's')]
    pub show: Option<StoredShown>,
    /// How many of the newest to pass over, to go on from an earlier answer: none for 0.
    #[flag]
    pub skip: Option<u32>,
}

impl ListStored {
    /// Lists every entry in the store, including unnamed, unpinned, unheld ones, with no cap.
    #[must_use]
    pub const fn all() -> Self {
        Self { limit: Some(u32::MAX), show: Some(StoredShown::All), skip: None }
    }
}

/// Entries in the store, the last checked in first, up to the asked `limit`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.store.stored")]
pub struct Stored {
    /// The entries, newest first.
    pub entries: Vec<Entry>,
    /// How many more matching entries there are after them.
    pub omitted: u32,
}

/// One binary in the store. Its bytes are never given back (ADR-0039).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct Entry {
    /// The hash of its bytes.
    pub hash: Digest,
    /// The names that point at it, in order: none when every name has moved on.
    pub names: Vec<StoreName>,
    /// How many bytes it holds.
    pub bytes: u64,
    /// Whether it is pinned.
    pub pinned: bool,
    /// Whether an actor holds it.
    pub held: bool,
}
