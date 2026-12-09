//! Bloomery's embedded runtime: the journal, the program driver, the reactors, the outbound HTTPS, tools, and library
//! effects, the peer ACP session driver with its loopback MCP tool stack, and the Sabi build over the WASI root, all
//! running in Bloomery's own process, standing with no hub (ADR-0053, ADR-0054, ADR-0063, ADR-0064, ADR-0065,
//! ADR-0066, ADR-0067, ADR-0070, ADR-0071).
//!
//! A program lists them after its files, its library, its tools, and its TCP capability, in the order each needs the
//! last, the journal, reactors, and ACP stack from [`RuntimeSettings`]:
//!
//! ```text
//! Tcp ─> Tls ─> Http ─┬──────────────────────────────> HttpsEffects
//!        Secrets ─────┘                                ^
//!        Journal ─> Driver ────────────────────────────┤
//!                ├─> Reactors                          v
//! Tools ─────────┼────────────> Mcp ──────────┬──────> ToolsEffects
//!                │                            │        v
//! Files ─> Library ───────────────────────────┼──────> LibraryEffects
//!                │                            v
//! Processes ─> Acp ──────────────> AcpSessions ─> AcpStack
//! ```
//!
//! The Sabi build stands beside the journal ([`build`]): the WASI root, the build driver, which follows the journal and
//! runs each requested build's steps through the root, and [`SabiSeed`], which lays Sabi's toolchain and a base layer
//! down when `--sabi.…` names them. [`BuildTools`] serves the engine's `request_build`, `build_status`, and
//! `publish_build`, read through the reactors' `BuildView` and published through the library, so a toolbox lists it
//! after both.
//!
//! ```text
//! Journal ─┬─> SabiSeed
//!          └─> BuildDriver ─> Wasi
//! Journal, Reactors, Library ─> BuildTools
//! ```
//!
//! Sabi's artifacts are large, its front end above a hundred mebibytes, so Bloomery's journal holds artifacts up to
//! [`MOST_ARTIFACT_BYTES`] and its engine blobs up to [`MOST_BLOB_BYTES`].
//!
//! The library's effects read each module a program publishes from the journal, so they stand after it as well as
//! after the library and the driver. `AcpSessions` follows the journal for ACP-backed sessions, launches trusted agent
//! profiles through `Acp`, and serves each session's scoped tools over `AcpStack` through `Mcp`.
//!
//! [`Boot`] stands last of all, after the corkboard and the toolbox: once the board says its defaults are pinned and
//! the tools have answered their list, it appends one [`Booted`](aethereal_bloomery_effects::lifecycle::Booted) to the
//! journal for the launch, so a reactor subscribed to `Event<Booted>` answers each start.
//!
//! ```text
//! CorkBoard ─ Ready ─> Boot ─ ListTools ─> Tools ─ Sheets ─> Boot ─ Append { Booted } ─> Journal ─> Reactors
//! ```
//!
//! What they keep lives in Bloomery's data directory, the platform's per-user application data
//! ([`Platform::data_directory`]): the journal beneath `journal/`, view snapshots beneath `snapshots/`. A program's
//! layers and flags set over these defaults like any other (`--journal.root`, `--reactors.view-snapshot-dir`,
//! `--set bloomery_acp.working-dir=…`, or `--set journal.root=…`), the build's as `--build.most-concurrent-steps`,
//! `--wasi.…`, and `--sabi.toolchain-dir`. Each root's flags are named within its section, so the
//! driver's and the reactors' flags of one name, `--driver.max-wasm-stack-bytes` and `--reactors.max-wasm-stack-bytes`,
//! stand side by side unrenamed (ADR-0028).

mod boot;
pub mod build;
mod data;
pub mod release;
#[cfg(test)]
mod tests;

pub use boot::{Appending, Boot, BootConfig, BootSettings, Listing, Preparing, Reading, Stage, Staging};
pub use build::{BuildTools, SabiSeed, SabiSeedSettings};
pub use data::Platform;
pub use release::{
    ACTIVE_REACTORS, DEFAULT_SHELL_SCREEN, GenesisError, GenesisPrepared, GenesisQuery, GenesisSnapshot, GenesisSource,
    GenesisView, MAIN_SOURCE, PrepareGenesis, PreparedGenesis, RELEASE_HEAD, Release, ReleaseVersion,
    TREE_PROGRAMS_KEY, UPSTREAM_SOURCE, VersionError,
};

use aethereal_acp::protocol::AgentProfileName;
use aethereal_acp::{AcpSettings, AgentProfile};
use aethereal_bloomery_acp::{AcpSessionsSettings, defaults as acp_stack_defaults};
use aethereal_bloomery_build::BuildDriverSettings;
use aethereal_bloomery_journal::JournalSettings;
use aethereal_bloomery_reactor::ReactorSettings;
use aethereal_data::{Str, text};
use aethereal_http::stack::StackSettings;
use aethereal_wasi::WasiSettings;
use std::env;
use std::path::Path;

/// The most times one reactor may already stand on an entry's causal chain before it reacting again is refused as a
/// loop: an application's reactors answer a person's requests, their effects, and what those bring back, so a chain
/// comes round to the same reactor more often than the reactors' default allows.
pub const MOST_LOOP_ITERATIONS: u32 = 128;

