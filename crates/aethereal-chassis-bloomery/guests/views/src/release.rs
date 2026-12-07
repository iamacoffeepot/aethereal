//! Bloomery's genesis [`Release`] artifact and well-known journal heads.

use crate::ReleaseVersion;
use aethereal_data::{FixedStr, Plain};
use aethereal_mobius_journal::{Blob, Head, Ref, Symbol};
use aethereal_mobius_reactor::ReactorSet;
use aethereal_mobius_tree::Commit;
use alloc::collections::BTreeMap;

/// The head pointing at the active Bloomery [`Release`] artifact.
pub const RELEASE_HEAD: Head<Release> = Head::new(Symbol::new("bloomery/release"));

/// The head tracking the unmodified engine source [`Commit`] shipped by the latest native release.
pub const UPSTREAM_SOURCE: Head<Commit> = Head::new(Symbol::new("engine/upstream"));

/// The head tracking the user's mutable engine source [`Commit`] (seeded at genesis, never overwritten on upgrade).
pub const MAIN_SOURCE: Head<Commit> = Head::new(Symbol::new("engine/main"));

/// The head pointing at the active Mobius [`ReactorSet`] (ADR-0065).
pub const ACTIVE_REACTORS: Head<ReactorSet> = Head::new(Symbol::new("reactors/active"));

/// The screen map key under which Bloomery's bundled shell guest (`VoidBackdrop` + `Desk`) is recorded in [`Release`].
pub const DEFAULT_SHELL_SCREEN: &str = "bloomery";

/// The program map key under which Bloomery's bundled tree tools (`list_tree`, `read_file`, `edit_file`, `diff_trees`)
/// are recorded in [`Release::programs`].
pub const TREE_PROGRAMS_KEY: &str = "tree";

/// An immutable snapshot of everything shipped by one native Bloomery binary.
///
/// Pure Mobius: references content-addressed [`Commit`], [`Blob`], and [`ReactorSet`] artifacts in `Journal` with zero
/// coupling to Git.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.release")]
pub struct Release {
    /// Semantic version of the native Bloomery binary that produced this release.
    pub version: ReleaseVersion,
    /// Root Mobius [`Commit`] containing the complete buildable workspace source tree.
    pub source: Ref<Commit>,
    /// Named genesis Mobius program `.wasm` bundles.
    pub programs: BTreeMap<FixedStr<64>, Ref<Blob>>,
    /// Named genesis guest screen `.wasm` bundles (e.g. `"bloomery"` for `VoidBackdrop` + `Desk`).
    pub screens: BTreeMap<FixedStr<64>, Ref<Blob>>,
    /// Active genesis [`ReactorSet`] (views + reactors).
    pub reactors: Ref<ReactorSet>,
}
