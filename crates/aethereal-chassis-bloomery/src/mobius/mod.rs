//! Mobius embedded in Bloomery: the journal, the program driver, the reactors, and the outbound HTTPS, the engine's
//! own tools, and the engine's library a program's effects reach, with the TLS, HTTP, and secrets capabilities beneath
//! them, all running in Bloomery's own process, standing with no hub (ADR-0053, ADR-0054, ADR-0063, ADR-0064,
//! ADR-0065, ADR-0066, ADR-0067).
//!
//! A program lists them after its files, its library, its tools, and its TCP capability, in the order each needs the
//! last, the journal and the reactors from [`MobiusSettings`]:
//!
//! ```text
//! Tcp ─> Tls ─> Http ─┬──────────────────────────────> HttpsEffects
//!        Secrets ─────┘                                ^
//!        Journal ─> Driver ────────────────────────────┤
//!                └─> Reactors                          v
//! Tools ─────────────────────────────────────────────> ToolsEffects
//!                                                      v
//! Files ─> Library ──────────────────────────────────> LibraryEffects
//! ```
//!
//! The library's effects read each module a program publishes from the journal, so they stand after it as well as
//! after the library and the driver.
//!
//! [`Boot`] stands last of all, after the corkboard and the toolbox: once the board says its defaults are pinned and
//! the tools have answered their list, it appends one [`Booted`](aethereal_mobius_effects::lifecycle::Booted) to the
//! journal for the launch, so a reactor subscribed to `Event<Booted>` answers each start.
//!
//! ```text
//! CorkBoard ─ Ready ─> Boot ─ ListTools ─> Tools ─ Sheets ─> Boot ─ Append { Booted } ─> Journal ─> Reactors
//! ```
//!
//! What they keep lives in Bloomery's data directory, the platform's per-user application data
//! ([`Platform::data_directory`]): the journal beneath `journal/`, view snapshots beneath `snapshots/`. A program's
//! layers and flags set over these defaults like any other (`--journal.root`, `--reactors.view-snapshot-dir`, or
//! `--set journal.root=…`). Each root's flags are named within its section, so the driver's and the reactors' flags
//! of one name, `--driver.max-wasm-stack-bytes` and `--reactors.max-wasm-stack-bytes`, stand side by side unrenamed
//! (ADR-0028).

mod boot;
mod data;
pub mod release;
#[cfg(test)]
mod tests;

pub use boot::{Appending, Boot, BootConfig, BootSettings, Listing, Preparing, Reading, Stage, Staging};
pub use data::Platform;
pub use release::{
    ACTIVE_REACTORS, DEFAULT_SHELL_SCREEN, GenesisError, GenesisPrepared, GenesisSource, MAIN_SOURCE, PrepareGenesis,
    PreparedGenesis, RELEASE_HEAD, Release, ReleaseVersion, UPSTREAM_SOURCE, VersionError,
};

use aethereal_mobius_journal::JournalSettings;
use aethereal_mobius_reactor::ReactorSettings;
use std::env;
use std::path::Path;

/// The most times one reactor may already stand on an entry's causal chain before it reacting again is refused as a
/// loop: an application's reactors answer a person's requests, their effects, and what those bring back, so a chain
/// comes round to the same reactor more often than the reactors' default allows.
pub const MOST_LOOP_ITERATIONS: u32 = 128;

/// The settings of the embedded roots whose defaults Bloomery sets: where the journal and the view snapshots are kept,
/// and how deep a reaction chain loops.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MobiusSettings {
    /// The journal's settings: its directory beneath Bloomery's data directory.
    pub journal: JournalSettings,
    /// The reactors' settings: their snapshot directory beneath Bloomery's data directory, and
    /// [`MOST_LOOP_ITERATIONS`].
    pub reactors: ReactorSettings,
}

impl MobiusSettings {
    /// The settings that keep everything in the data directory of the user who started Bloomery, as the platform it
    /// runs on keeps it, read from its environment; or beneath the directory Bloomery runs in when that environment
    /// names none, or names one that is not UTF-8.
    #[must_use]
    pub fn of_this_user() -> Self {
        Platform::CURRENT
            .data_directory(|name| env::var_os(name))
            .map_or_else(Self::relative, |data| Self::kept_in(&data))
    }

    /// The settings that keep everything beneath `data`: the journal in `journal/`, the view snapshots in
    /// `snapshots/`. Beneath the directory Bloomery runs in when `data` is not UTF-8.
    #[must_use]
    pub fn kept_in(data: &Path) -> Self {
        let journal = data::setting(&data.join("journal"));
        let snapshots = data::setting(&data.join("snapshots"));

        journal.zip(snapshots).map_or_else(Self::relative, |(journal, snapshots)| Self::kept_at(journal, snapshots))
    }

    /// The settings that keep everything beneath the directory Bloomery runs in.
    fn relative() -> Self {
        Self::kept_at(String::from("journal"), String::from("snapshots"))
    }

    /// The settings that keep the journal at `journal` and the view snapshots at `snapshots`.
    fn kept_at(journal: String, snapshots: String) -> Self {
        Self {
            journal: JournalSettings { root: journal, ..JournalSettings::default() },
            reactors: ReactorSettings {
                most_loop_iterations: MOST_LOOP_ITERATIONS,
                view_snapshot_dir: snapshots,
                ..ReactorSettings::default()
            },
        }
    }
}