/// The most bytes one artifact of Bloomery's journal holds: room for Sabi's front end, `analyse.wasm`, which is more than
/// a hundred mebibytes and is kept as one blob, twice over (ADR-0071). `--journal.most-artifact-bytes` sets another.
pub const MOST_ARTIFACT_BYTES: u64 = 256 << 20;

/// The most bytes the engine's blobs hold at once in Bloomery: a cap, not memory set aside (ADR-0014). A seed holds
/// Sabi's three programs and every artifact of its sysroot bundle, some two hundred and fifty mebibytes, until the
/// journal keeps them; a build holds the toolchain's programs while it runs, and each step in flight its input and
/// the store it reads, the sysroot's artifacts among them, up to the driver's `most_concurrent_steps` at once, and what
/// each run left (ADR-0071).
pub const MOST_BLOB_BYTES: u64 = 2 << 30;

/// The trusted ACP agent profile Bloomery registers by default (`agy acp`, ADR-0070).
pub const DEFAULT_ACP_PROFILE: &str = "agy";

/// The settings of the embedded roots whose defaults Bloomery sets: where the journal and the view snapshots are kept,
/// how deep a reaction chain loops, the default ACP agent profile and loopback MCP tool stack, and the Sabi build's
/// WASI root, driver, and seed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeSettings {
    /// The journal's settings: its directory beneath Bloomery's data directory, and [`MOST_ARTIFACT_BYTES`].
    pub journal: JournalSettings,
    /// The reactors' settings: their snapshot directory beneath Bloomery's data directory, and
    /// [`MOST_LOOP_ITERATIONS`].
    pub reactors: ReactorSettings,
    /// The ACP capability's settings, preloaded with the trusted [`DEFAULT_ACP_PROFILE`] (`agy`).
    pub acp: AcpSettings,
    /// The peer ACP session driver's settings: its absolute working directory and permission policy.
    pub acp_sessions: AcpSessionsSettings,
    /// The loopback HTTP stack serving each ACP session's scoped MCP tools on an OS-assigned port.
    pub acp_stack: StackSettings,
    /// Genesis seeding settings for [`Boot`].
    pub boot: BootSettings,
    /// The WASI root's settings, which every build step runs within.
    pub wasi: WasiSettings,
    /// The build driver's settings.
    pub build: BuildDriverSettings,
    /// Where [`SabiSeed`] seeds Sabi's toolchain and the base layer from: nowhere unless `--sabi.…` names it.
    pub sabi: SabiSeedSettings,
}

impl RuntimeSettings {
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
    /// `snapshots/`, and ACP sessions working in `data` when it is absolute. Beneath the directory Bloomery runs in
    /// when `data` is not UTF-8.
    #[must_use]
    pub fn kept_in(data: &Path) -> Self {
        let journal = data::setting(&data.join("journal"));
        let snapshots = data::setting(&data.join("snapshots"));
        let working_dir = absolute_working_dir(data);

        journal
            .zip(snapshots)
            .map_or_else(Self::relative, |(journal, snapshots)| Self::kept_at(journal, snapshots, working_dir))
    }

    /// The settings that keep everything beneath the directory Bloomery runs in.
    fn relative() -> Self {
        let working_dir = env::current_dir()
            .ok()
            .filter(|dir| dir.is_absolute())
            .and_then(|dir| data::setting(&dir))
            .map_or_else(|| text!("/"), |dir| Str::copy_str(&dir));

        Self::kept_at(String::from("journal"), String::from("snapshots"), working_dir)
    }

    /// The settings that keep the journal at `journal`, the view snapshots at `snapshots`, and ACP sessions in
    /// `working_dir`.
    fn kept_at(journal: String, snapshots: String, working_dir: Str) -> Self {
        let profile =
            AgentProfileName::parse(Str::copy_str(DEFAULT_ACP_PROFILE)).expect("default ACP profile name is valid");

        Self {
            journal: JournalSettings {
                root: journal,
                most_artifact_bytes: MOST_ARTIFACT_BYTES,
                ..JournalSettings::default()
            },
            reactors: ReactorSettings {
                most_loop_iterations: MOST_LOOP_ITERATIONS,
                view_snapshot_dir: snapshots,
                ..ReactorSettings::default()
            },
            acp: AcpSettings::default().with_profile(profile, AgentProfile::agy(None)),
            acp_sessions: AcpSessionsSettings { working_dir, ..AcpSessionsSettings::default() },
            acp_stack: acp_stack_defaults(),
            boot: BootSettings { seed_empty_genesis: cfg!(feature = "bundled"), ..BootSettings::default() },
            wasi: WasiSettings::default(),
            build: BuildDriverSettings::default(),
            sabi: SabiSeedSettings::default(),
        }
    }
}

/// An absolute UTF-8 working directory for ACP `session/new`, preferring `data` when absolute, then the process's
/// current directory, and finally `"/"`.
fn absolute_working_dir(data: &Path) -> Str {
    if data.is_absolute()
        && let Some(dir) = data::setting(data)
    {
        return Str::copy_str(&dir);
    }

    env::current_dir()
        .ok()
        .filter(|dir| dir.is_absolute())
        .and_then(|dir| data::setting(&dir))
        .map_or_else(|| text!("/"), |dir| Str::copy_str(&dir))
}
