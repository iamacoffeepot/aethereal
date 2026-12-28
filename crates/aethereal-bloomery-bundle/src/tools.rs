//! Typed tool inputs and outputs for inspecting, importing, and exporting `.bloom` project bundles.
//!
//! Shared cleanly between native runtime tool workers (`aethereal-chassis-bloomery`) and `wasm32` UI guests
//! (`aethereal-bloomery-desk`).

use crate::{BloomInspection, BundleMode};
use aethereal_bloomery_journal::{HeadRef, ProjectId};
use aethereal_data::{KindName, Plain, Str};
use aethereal_tools::ToolSpec;

/// Inspects a `.bloom` file on disk without compiling or executing any WebAssembly code.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.bundle.tool.inspect")]
pub struct InspectBloom {
    /// Filesystem path to the `.bloom` file.
    #[flag(position)]
    pub path: Str,
}

impl ToolSpec for InspectBloom {
    const NAME: &'static str = "inspect_bloom";
    const DOC: &'static str = "Statically validates a .bloom file on disk without executing any code and returns its \
                               manifest, payload sizes, declared actors, and compiler-enforced host capabilities.";
    type Input = Self;
    type Output = BloomInspection;
}

/// Imports a `.bloom` file into Bloomery: validates its `.wasm` and capabilities, publishes and pins its entry screen
/// on `CorkBoard`, activates it on `StageBus` when requested, and imports its editable source tree onto `project/<id>`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.bundle.tool.import")]
pub struct ImportBloom {
    /// Filesystem path to the `.bloom` file.
    #[flag(position)]
    pub path: Str,
    /// When true, switches the foreground stage on `StageBus` to the imported project's pin after pinning.
    #[flag(short = 'a')]
    pub activate: bool,
}

/// Result returned by [`ImportBloom`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.bundle.tool.import_outcome")]
pub struct ImportBloomOutcome {
    /// Project slug from the bundle manifest.
    pub id: Str,
    /// Human-readable project title from the bundle manifest.
    pub title: Str,
    /// Mode carried by the bundle (`hybrid`, `play-only`, or `source-only`).
    pub mode: BundleMode,
    /// Stable isolated project stage identifier assigned on import.
    pub stage: ProjectId,
    /// Entry actor `KindName` declared by the bundle.
    pub actor_kind: KindName,
    /// Typed journal branch created when the bundle carried source files, or `None` when play-only.
    pub branch: Option<HeadRef>,
    /// Whether the bundle's `.wasm` screen was published to `Library` and pinned on `CorkBoard`.
    pub pinned: bool,
    /// Whether the bundle's `TreeArchive` source tree was committed to `Journal`.
    pub source_imported: bool,
    /// Static capability and manifest inspection summary for the imported bundle.
    pub inspection: BloomInspection,
}

impl ToolSpec for ImportBloom {
    const NAME: &'static str = "import_bloom";
    const DOC: &'static str = "Validates and imports a .bloom project bundle: publishes and pins its compiled .wasm \
                               screen onto CorkBoard (if present) and commits its editable source tree onto journal \
                               branch project/<id> (if present).";
    type Input = Self;
    type Output = ImportBloomOutcome;
}

/// Exports a project directory (containing `bloom.toml`) or a built-in bundled screen into a portable `.bloom` file.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.bundle.tool.export")]
pub struct ExportBloom {
    /// Project directory containing `bloom.toml` and source files, or empty to export a built-in screen in Play-Only mode.
    #[flag(position)]
    pub project_dir: Str,
    /// Destination `.bloom` file path (bare filenames resolve inside Bloomery's exports directory).
    #[flag(position)]
    pub output_path: Str,
    /// Optional explicit path to a compiled `wasm32-unknown-unknown` `.wasm` module.
    #[flag(short = 'w')]
    pub wasm_path: Option<Str>,
    /// Optional built-in bundled screen name (`"pong"`, `"sandbox"`, `"scratchpad"`, `"void"`, `"desk"`) to embed
    /// when `wasm_path` is omitted.
    #[flag(short = 'b')]
    pub builtin_screen: Option<Str>,
    /// Optional mode override (`"hybrid"`, `"play-only"`, `"source-only"`).
    #[flag(short = 'm')]
    pub mode: Option<Str>,
}

/// Result returned by [`ExportBloom`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.bundle.tool.export_outcome")]
pub struct ExportBloomOutcome {
    /// Resolved destination `.bloom` file path written on disk.
    pub path: Str,
    /// Compressed `.bloom` file size in bytes.
    pub compressed_bytes: u64,
    /// Mode written into the bundle.
    pub mode: BundleMode,
    /// Compiled `.wasm` payload size in bytes (`0` for `SourceOnly`).
    pub wasm_bytes: u64,
    /// Number of source files packed into the bundle (`0` for `PlayOnly`).
    pub source_file_count: u32,
}

impl ToolSpec for ExportBloom {
    const NAME: &'static str = "export_bloom";
    const DOC: &'static str = "Packs a Bloomery project directory (with bloom.toml) or built-in screen into a \
                               portable .bloom bundle file on disk.";
    type Input = Self;
    type Output = ExportBloomOutcome;
}
