//! Static `.wasm` verification and compiler-enforced capability auditing for `.bloom` bundles.
//!
//! The `Plain` inspection result types compile everywhere (including `wasm32` UI guests). The actual static WASM
//! parser and validator live behind the `inspect` feature so native hosts can audit any untrusted `.bloom` file before
//! Wasmtime compiles or executes a single instruction.

use crate::manifest::BloomManifest;
use aethereal_data::{Digest, KindName, Plain, Str};
use alloc::vec::Vec;

#[cfg(feature = "inspect")]
use crate::archive::BloomBundle;
#[cfg(feature = "inspect")]
use aethereal_actor::{ABI_SECTION, GUEST_ABI_HASH, GUEST_EXPORTS, Unfit, guest_abi_hash, section};
#[cfg(feature = "inspect")]
use aethereal_bloomery_tree::archive::ArchiveEntry;
#[cfg(feature = "inspect")]
use aethereal_data::Budget;
#[cfg(feature = "inspect")]
use alloc::collections::BTreeSet;
#[cfg(feature = "inspect")]
use core::error::Error;
#[cfg(feature = "inspect")]
use core::fmt;

/// Risk classification of a host root or capability declared in a guest's `aethereal.declared` section.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Plain)]
#[kind(name = "bloomery.bundle.capability_tier")]
pub enum CapabilityTier {
    /// Standard sandboxed UI, rendering, audio playback, window input, timing, and stage-bus roots.
    Standard,
    /// Elevated host capabilities (filesystem, journal, network, secrets, processes, library, ACP/MCP).
    Elevated,
}

/// One host root dependency extracted directly from a guest's compiled `aethereal.declared` section.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.bundle.declared_capability")]
pub struct DeclaredCapability {
    /// Root actor `KindName` the guest depends on (e.g. `aether.render` or `aether.http`).
    pub root_kind: KindName,
    /// Human-readable capability label for UI review sheets and CLI output.
    pub label: Str,
    /// Risk tier shown to the user before running the bundle.
    pub tier: CapabilityTier,
}

/// Summary of one actor type declared inside a bundle's compiled `.wasm` module.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.bundle.declared_actor")]
pub struct DeclaredActor {
    /// Actor `KindName` declared by the guest.
    pub name: KindName,
    /// Number of declared host dependencies on this actor.
    pub dependency_count: u32,
    /// Number of declared mail/stage handlers on this actor.
    pub handler_count: u32,
}

/// Complete pre-run inspection report for a `.bloom` bundle, suitable for both CLI display and Desk UI review modals.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.bundle.inspection")]
pub struct BloomInspection {
    /// Validated manifest carried by the bundle.
    pub manifest: BloomManifest,
    /// Byte size of the compiled `.wasm` module (`0` for `SourceOnly`).
    pub wasm_bytes: u64,
    /// BLAKE3 digest of the compiled `.wasm` module when present.
    pub wasm_digest: Option<Digest>,
    /// Number of files in the embedded `TreeArchive` (`0` for `PlayOnly`).
    pub source_file_count: u32,
    /// Total uncompressed bytes of source files in the embedded `TreeArchive`.
    pub source_bytes: u64,
    /// Actor types decoded from the `.wasm` module's `aethereal.declared` section.
    pub declared_actors: Vec<DeclaredActor>,
    /// Deduplicated host capabilities extracted from every actor's `depends` paths.
    pub capabilities: Vec<DeclaredCapability>,
    /// Whether any declared capability is [`CapabilityTier::Elevated`].
    pub has_elevated_capabilities: bool,
}

/// Why static `.wasm` or `.bloom` inspection failed.
#[cfg(feature = "inspect")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InspectError {
    /// The bytes failed WebAssembly binary validation.
    InvalidWasm(Str),
    /// The module was built against another guest ABI than this host's: `guest` is the hash its `aethereal.abi` custom
    /// section holds, none when the section is missing or holds no hash.
    AbiMismatch { guest: Option<u64>, host: u64 },
    /// The module does not carry an `aethereal.declared` custom section.
    MissingDeclaredSection,
    /// The `aethereal.declared` custom section could not be decoded or failed layout verification.
    InvalidDeclaredSection(Str),
    /// A required Aethereal guest ABI export is missing from the module.
    MissingExport(&'static str),
    /// The manifest's `entry.actor_kind` is not declared by the bundled `.wasm` module.
    MissingEntryActor { expected: KindName },
}

