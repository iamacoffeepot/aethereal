//! Binary `.bloom` archive codec (`pack_bloom` / `unpack_bloom`) with magic framing, zlib compression, BLAKE3 digest
//! verification, and mode consistency enforcement.

use crate::manifest::{BloomManifest, BundleMode, ManifestError};
use aethereal_bloomery_tree::archive::{ArchiveError, TreeArchive, pack_archive, unpack_archive};
use aethereal_data::{Budget, DecodeError, Digest, EncodeError, Plain, from_bytes, to_bytes};
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;
use miniz_oxide::deflate::compress_to_vec_zlib;
use miniz_oxide::inflate::{TINFLStatus, decompress_to_vec_zlib_with_limit};

/// Eight-byte magic and format version prefix for `.bloom` files.
pub const MAGIC: &[u8; 8] = b"BLMBNDL\x01";

/// Default upper bound on uncompressed `.bloom` payload bytes when unpacking (256 MiB).
pub const DEFAULT_MAX_BLOOM_BYTES: usize = 256 << 20;

/// Zlib compression level used by [`pack_bloom`].
const COMPRESSION_LEVEL: u8 = 6;

/// One complete in-memory `.bloom` project bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BloomBundle {
    /// Self-describing project metadata and entry point.
    pub manifest: BloomManifest,
    /// Compiled `wasm32-unknown-unknown` guest module bytes, present in `Hybrid` and `PlayOnly` modes.
    pub wasm: Option<Vec<u8>>,
    /// BLAKE3 digest of [`Self::wasm`], verified on unpack.
    pub wasm_digest: Option<Digest>,
    /// Compressed directory tree snapshot of project source files, present in `Hybrid` and `SourceOnly` modes.
    pub source: Option<TreeArchive>,
}

/// Wire payload compressed after [`MAGIC`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.bundle.wire")]
struct WireBloomBundle {
    manifest: BloomManifest,
    wasm: Option<Vec<u8>>,
    wasm_digest: Option<Digest>,
    source_archive: Option<Vec<u8>>,
}

/// Why packing or unpacking a `.bloom` bundle failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BundleError {
    /// The input did not begin with [`MAGIC`].
    BadMagic,
    /// The uncompressed payload exceeded `max_bytes`.
    TooLarge { max_bytes: usize },
    /// Zlib decompression failed.
    Decompress,
    /// Manifest validation failed.
    Manifest(ManifestError),
    /// The bundle's `wasm` / `source` fields do not match `manifest.mode`.
    ModeMismatch { mode: BundleMode, has_wasm: bool, has_source: bool },
    /// The embedded `.wasm` bytes do not match `wasm_digest`.
    DigestMismatch { expected: Digest, actual: Digest },
    /// Embedded `TreeArchive` packing or unpacking failed.
    Archive(ArchiveError),
    /// ADR-0002 wire encoding failed.
    Encode(EncodeError),
    /// ADR-0002 wire decoding failed.
    Decode(DecodeError),
}

impl fmt::Display for BundleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadMagic => f.write_str("not a .bloom bundle (bad magic header)"),
            Self::TooLarge { max_bytes } => write!(f, ".bloom bundle exceeds {max_bytes} uncompressed bytes"),
            Self::Decompress => f.write_str("failed to decompress .bloom payload"),
            Self::Manifest(why) => write!(f, "invalid .bloom manifest: {why}"),
            Self::ModeMismatch { mode, has_wasm, has_source } => {
                write!(f, ".bloom mode '{mode}' does not match payloads (has_wasm={has_wasm}, has_source={has_source})")
            }
            Self::DigestMismatch { expected, actual } => {
                write!(f, ".bloom wasm digest mismatch (expected {expected:?}, got {actual:?})")
            }
            Self::Archive(why) => write!(f, "invalid embedded source archive: {why}"),
            Self::Encode(why) => write!(f, "failed to encode .bloom bundle: {why}"),
            Self::Decode(why) => write!(f, "failed to decode .bloom bundle: {why}"),
        }
    }
}

impl Error for BundleError {}

impl From<ManifestError> for BundleError {
    fn from(error: ManifestError) -> Self {
        Self::Manifest(error)
    }
}

impl From<ArchiveError> for BundleError {
    fn from(error: ArchiveError) -> Self {
        Self::Archive(error)
    }
}

impl BloomBundle {
    /// Constructs a hybrid bundle carrying both compiled `.wasm` bytes and an editable `source` tree.
    #[must_use]
    pub fn hybrid(mut manifest: BloomManifest, wasm: Vec<u8>, source: TreeArchive) -> Self {
        manifest.mode = BundleMode::Hybrid;
        let digest = Digest::of(&wasm);
        Self { manifest, wasm: Some(wasm), wasm_digest: Some(digest), source: Some(source) }
    }

