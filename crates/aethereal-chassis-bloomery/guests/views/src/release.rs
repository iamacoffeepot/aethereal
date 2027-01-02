//! Bloomery's genesis [`Release`] artifact and well-known journal heads.

use crate::ReleaseVersion;
use aethereal_bloomery_journal::{Blob, Head, Ref, Symbol};
use aethereal_bloomery_reactor::ReactorSet;
use aethereal_bloomery_tree::Commit;
use aethereal_data::{FixedStr, Plain};
use alloc::collections::BTreeMap;

/// The head pointing at the active Bloomery [`Release`] artifact.
pub const RELEASE_HEAD: Head<Release> = Head::new(Symbol::new("bloomery/release"));

/// The head tracking the unmodified engine source [`Commit`] shipped by the latest native release.
pub const UPSTREAM_SOURCE: Head<Commit> = Head::new(Symbol::new("engine/upstream"));

/// The head tracking the user's mutable engine source [`Commit`] (seeded at genesis, never overwritten on upgrade).
pub const MAIN_SOURCE: Head<Commit> = Head::new(Symbol::new("engine/main"));

/// The head tracking the source [`Commit`] whose code is live in the library: set at genesis with [`MAIN_SOURCE`], and
/// moved only by a deploy, after the library published every module of its builds (ADR-0071).
pub const DEPLOYED_SOURCE: Head<Commit> = Head::new(Symbol::new("engine/deployed"));

/// What every named branch head's symbol begins with: `branch/<name>`, each a [`Head<Commit>`].
pub const BRANCH_PREFIX: &str = "branch/";

/// What every standalone project head's symbol begins with: `project/<id>`, each a [`Head<Commit>`].
pub const PROJECT_PREFIX: &str = "project/";

/// The head pointing at the active [`ReactorSet`] (ADR-0065).
pub const ACTIVE_REACTORS: Head<ReactorSet> = Head::new(Symbol::new("reactors/active"));

/// The screen map key under which Bloomery's bundled shell guest (`Desk`) is recorded in [`Release`].
pub const DEFAULT_SHELL_SCREEN: &str = "bloomery";

/// The screen map key under which Bloomery's bundled back layer (`VoidBackdrop`), a guest module of its own, is recorded
/// in [`Release`].
pub const BACKDROP_SCREEN: &str = "backdrop";

/// The screen map key under which Bloomery's bundled Colony Workbench child panel (`ColonyPanel`) is recorded in
/// [`Release`].
pub const COLONY_PANEL_SCREEN: &str = "colony";

/// The screen map key under which Bloomery's bundled History Stage child panel (`HistoryPanel`) is recorded in
/// [`Release`].
pub const HISTORY_PANEL_SCREEN: &str = "history";

/// The screen map key under which Bloomery's bundled Studio Settings child panel (`Settings`) is recorded in
/// [`Release`].
pub const SETTINGS_PANEL_SCREEN: &str = "settings";

/// The program map key under which Bloomery's bundled tree tools (`list_tree`, `read_file`, `edit_file`, `diff_trees`)
/// are recorded in [`Release::programs`].
pub const TREE_PROGRAMS_KEY: &str = "tree";

/// An immutable snapshot of everything shipped by one native Bloomery binary.
///
/// Pure Bloomery data: references content-addressed [`Commit`], [`Blob`], and [`ReactorSet`] artifacts in `Journal` with zero
/// coupling to Git.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.release")]
pub struct Release {
    /// Semantic version of the native Bloomery binary that produced this release.
    pub version: ReleaseVersion,
    /// Root [`Commit`] containing the complete buildable workspace source tree.
    pub source: Ref<Commit>,
    /// Named genesis program `.wasm` bundles.
    pub programs: BTreeMap<FixedStr<64>, Ref<Blob>>,
    /// Named genesis guest screen `.wasm` bundles (e.g. `"bloomery"` for `VoidBackdrop` + `Desk`).
    pub screens: BTreeMap<FixedStr<64>, Ref<Blob>>,
    /// Active genesis [`ReactorSet`] (views + reactors).
    pub reactors: Ref<ReactorSet>,
}
