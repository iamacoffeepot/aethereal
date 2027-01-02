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
//! down when `--sabi.…` names them. [`BuildTools`] serves the engine's `request_build` and `build_status`, read
//! through the reactors' `BuildView`. [`SourceTools`] serves the source's `list_branches`, `create_branch`,
//! `merge_branch`, and `publish_build`, which deploys a commit: its builds' modules published through the library as
//! one group, and only then `engine/deployed` moved to it ([`source`]). A toolbox lists both after what they ask.
//!
//! ```text
//! Journal ─┬─> SabiSeed
//!          └─> BuildDriver ─> Wasi
//! Journal, Reactors ─> BuildTools
//! Journal, Reactors, Library ─> SourceTools
//! ```
//!
//! [`JournalMount`] stands after the files, the journal, and the reactors, and serves each branch's tree as a mount of
//! `Files` ([`vfs`]), so `read_file`, `write_file`, and `list_mounts` reach a branch as they do a save. A
//! program hands it [`JournalMountSettings::from_journal`], so it takes files as large as the journal it reads keeps.
//! [`HostWriteTool`] offers `write_file` set to read the host's own files.
//!
//! Sabi's artifacts are large, its front end above a hundred mebibytes, so Bloomery's journal holds artifacts up to
//! [`MOST_ARTIFACT_BYTES`] and its engine blobs up to [`MOST_BLOB_BYTES`].
//!
//! The library's effects read each module a program publishes from the journal, so they stand after it as well as
//! after the library and the driver. `AcpSessions` follows the journal for ACP-backed sessions, launches trusted agent
//! profiles through `Acp`, and serves each session's scoped tools over `AcpStack` through `Mcp`.
//!
//! [`Boot`] stands after `Screens`, the toolbox, and [`ViewerBridge`]: once the board says its defaults are pinned and
//! the tools have answered their list, it appends one [`Booted`](aethereal_bloomery_effects::lifecycle::Booted) to the
//! journal for the launch, so a reactor subscribed to `Event<Booted>` answers each start. It restores what was deployed
//! once `ViewerBridge` has published the stages of `stages/active`, so what was deployed last is what is live.
//!
//! ```text
//! Screens ─ Ready ─> Boot ─ ListTools ─> Tools ─ Sheets ─> Boot ─ Append { Booted } ─> Journal ─> Reactors
//! ```
//!
//! What they keep lives in Bloomery's data directory, the platform's per-user application data
//! ([`Platform::data_directory`]): the journal beneath `journal/`, view snapshots beneath `snapshots/`. A program's
//! layers and flags set over these defaults like any other (`--journal.root`, `--reactors.view-snapshot-dir`,
//! `--set bloomery_acp.working-dir=…`, or `--set journal.root=…`), the build's as `--build.most-concurrent-steps`,
//! `--wasi.…`, and `--sabi.toolchain-dir`. The WASI executor keeps each module it compiled as `.cwasm` in the
//! platform's cache directory (`$XDG_CACHE_HOME/aethereal/wasi` on Linux), so a restart loads Sabi's programs rather
//! than compiling them again; `--wasi.cache-dir` moves it, and `--wasi.cache-dir ""` keeps nothing. Each root's flags are named within its section, so the
//! driver's and the reactors' flags of one name, `--driver.max-wasm-stack-bytes` and `--reactors.max-wasm-stack-bytes`,
//! stand side by side unrenamed (ADR-0028).

mod asked;
pub mod audio;
mod boot;
pub mod build;
pub mod colony;
mod data;
#[cfg(test)]
mod desk_reactor;
pub mod environments;
pub mod git;
mod placing;
pub mod proof;
pub mod queue;
pub mod reactors;
pub mod release;
#[cfg(test)]
mod sabi_base;
pub mod source;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tool_inputs;
pub mod vfs;
pub mod viewer;