#[cfg(feature = "inspect")]
impl fmt::Display for InspectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidWasm(detail) => write!(f, "invalid WebAssembly module: {detail}"),
            Self::AbiMismatch { guest, host } => {
                fmt::Display::fmt(&Unfit::AbiMismatch { guest: *guest, host: *host }, f)
            }
            Self::MissingDeclaredSection => f.write_str("guest module lacks required 'aethereal.declared' section"),
            Self::InvalidDeclaredSection(detail) => write!(f, "invalid 'aethereal.declared' section: {detail}"),
            Self::MissingExport(name) => write!(f, "guest module is missing required export '{name}'"),
            Self::MissingEntryActor { expected } => {
                write!(f, "manifest entry actor '{expected}' is not declared by the bundled .wasm module")
            }
        }
    }
}

#[cfg(feature = "inspect")]
impl Error for InspectError {}

/// Statically validates `wasm` bytes without instantiating Wasmtime, checking the guest ABI it was built against and
/// its required exports, and decoding every actor and host capability from the `aethereal.declared` custom section.
///
/// # Errors
///
/// Returns [`InspectError`] if the bytes are not valid WebAssembly, were built against another guest ABI, miss
/// a required export, or have a missing or malformed `aethereal.declared` section.
#[cfg(feature = "inspect")]
pub fn inspect_wasm(wasm: &[u8]) -> Result<(Vec<DeclaredActor>, Vec<DeclaredCapability>), InspectError> {
    wasmparser::Validator::new()
        .validate_all(wasm)
        .map_err(|error| InspectError::InvalidWasm(Str::from_args(format_args!("{error}"))))?;

    let mut abi_bytes: Option<&[u8]> = None;
    let mut declared_bytes: Option<&[u8]> = None;
    let mut exports: BTreeSet<&str> = BTreeSet::new();
    for payload in wasmparser::Parser::new(0).parse_all(wasm) {
        let payload = payload.map_err(|error| InspectError::InvalidWasm(Str::from_args(format_args!("{error}"))))?;
        match payload {
            wasmparser::Payload::CustomSection(custom) if custom.name() == ABI_SECTION => {
                // The first, as the host that runs the module reads it.
                abi_bytes.get_or_insert_with(|| custom.data());
            }
            wasmparser::Payload::CustomSection(custom) if custom.name() == section::NAME => {
                declared_bytes = Some(custom.data());
            }
            wasmparser::Payload::ExportSection(reader) => {
                for export in reader {
                    let export =
                        export.map_err(|error| InspectError::InvalidWasm(Str::from_args(format_args!("{error}"))))?;
                    exports.insert(export.name);
                }
            }
            _ => {}
        }
    }

    // Before the exports and the declaration, which a module of another ABI may state otherwise.
    let guest = guest_abi_hash(abi_bytes);
    if guest != Some(GUEST_ABI_HASH) {
        return Err(InspectError::AbiMismatch { guest, host: GUEST_ABI_HASH });
    }

    for &required in GUEST_EXPORTS {
        if !exports.contains(required) {
            return Err(InspectError::MissingExport(required));
        }
    }

    let raw_section = declared_bytes.ok_or(InspectError::MissingDeclaredSection)?;
    let mut budget = Budget::new(1 << 20);
    let made = section::read(raw_section, &mut budget)
        .map_err(|error| InspectError::InvalidDeclaredSection(Str::from_args(format_args!("{error:?}"))))?;

    let mut actors = Vec::with_capacity(made.len());
    let mut seen_roots: BTreeSet<KindName> = BTreeSet::new();
    for actor in &made {
        actors.push(DeclaredActor {
            name: actor.name.clone(),
            dependency_count: u32::try_from(actor.depends.len()).unwrap_or(u32::MAX),
            handler_count: u32::try_from(actor.handlers.len()).unwrap_or(u32::MAX),
        });
        for depended in &actor.depends {
            // `above` runs up to the root; the outermost segment is the host root kind.
            let root = depended.above.last().map_or(&depended.last.name, |segment| &segment.name);
            seen_roots.insert(root.clone());
        }
    }

    let mut capabilities: Vec<DeclaredCapability> = seen_roots.into_iter().map(classify_capability).collect();
    // Surface elevated capabilities first so users notice them immediately in review sheets and CLI output.
    capabilities.sort_by(|left, right| {
        right.tier.cmp(&left.tier).then_with(|| left.root_kind.as_str().cmp(right.root_kind.as_str()))
    });

    Ok((actors, capabilities))
}

