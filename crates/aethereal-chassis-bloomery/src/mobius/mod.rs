//! Mobius embedded in Bloomery: the journal, the program driver, the reactors, and the outbound HTTPS a program's
//! effects reach, with the TLS, HTTP, and secrets capabilities beneath them, all running in Bloomery's own process,
//! standing with no hub (ADR-0063, ADR-0064, ADR-0065, ADR-0066, ADR-0067).
//!
//! [`Mobius::with_mobius`] lists them on a program after its TCP capability, in the order each needs the last:
//!
//! ```text
//! Tcp ─> Tls ─> Http ─┬──────────────────────────────> HttpsEffects
//!        Secrets ─────┘                                ^
//!        Journal ─> Driver ────────────────────────────┘
//!                └─> Reactors
//! ```
//!
//! What they keep lives in Bloomery's data directory, the platform's per-user application data
//! ([`Platform::data_directory`]): the journal beneath `journal/`, view snapshots beneath `snapshots/`. A program's
//! layers and flags set over these defaults like any other (`--journal-root`, `--view-snapshot-dir`, or
//! `--set journal.root=…`).

mod data;
#[cfg(test)]
mod tests;

pub use data::Platform;

use aethereal_data::config::Flags;
use aethereal_http::Http;
use aethereal_mobius_effects::https::HttpsEffects;
use aethereal_mobius_journal::{Journal, JournalSettings};
use aethereal_mobius_program::{Driver, DriverSettings};
use aethereal_mobius_reactor::{ReactorSettings, Reactors};
use aethereal_secrets::Secrets;
use aethereal_substrate::{Bootstrap, Host, Program};
use aethereal_tls::Tls;
use std::env;
use std::path::Path;

/// The most times one reactor may already stand on an entry's causal chain before it reacting again is refused as a
/// loop: an application's reactors answer a person's requests, their effects, and what those bring back, so a chain
/// comes round to the same reactor more often than the reactors' default allows.
pub const MOST_LOOP_ITERATIONS: u32 = 128;

/// The roots [`Mobius::with_mobius`] lists after a program's roots `R`, the last listed outermost.
pub type WithMobius<R> = (HttpsEffects, (Reactors, (Driver, (Journal, (Secrets, (Http, (Tls, R)))))));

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

/// A program Mobius can be embedded in.
pub trait Mobius<H: Host, R, D> {
    /// The program with the embedded roots listed after its own, in the order each needs the last: TLS, HTTP, secrets,
    /// the journal, the driver, the reactors, and the outbound HTTPS effects. Every root but the journal and the
    /// reactors starts from its settings' defaults; those two start from `settings`. The flags the driver's and the
    /// reactors' settings both suggest are renamed for their sections ([`renamed`]).
    ///
    /// Its roots must already list the TCP capability, which TLS dials over.
    fn with_mobius(self, settings: MobiusSettings) -> Program<H, WithMobius<R>, D>;
}

impl<H, R, D> Mobius<H, R, D> for Program<H, R, D>
where
    H: Host,
    Tls: Bootstrap<H, Settings: Default>,
    Http: Bootstrap<H, Settings: Default>,
    Secrets: Bootstrap<H, Settings: Default>,
    Journal: Bootstrap<H, Settings = JournalSettings>,
    Driver: Bootstrap<H, Settings: Default>,
    Reactors: Bootstrap<H, Settings = ReactorSettings>,
    HttpsEffects: Bootstrap<H, Settings: Default>,
{
    fn with_mobius(self, settings: MobiusSettings) -> Program<H, WithMobius<R>, D> {
        let MobiusSettings { journal, reactors } = settings;

        self.root::<Tls>()
            .root::<Http>()
            .root::<Secrets>()
            .root_with::<Journal>(journal)
            .root::<Driver>()
            .root_with::<Reactors>(reactors)
            .root::<HttpsEffects>()
            .flags(renamed)
    }
}

/// `flags` with each flag the driver's and the reactors' settings both suggest renamed for its section, so neither
/// collides with the other (`--driver-max-wasm-stack-bytes` and `--reactors-max-wasm-stack-bytes`, and so on), and the
/// journal's `--root`, which names nothing beside Bloomery's other roots, renamed `--journal-root`.
#[must_use]
pub fn renamed(flags: Flags<'_>) -> Flags<'_> {
    flags
        .rename(JournalSettings::ROOT, "journal-root")
        .rename(DriverSettings::MAX_WASM_STACK_BYTES, "driver-max-wasm-stack-bytes")
        .rename(ReactorSettings::MAX_WASM_STACK_BYTES, "reactors-max-wasm-stack-bytes")
        .rename(DriverSettings::MAX_TABLE_ELEMENTS, "driver-max-table-elements")
        .rename(ReactorSettings::MAX_TABLE_ELEMENTS, "reactors-max-table-elements")
        .rename(DriverSettings::MOST_COMPILED_BUNDLES, "driver-most-compiled-bundles")
        .rename(ReactorSettings::MOST_COMPILED_BUNDLES, "reactors-most-compiled-bundles")
        .rename(DriverSettings::MOST_FAULT_DETAIL_BYTES, "driver-most-fault-detail-bytes")
        .rename(ReactorSettings::MOST_FAULT_DETAIL_BYTES, "reactors-most-fault-detail-bytes")
}