pub use aethereal_bloomery_agent::{Colony, ColonyConfig};
pub use audio::{
    AudioBridgeSettings, AudioOutputBridge, AudioOutputBridgeConfig, AudioPrefsDocument, AudioPrefsLocation,
    AudioPrefsStore,
};
pub use boot::{
    Appending, Boot, BootConfig, BootSettings, DeployedScreenTried, DeploysKept, Listing, Preparing, Reading, Stage,
    Staging, TrialOutcome,
};
pub use build::{BuildTools, SabiSeed, SabiSeedSettings};
pub use colony::{ColonyRuntime, ColonyRuntimeConfig};
pub use data::Platform;
pub use environments::{
    BLOOMERY_JOURNAL_OVERLAY_KIND, BLOOMERY_SCREENS_KIND, BLOOMERY_TREE_OVERLAY_KIND, BloomeryEnvironments,
    BloomeryEnvironmentsSettings, BloomeryJournalModuleResolver, BloomeryJournalOverlay, BloomeryScreensProvider,
    BloomeryTreeOverlay, CapturedEnvironmentOutput, ClosedEnvironmentOutput, EnvironmentScreenTools,
    EnvironmentScreenToolsConfig, EnvironmentTools, EnvironmentToolsConfig, JournalOverlayMode, OpenEnvironmentInput,
    ToolJournalOverlay, ToolModuleSource, ToolOverlayFile, ToolTreeOverlay, TreeOverlayParams,
    bloomery_child_journal_settings, bloomery_cpu_environment_host, bloomery_gpu_environment_host,
    bloomery_studio_environment_host,
};
pub use git::{GitBridge, GitBridgeConfig};
pub use proof::{
    ProofCommitted, ProofQueryOutput, ProofRequirementCheck, ProofTarget, ProofTools, ProofToolsConfig, QueryProofs,
    RecordProof,
};
pub use queue::{PatchRecord, QueueBridge, QueueBridgeConfig};
pub use reactors::{DeployReactors, InspectReactorsTool, ReactorTools, ReactorToolsConfig, ReactorsDeployed};
pub use release::{
    ACTIVE_REACTORS, DEFAULT_SHELL_SCREEN, DEPLOYED_SOURCE, GenesisError, GenesisPrepared, GenesisPreparer,
    GenesisPreparerConfig, GenesisQuery, GenesisSnapshot, GenesisSource, GenesisView, MAIN_SOURCE, PrepareGenesis,
    PreparedGenesis, RELEASE_HEAD, Release, ReleaseVersion, TREE_PROGRAMS_KEY, UPSTREAM_SOURCE, VersionError,
};
pub use source::{SourceTools, SourceToolsConfig};
pub use vfs::{
    BranchMount, HostWriteTool, HostWriteToolConfig, JournalMount, JournalMountConfig, JournalMountSettings,
};
pub use viewer::{ViewerBridge, ViewerBridgeConfig, ViewerBridgeSettings};

use aethereal_acp::protocol::AgentProfileName;
use aethereal_acp::{AcpSettings, AgentProfile};
use aethereal_bloomery_acp::{AcpSessionsSettings, IdleHibernation, defaults as acp_stack_defaults};
use aethereal_bloomery_build::BuildDriverSettings;
use aethereal_bloomery_journal::JournalSettings;
use aethereal_bloomery_program::DriverSettings;
use aethereal_bloomery_reactor::ReactorSettings;
use aethereal_bloomery_test::TestRunnerSettings;
use aethereal_chassis_headless::guest::Runtime;
use aethereal_chassis_headless::{FileRoots, default_wasm_cache_dir};
use aethereal_data::{Str, text};
use aethereal_http::stack::StackSettings;
use aethereal_wasi::WasiSettings;
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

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

/// The most fuel a WASI run is given in Bloomery: none, as its runs are its own build's steps, bounded by their memory,
/// stack, and output, and a fuel check in every block made Sabi's front end several times slower (ADR-0071).
/// `--wasi.most-fuel` meters them.
pub const WASI_FUEL: u64 = 0;

/// The trusted ACP agent profile Bloomery registers by default (`agy acp`, ADR-0070).
pub const DEFAULT_ACP_PROFILE: &str = "agy";

/// The trusted Claude Code CLI profile Bloomery registers alongside [`DEFAULT_ACP_PROFILE`] (`claude`, ADR-0070).
pub const CLAUDE_ACP_PROFILE: &str = "claude";