/// Statically inspects a validated [`BloomBundle`], auditing its embedded `.wasm` module (when present) and verifying
/// that `manifest.entry.actor_kind` is declared.
///
/// # Errors
///
/// Returns [`InspectError`] if the embedded `.wasm` module is invalid or does not declare `manifest.entry.actor_kind`.
#[cfg(feature = "inspect")]
pub fn inspect_bloom(bundle: &BloomBundle) -> Result<BloomInspection, InspectError> {
    let (wasm_bytes, wasm_digest, declared_actors, capabilities) = match &bundle.wasm {
        Some(wasm) => {
            let (actors, capabilities) = inspect_wasm(wasm)?;
            let has_entry = actors.iter().any(|actor| actor.name == bundle.manifest.entry.actor_kind);
            if !has_entry {
                return Err(InspectError::MissingEntryActor { expected: bundle.manifest.entry.actor_kind.clone() });
            }
            let bytes = u64::try_from(wasm.len()).unwrap_or(u64::MAX);
            (bytes, Some(Digest::of(wasm)), actors, capabilities)
        }
        None => (0, None, Vec::new(), Vec::new()),
    };

    let (source_file_count, source_bytes) = bundle.source.as_ref().map_or((0, 0), |tree| {
        let count = u32::try_from(tree.entries.len()).unwrap_or(u32::MAX);
        let total: u64 = tree
            .entries
            .values()
            .map(|entry| match entry {
                ArchiveEntry::File(data) | ArchiveEntry::Executable(data) => {
                    u64::try_from(data.len()).unwrap_or(u64::MAX)
                }
                ArchiveEntry::Symlink(target) => u64::try_from(target.as_str().len()).unwrap_or(u64::MAX),
                ArchiveEntry::Link(link) => {
                    let path_len = link.source_path.as_ref().map_or(0, |path| path.len());
                    u64::try_from(link.head.as_str().len() + path_len).unwrap_or(u64::MAX)
                }
            })
            .sum();
        (count, total)
    });

    let has_elevated_capabilities = capabilities.iter().any(|cap| cap.tier == CapabilityTier::Elevated);

    Ok(BloomInspection {
        manifest: bundle.manifest.clone(),
        wasm_bytes,
        wasm_digest,
        source_file_count,
        source_bytes,
        declared_actors,
        capabilities,
        has_elevated_capabilities,
    })
}

/// Maps a declared host root `KindName` into a human-readable label and risk tier.
#[cfg(feature = "inspect")]
fn classify_capability(root_kind: KindName) -> DeclaredCapability {
    let name = root_kind.as_str();
    let (label, tier) = match name {
        "aether.render" => ("Renderer (2D/3D GPU drawing)", CapabilityTier::Standard),
        "aether.audio" => ("Audio playback & synthesis", CapabilityTier::Standard),
        "aether.window" | "aether.windows" => ("Window & input events", CapabilityTier::Standard),
        "aether.pace" | "aether.pacer" => ("Frame clock & pacing", CapabilityTier::Standard),
        "aether.ui.cork_board" => ("CorkBoard screen hosting", CapabilityTier::Standard),
        "bloomery.stage.bus" => ("StageBus project coordination", CapabilityTier::Standard),
        "aether.files" => ("Host filesystem access", CapabilityTier::Elevated),
        "aether.http" => ("Outbound HTTP requests", CapabilityTier::Elevated),
        "aether.tcp" | "aether.tls" => ("Raw network sockets (TCP/TLS)", CapabilityTier::Elevated),
        "aether.secrets" => ("Secrets vault access", CapabilityTier::Elevated),
        "aether.process" | "aether.processes" => ("Host subprocess execution", CapabilityTier::Elevated),
        "aether.library" => ("Dynamic code publication (Library)", CapabilityTier::Elevated),
        "aether.link" => ("Hub federation link", CapabilityTier::Elevated),
        "aether.tools" => ("Host tool invocation", CapabilityTier::Elevated),
        "aether.mcp" | "aether.acp" => ("Agent & MCP tool bridge", CapabilityTier::Elevated),
        _ if name.starts_with("bloomery.journal") => ("Bloomery journal access", CapabilityTier::Elevated),
        _ if name.starts_with("aether.wasi") => ("WASI execution", CapabilityTier::Elevated),
        _ => ("Custom host root", CapabilityTier::Elevated),
    };

    DeclaredCapability { root_kind, label: Str::from_static(label), tier }
}