    /// Constructs a play-only bundle carrying compiled `.wasm` bytes without source.
    #[must_use]
    pub fn play_only(mut manifest: BloomManifest, wasm: Vec<u8>) -> Self {
        manifest.mode = BundleMode::PlayOnly;
        let digest = Digest::of(&wasm);
        Self { manifest, wasm: Some(wasm), wasm_digest: Some(digest), source: None }
    }

    /// Constructs a source-only bundle carrying a `TreeArchive` without prebuilt `.wasm`.
    #[must_use]
    pub fn source_only(mut manifest: BloomManifest, source: TreeArchive) -> Self {
        manifest.mode = BundleMode::SourceOnly;
        Self { manifest, wasm: None, wasm_digest: None, source: Some(source) }
    }

    /// Validates the manifest, payload mode consistency, and `.wasm` BLAKE3 digest.
    ///
    /// # Errors
    ///
    /// Returns [`BundleError`] when any invariant is violated.
    pub fn validate(&self) -> Result<(), BundleError> {
        self.manifest.validate()?;
        let has_wasm = self.wasm.is_some();
        let has_source = self.source.is_some();
        let consistent = match self.manifest.mode {
            BundleMode::Hybrid => has_wasm && has_source,
            BundleMode::PlayOnly => has_wasm && !has_source,
            BundleMode::SourceOnly => !has_wasm && has_source,
        };
        if !consistent {
            return Err(BundleError::ModeMismatch { mode: self.manifest.mode, has_wasm, has_source });
        }
        match (&self.wasm, self.wasm_digest) {
            (Some(wasm), Some(expected)) => {
                let actual = Digest::of(wasm);
                if actual != expected {
                    return Err(BundleError::DigestMismatch { expected, actual });
                }
            }
            (Some(_), None) | (None, Some(_)) => {
                return Err(BundleError::ModeMismatch { mode: self.manifest.mode, has_wasm, has_source });
            }
            (None, None) => {}
        }

        Ok(())
    }
}

/// Validates and packs `bundle` into `.bloom` bytes (`MAGIC` + zlib-compressed ADR-0002 wire payload).
///
/// # Errors
///
/// Returns [`BundleError`] if validation, source archive packing, or wire encoding fails.
pub fn pack_bloom(bundle: &BloomBundle) -> Result<Vec<u8>, BundleError> {
    bundle.validate()?;
    let source_archive = match &bundle.source {
        Some(tree) => Some(pack_archive(tree)?),
        None => None,
    };
    let wire = WireBloomBundle {
        manifest: bundle.manifest.clone(),
        wasm: bundle.wasm.clone(),
        wasm_digest: bundle.wasm_digest,
        source_archive,
    };
    let encoded = to_bytes(&wire).map_err(BundleError::Encode)?;
    let compressed = compress_to_vec_zlib(&encoded, COMPRESSION_LEVEL);
    let mut output = Vec::with_capacity(MAGIC.len() + compressed.len());
    output.extend_from_slice(MAGIC);
    output.extend_from_slice(&compressed);

    Ok(output)
}

/// Unpacks and validates a `.bloom` bundle from `bytes`, refusing any payload whose uncompressed size exceeds
/// `max_uncompressed_bytes`.
///
/// # Errors
///
/// Returns [`BundleError`] on bad magic, size overflow, decompression failure, malformed wire data, or failed
/// manifest/digest validation.
pub fn unpack_bloom(bytes: &[u8], max_uncompressed_bytes: usize) -> Result<BloomBundle, BundleError> {
    let Some(payload) = bytes.strip_prefix(MAGIC) else {
        return Err(BundleError::BadMagic);
    };
    let decompressed =
        decompress_to_vec_zlib_with_limit(payload, max_uncompressed_bytes).map_err(|error| match error.status {
            TINFLStatus::HasMoreOutput => BundleError::TooLarge { max_bytes: max_uncompressed_bytes },
            _ => BundleError::Decompress,
        })?;
    let mut budget = Budget::new(max_uncompressed_bytes);
    let wire: WireBloomBundle = from_bytes(&decompressed, &mut budget).map_err(BundleError::Decode)?;
    let source = match wire.source_archive {
        Some(archive_bytes) => Some(unpack_archive(&archive_bytes, max_uncompressed_bytes)?),
        None => None,
    };
    let bundle = BloomBundle { manifest: wire.manifest, wasm: wire.wasm, wasm_digest: wire.wasm_digest, source };
    bundle.validate()?;

    Ok(bundle)
}