/// The settings of the embedded roots whose defaults Bloomery sets: where the journal and the view snapshots are kept,
/// how deep a reaction chain loops, the default ACP agent profile and loopback MCP tool stack, the Sabi build's WASI
/// root, driver, and seed, and the one directory every executor of WebAssembly keeps what it compiled in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeSettings {
    /// The file capability's roots: `save` at Bloomery's data directory (holding `journal/`) and `cache` at
    /// [`cache_dir`](Self::cache_dir) (holding `wasi/`, `reactors/`, and `sabi/`).
    pub files: FileRoots,
    /// The journal's settings: its directory beneath `files.save` (`journal/`), and [`MOST_ARTIFACT_BYTES`].
    pub journal: JournalSettings,
    /// The reactors' settings: their snapshot directory beneath Bloomery's data directory,
    /// [`MOST_LOOP_ITERATIONS`], and their executors keeping the view and reactor modules they compiled in
    /// [`cache_dir`](Self::cache_dir), unless `--reactors.cache-dir` names another directory, or none with `""`.
    pub reactors: ReactorSettings,
    /// The program driver's settings: its executor keeps the program modules it compiled in
    /// [`cache_dir`](Self::cache_dir), unless `--driver.cache-dir` names another directory, or none with `""`.
    pub driver: DriverSettings,
    /// The ACP capability's settings, preloaded with the trusted [`DEFAULT_ACP_PROFILE`] (`agy`) and [`CLAUDE_ACP_PROFILE`] (`claude`).
    pub acp: AcpSettings,
    /// The peer ACP session driver's settings: its absolute working directory and permission policy.
    pub acp_sessions: AcpSessionsSettings,
    /// The loopback HTTP stack serving each ACP session's scoped MCP tools on an OS-assigned port.
    pub acp_stack: StackSettings,
    /// Genesis seeding settings for [`Boot`].
    pub boot: BootSettings,
    /// The WASI root's settings, which every build step runs within: unmetered ([`WASI_FUEL`]), so Sabi's passes
    /// run without a fuel check in every block, unless `--wasi.most-fuel` meters them; and its executor keeps the
    /// modules it compiled in [`cache_dir`](Self::cache_dir), so a launch loads Sabi's programs rather than compiling
    /// them again, unless `--wasi.cache-dir` names another directory, or none with `""`.
    pub wasi: WasiSettings,
    /// The build driver's settings.
    pub build: BuildDriverSettings,
    /// Pooled WASM test runner settings.
    pub test_runner: TestRunnerSettings,
    /// Where [`SabiSeed`] seeds Sabi's toolchain and the base layer from: nowhere unless `--sabi.…` names it.
    pub sabi: SabiSeedSettings,
    /// The directory every executor of WebAssembly keeps the modules it compiled in, each under its own engine's key,
    /// so a launch maps the guests, programs, views, reactors, and Sabi programs a launch before it compiled rather
    /// than compiling them again: [`default_wasm_cache_dir`], or none when the platform names none, or one that is not
    /// UTF-8. The WASI root, the driver, and the reactors each start from it; the guests' runtime keeps its code there
    /// ([`guest_runtime`](Self::guest_runtime)).
    pub cache_dir: String,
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
        let save = data::setting(data);
        let journal = data::setting(&data.join("journal"));
        let snapshots = data::setting(&data.join("snapshots"));
        let working_dir = absolute_working_dir(data);

        save.zip(journal).zip(snapshots).map_or_else(Self::relative, |((save, journal), snapshots)| {
            Self::kept_at(save, journal, snapshots, working_dir)
        })
    }

    /// The settings that keep everything beneath the directory Bloomery runs in.
    fn relative() -> Self {
        let working_dir = env::current_dir()
            .ok()
            .filter(|dir| dir.is_absolute())
            .and_then(|dir| data::setting(&dir))
            .map_or_else(|| text!("/"), |dir| Str::copy_str(&dir));

        Self::kept_at(String::from("."), String::from("journal"), String::from("snapshots"), working_dir)
    }

    /// The runtime the guests run on: keeping their compiled code in [`cache_dir`](Self::cache_dir) when there is
    /// one, so the guests Bloomery bundles are compiled once and mapped from there by every launch after.
    ///
    /// # Panics
    ///
    /// Panics when the runtime's engine cannot be made.
    #[must_use]
    pub fn guest_runtime(&self) -> Runtime {
        if self.cache_dir.is_empty() {
            return Runtime::default();
        }

        Runtime::with_cache_dir(PathBuf::from(&self.cache_dir))
    }

    /// The settings that keep `Files`'s `Save` mount at `save`, the journal at `journal`, the view snapshots at
    /// `snapshots`, and ACP sessions in `working_dir`.
    fn kept_at(save: String, journal: String, snapshots: String, working_dir: Str) -> Self {
        let agy_profile =
            AgentProfileName::parse(Str::from_static(DEFAULT_ACP_PROFILE)).expect("default ACP profile name is valid");
        let claude_profile =
            AgentProfileName::parse(Str::from_static(CLAUDE_ACP_PROFILE)).expect("Claude ACP profile name is valid");
        let cache_dir = wasm_cache_dir();
        let files_cache = if cache_dir.is_empty() {
            FileRoots::default().cache
        } else {
            cache_dir.clone()
        };
        let wasi_cache_dir = cache_sub_dir(&cache_dir, "wasi");
        let reactors_cache_dir = cache_sub_dir(&cache_dir, "reactors");

        Self {
            files: FileRoots { save, cache: files_cache, ..FileRoots::default() },
            journal: JournalSettings {
                root: journal,
                most_artifact_bytes: MOST_ARTIFACT_BYTES,
                ..JournalSettings::default()
            },
            reactors: ReactorSettings {
                most_loop_iterations: MOST_LOOP_ITERATIONS,
                view_snapshot_dir: snapshots,
                cache_dir: reactors_cache_dir,
                ..ReactorSettings::default()
            },
            driver: DriverSettings { cache_dir: cache_dir.clone(), ..DriverSettings::default() },
            acp: AcpSettings::default()
                .with_profile(agy_profile, bloomery_agy_profile())
                .with_profile(claude_profile, bloomery_claude_profile()),
            acp_sessions: AcpSessionsSettings {
                working_dir,
                idle_hibernation: IdleHibernation::AfterSeconds(300),
                ..AcpSessionsSettings::default()
            },
            acp_stack: acp_stack_defaults(),
            boot: BootSettings { seed_empty_genesis: cfg!(feature = "bundled"), ..BootSettings::default() },
            wasi: WasiSettings { most_fuel: WASI_FUEL, cache_dir: wasi_cache_dir, ..WasiSettings::default() },
            build: BuildDriverSettings::default(),
            test_runner: TestRunnerSettings { cache_dir: cache_dir.clone(), ..TestRunnerSettings::default() },
            sabi: SabiSeedSettings::default(),
            cache_dir,
        }
    }
}

