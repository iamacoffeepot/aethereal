//! The root that keeps the ledger, and what of the actor runtime it needs: its vault, jobs, mail, and settings, and the
//! writers of the actor boundaries a reference crosses without citing (ADR-0063). Built with the `actor` feature; the
//! rest of the crate is the ledger's vocabulary and folds alone (ADR-0064).

mod boundary;
mod follower;
mod jobs;
mod journal;
mod lane;
mod mail;
#[cfg(any(test, feature = "memory"))]
pub mod memory;
#[cfg(any(test, feature = "memory"))]
pub mod overlay;
mod settings;
mod vault;

pub use follower::{Followed, Follower, NextRead, PassedOver, Unfoldable, Unfollowed};
pub use journal::{Journal, Unopened};
pub use lane::{Landed, Lane};
pub use mail::{
    Advanced, Append, Appended, ArtifactCitationsRead, ArtifactRead, ArtifactStat, ArtifactsRead, ArtifactsStat,
    EntriesRead, GetHead, HeadIs, Listen, ReadArtifact, ReadArtifactCitations, ReadArtifacts, ReadEntries, ReadSchema,
    ReadStats, SchemaRead, Stage, StagePayload, Staged, StatArtifact, StatArtifacts, StatsRead,
};
pub use settings::{JournalConfig, JournalSettings, JournalSync};
pub use vault::{
    ArtifactKindStats, Decision, EntryPage, Found, Kept, Stored, StoredStat, Unkept, Unstaged, Vault, VaultAppending,
    VaultDescribing, VaultFetching, VaultFetchingMany, VaultFuture, VaultKeeping, VaultOpening, VaultPaging,
    VaultReadingStats, VaultStating, VaultStatingMany, VaultStats, VaultTracing, stage_batch,
};

#[cfg(any(test, feature = "memory"))]
pub use overlay::{OverlayBase, OverlayVault};