/// The directory every executor of WebAssembly keeps compiled modules in: the platform's cache directory, or none when
/// it names none, or one that is not UTF-8.
/// Custom `agy` agent name written beneath `acp_sessions.working_dir` to strip built-in shell and edit tools.
pub const BLOOMERY_ACP_AGENT: &str = "bloomery";

/// Contents of `.agents/agents/bloomery.md` stripping built-in shell/edit tools while preserving `read_file`, which
/// `agy` reads a lazily loaded MCP tool's schema with. The shapes of the core tools are written out, so an agent that loads
/// them lazily, or meets a nested argument, calls them without looking a schema up.
const BLOOMERY_ACP_AGENT_MD: &str = r#"---
name: bloomery
description: Bloomery MCP-only agent with built-in shell and local filesystem edit tools removed
tools:
  - read_file
mainAgent: true
---
You are running inside Bloomery. Use only Bloomery MCP tools (`mcp_bloomery_*`).

Between major phases (research, edit, build, verify), post a one-line milestone note before you go on.

Core tools take these arguments, when the session offers them. Call them directly, without reading schema files or Bloomery's source first. A nested argument is a JSON object or array, never a JSON-encoded string, and an id is a plain integer.
- `list_tree`: `{"path":"crates","recursive":false}`
- `search_tree`: `{"query":"fn main","path":"crates","glob":"*.rs"}`
- `read_file`: `{"path":"src/lib.rs","mode":{"Text":{"start_line":1,"end_line":120}}}`
- `edit_file`: `{"path":"src/lib.rs","edit":{"Replace":{"old":"a","new":"b","replace_all":false}}}`
- `sync_branch`: `{"from":"EngineMain","resolutions":[]}`
- `build`: `{"branch":"Owned","crate_dir":"AutoDetect","edits":[{"path":"src/lib.rs","edit":{"Write":{"content":"..."}}}],"timeout":"Default"}`
- `test_screen`: `{"target":{"Build":{"build":1370,"kind":"bloomery.pong"}},"steps":[{"Inspect":{}},{"Capture":{}}]}`
- `read_diagnostics`: `{"query":{"RecentEvents":{"level":"Warn","most":20}}}`
- `read_history`: `{"query":{"Log":{"limit":5}}}`

`read_file` defaults `mode` to `"Auto"` (UTF-8 text, decoded `Envelope` JSON, or binary summary) and also accepts `{"Envelope":{"start_line":1,"end_line":120}}` and `{"Bytes":{"offset_bytes":0,"max_bytes":4096}}`; `edit_file` also accepts `{"WriteEnvelope":{"value_json":"..."}}` and `{"WriteBytes":{"base64":"..."}}`. `build` commits to your owned branch and compiles via Sabi keyed by `(tree, crate)`; then send a typed `PatchProposal` via your session-local `send_patch` tool. `test_screen` also targets `{"Live":{"screen":"desk"}}` and `{"Environment":{"environment_id":10}}`.
"#;

/// Default `agy` ACP profile configured for Bloomery's restricted `bloomery` custom agent.
#[must_use]
pub fn bloomery_agy_profile() -> AgentProfile {
    let mut profile = AgentProfile::agy(None);
    profile.args.push(text!("--agent"));
    profile.args.push(Str::from_static(BLOOMERY_ACP_AGENT));
    profile
}

/// Default `claude` ACP profile configured for Bloomery's MCP-only `stream-json` backend (`--tools ""`).
#[must_use]
pub fn bloomery_claude_profile() -> AgentProfile {
    AgentProfile::claude(None)
}

/// Resolves a bare-name ACP agent command (`agy`, `claude`, `codex`, ...) by checking `PATH` first and falling back
/// to `$HOME/.local/bin/<cmd>` and `$HOME/.cargo/bin/<cmd>` when absent from `PATH`.
///
/// Commands that already include a path separator are returned unchanged.
#[must_use]
pub fn resolve_agent_program(program: &str, path_env: Option<&OsStr>, home_dir: Option<&Path>) -> Str {
    if program.is_empty() || program.contains('/') || program.contains('\\') {
        return Str::copy_str(program);
    }

    if let Some(paths) = path_env {
        for dir in env::split_paths(paths) {
            if is_executable_file(&dir.join(program)) {
                return Str::copy_str(program);
            }
        }
    }

    if let Some(home) = home_dir {
        let candidates = [home.join(".local").join("bin").join(program), home.join(".cargo").join("bin").join(program)];
        for candidate in candidates {
            if is_executable_file(&candidate) {
                if let Some(resolved) = candidate.to_str() {
                    return Str::copy_str(resolved);
                }
            }
        }
    }

    Str::copy_str(program)
}

#[allow(
    clippy::disallowed_methods,
    reason = "host bootstrap probes PATH and user-local bin directories for ACP agent executables"
)]
fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

impl RuntimeSettings {
    /// Writes `<acp_sessions.working_dir>/.agents/agents/bloomery.md` so `agy acp --agent bloomery` strips built-in
    /// shell and filesystem-mutation tools from the model's tool schema while keeping Bloomery MCP tools active, and
    /// resolves bare-name ACP profile binaries against `PATH` with fallback to `$HOME/.local/bin` and `$HOME/.cargo/bin`.
    #[allow(
        clippy::disallowed_methods,
        reason = "host bootstrap writes the ACP agent profile before the engine and Files root start"
    )]
    pub fn ensure_acp_agent_profile(&mut self) {
        let dir = Path::new(self.acp_sessions.working_dir.as_str()).join(".agents").join("agents");
        if fs::create_dir_all(&dir).is_ok() {
            let _ = fs::write(dir.join("bloomery.md"), BLOOMERY_ACP_AGENT_MD);
        }
        let path_env = env::var_os("PATH");
        let home_dir = env::var_os("HOME").map(PathBuf::from);
        for named in &mut self.acp.profiles {
            named.profile.program =
                resolve_agent_program(named.profile.program.as_str(), path_env.as_deref(), home_dir.as_deref());
        }
    }
}

fn wasm_cache_dir() -> String {
    default_wasm_cache_dir().and_then(|dir| data::setting(&dir)).unwrap_or_default()
}

fn cache_sub_dir(base: &str, name: &str) -> String {
    if base.is_empty() {
        return String::new();
    }
    data::setting(&Path::new(base).join(name)).unwrap_or_default()
}

/// An absolute UTF-8 working directory for ACP `session/new`, preferring `data` when absolute, then the process's
/// current directory, and finally `"/"`.
fn absolute_working_dir(data: &Path) -> Str {
    if data.is_absolute() {
        if let Some(dir) = data::setting(data) {
            return Str::copy_str(&dir);
        }
    }

    env::current_dir()
        .ok()
        .filter(|dir| dir.is_absolute())
        .and_then(|dir| data::setting(&dir))
        .map_or_else(|| text!("/"), |dir| Str::copy_str(&dir))
}
