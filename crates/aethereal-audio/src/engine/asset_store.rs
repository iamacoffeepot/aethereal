//! Host service for loading multi-sample instruments and convolution reverb impulse responses (ADR-0034, ADR-0073 §5).
//!
//! Actors never touch the host filesystem directly. Instead, `Audio` runs off-thread compute jobs that query
//! [`AudioAssetStore`] from [`Services`](aethereal_actor::Services). [`MemoryAudioAssetStore`] serves in-memory
//! fixtures on both native and `wasm32` hosts, while [`FsAudioAssetStore`] reads validated asset directories on native
//! hosts.

use crate::ids::AssetKey;
use aethereal_actor::SendServiceFuture;
use aethereal_data::Str;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;
#[cfg(not(target_arch = "wasm32"))]
use {
    aethereal_data::text,
    alloc::format,
    std::fs,
    std::io,
    std::path::{Path, PathBuf},
};

/// Failure returned by [`AudioAssetStore`] operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssetStoreError {
    /// Requested asset key or referenced sample file does not exist in the store.
    Missing,
    /// Asset key or relative sample path is empty, absolute, or attempts directory traversal.
    InvalidKey,
    /// Underlying host storage or I/O error.
    Io(Str),
}

impl fmt::Display for AssetStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => f.write_str("audio asset not found"),
            Self::InvalidKey => f.write_str("invalid audio asset key or relative path"),
            Self::Io(detail) => write!(f, "audio asset store I/O error: {detail}"),
        }
    }
}

impl Error for AssetStoreError {}

/// Host service providing read-only access to studio instrument libraries and reverb impulse responses (ADR-0073 §5).
///
/// Hosts register an implementation via `Service::<dyn AudioAssetStore>::of(...)` so compute jobs can load SFZ
/// manifests, sample WAVs, and reverb IRs off the actor turn thread without exposing host filesystem paths to actors.
pub trait AudioAssetStore: Send + Sync + 'static {
    /// Reads the SFZ manifest bytes for the instrument identified by `asset`.
    fn read_instrument_manifest(&self, asset: &AssetKey) -> SendServiceFuture<'_, Result<Vec<u8>, AssetStoreError>>;

    /// Reads one sample file at `relative_path` inside the instrument identified by `asset`.
    fn read_instrument_file(
        &self,
        asset: &AssetKey,
        relative_path: &str,
    ) -> SendServiceFuture<'_, Result<Vec<u8>, AssetStoreError>>;

    /// Reads the RIFF/WAVE impulse response bytes for the reverb identified by `asset`.
    fn read_reverb_ir(&self, asset: &AssetKey) -> SendServiceFuture<'_, Result<Vec<u8>, AssetStoreError>>;
}

/// Validates that `input` is a safe relative slash-delimited asset key or sample path and returns its segments.
///
/// Rejects empty strings, null bytes, backslashes, leading or trailing `/`, empty segments (`//`), `.` and `..`
/// traversal segments, and Windows drive prefixes such as `C:`.
pub fn validate_relative_path(input: &str) -> Result<Vec<&str>, AssetStoreError> {
    if input.is_empty() || input.contains('\0') || input.contains('\\') {
        return Err(AssetStoreError::InvalidKey);
    }

    if input.starts_with('/') || input.ends_with('/') {
        return Err(AssetStoreError::InvalidKey);
    }

    if has_drive_prefix(input) {
        return Err(AssetStoreError::InvalidKey);
    }

    let mut segments = Vec::new();
    for segment in input.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." || has_drive_prefix(segment) {
            return Err(AssetStoreError::InvalidKey);
        }
        segments.push(segment);
    }

    if segments.is_empty() {
        return Err(AssetStoreError::InvalidKey);
    }

    Ok(segments)
}

fn has_drive_prefix(segment: &str) -> bool {
    let bytes = segment.as_bytes();

    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// Stored instrument entry inside [`MemoryAudioAssetStore`].
#[derive(Debug, Clone)]
struct MemoryInstrument {
    manifest: Vec<u8>,
    files: BTreeMap<Str, Vec<u8>>,
}

/// In-memory [`AudioAssetStore`] backed by `BTreeMap`s, suitable for deterministic tests and `wasm32` hosts.
#[derive(Debug, Default, Clone)]
pub struct MemoryAudioAssetStore {
    instruments: BTreeMap<AssetKey, MemoryInstrument>,
    reverbs: BTreeMap<AssetKey, Vec<u8>>,
}

impl MemoryAudioAssetStore {
    /// Creates an empty in-memory audio asset store.
    #[must_use]
    pub const fn new() -> Self {
        Self { instruments: BTreeMap::new(), reverbs: BTreeMap::new() }
    }

    /// Inserts an instrument manifest and its relative sample files into this store.
    pub fn insert_instrument(&mut self, asset: AssetKey, sfz_bytes: impl Into<Vec<u8>>, files: BTreeMap<Str, Vec<u8>>) {
        self.instruments.insert(asset, MemoryInstrument { manifest: sfz_bytes.into(), files });
    }

    /// Returns this store with an instrument manifest and its relative sample files inserted.
    #[must_use]
    pub fn with_instrument(
        mut self,
        asset: AssetKey,
        sfz_bytes: impl Into<Vec<u8>>,
        files: BTreeMap<Str, Vec<u8>>,
    ) -> Self {
        self.insert_instrument(asset, sfz_bytes, files);

        self
    }

    /// Inserts a stereo convolution reverb impulse response WAV into this store.
    pub fn insert_reverb_ir(&mut self, asset: AssetKey, wav_bytes: impl Into<Vec<u8>>) {
        self.reverbs.insert(asset, wav_bytes.into());
    }

    /// Returns this store with a stereo convolution reverb impulse response WAV inserted.
    #[must_use]
    pub fn with_reverb_ir(mut self, asset: AssetKey, wav_bytes: impl Into<Vec<u8>>) -> Self {
        self.insert_reverb_ir(asset, wav_bytes);

        self
    }
}

impl AudioAssetStore for MemoryAudioAssetStore {
    fn read_instrument_manifest(&self, asset: &AssetKey) -> SendServiceFuture<'_, Result<Vec<u8>, AssetStoreError>> {
        if let Err(error) = validate_relative_path(asset.as_str()) {
            return SendServiceFuture::ready(Err(error));
        }

        let result = self.instruments.get(asset).map(|entry| entry.manifest.clone()).ok_or(AssetStoreError::Missing);

        SendServiceFuture::ready(result)
    }

    fn read_instrument_file(
        &self,
        asset: &AssetKey,
        relative_path: &str,
    ) -> SendServiceFuture<'_, Result<Vec<u8>, AssetStoreError>> {
        if let Err(error) = validate_relative_path(asset.as_str()) {
            return SendServiceFuture::ready(Err(error));
        }
        if let Err(error) = validate_relative_path(relative_path) {
            return SendServiceFuture::ready(Err(error));
        }

        let result = self
            .instruments
            .get(asset)
            .and_then(|entry| entry.files.get(relative_path))
            .cloned()
            .ok_or(AssetStoreError::Missing);

        SendServiceFuture::ready(result)
    }

    fn read_reverb_ir(&self, asset: &AssetKey) -> SendServiceFuture<'_, Result<Vec<u8>, AssetStoreError>> {
        if let Err(error) = validate_relative_path(asset.as_str()) {
            return SendServiceFuture::ready(Err(error));
        }

        let result = self.reverbs.get(asset).cloned().ok_or(AssetStoreError::Missing);

        SendServiceFuture::ready(result)
    }
}

/// Filesystem-backed [`AudioAssetStore`] for native hosts (ADR-0073 §5).
///
/// Resolves instrument manifests at `<root>/instruments/<key>/instrument.sfz` or `<root>/instruments/<key>.sfz`,
/// instrument sample files relative to the instrument directory, and reverb impulse responses at
/// `<root>/reverbs/<key>.wav` or `<root>/reverbs/<key>/ir.wav`, rejecting any key or path traversal outside `root`.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone)]
pub struct FsAudioAssetStore {
    root: PathBuf,
}

#[cfg(not(target_arch = "wasm32"))]
impl FsAudioAssetStore {
    /// Creates a filesystem-backed audio asset store rooted at `root`.
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Returns the root directory of this asset store.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl AudioAssetStore for FsAudioAssetStore {
    fn read_instrument_manifest(&self, asset: &AssetKey) -> SendServiceFuture<'_, Result<Vec<u8>, AssetStoreError>> {
        let segments = match validate_relative_path(asset.as_str()) {
            Ok(segments) => segments,
            Err(error) => return SendServiceFuture::ready(Err(error)),
        };

        let instruments_root = self.root.join("instruments");
        let dir_manifest = join_segments(&instruments_root, &segments).join("instrument.sfz");
        match read_file_bytes(&dir_manifest) {
            Ok(bytes) => SendServiceFuture::ready(Ok(bytes)),
            Err(AssetStoreError::Missing) => {
                let file_manifest = join_with_suffix(&instruments_root, &segments, ".sfz");
                SendServiceFuture::ready(read_file_bytes(&file_manifest))
            }
            Err(error) => SendServiceFuture::ready(Err(error)),
        }
    }

    fn read_instrument_file(
        &self,
        asset: &AssetKey,
        relative_path: &str,
    ) -> SendServiceFuture<'_, Result<Vec<u8>, AssetStoreError>> {
        let key_segments = match validate_relative_path(asset.as_str()) {
            Ok(segments) => segments,
            Err(error) => return SendServiceFuture::ready(Err(error)),
        };
        let file_segments = match validate_relative_path(relative_path) {
            Ok(segments) => segments,
            Err(error) => return SendServiceFuture::ready(Err(error)),
        };

        let instruments_root = self.root.join("instruments");
        let dir_candidate = join_segments(&join_segments(&instruments_root, &key_segments), &file_segments);
        match read_file_bytes(&dir_candidate) {
            Ok(bytes) => SendServiceFuture::ready(Ok(bytes)),
            Err(AssetStoreError::Missing) => {
                let sibling_manifest = join_with_suffix(&instruments_root, &key_segments, ".sfz");
                if is_existing_file(&sibling_manifest) {
                    let parent_segments = &key_segments[..key_segments.len().saturating_sub(1)];
                    let sibling_candidate =
                        join_segments(&join_segments(&instruments_root, parent_segments), &file_segments);
                    SendServiceFuture::ready(read_file_bytes(&sibling_candidate))
                } else {
                    SendServiceFuture::ready(Err(AssetStoreError::Missing))
                }
            }
            Err(error) => SendServiceFuture::ready(Err(error)),
        }
    }

    fn read_reverb_ir(&self, asset: &AssetKey) -> SendServiceFuture<'_, Result<Vec<u8>, AssetStoreError>> {
        let segments = match validate_relative_path(asset.as_str()) {
            Ok(segments) => segments,
            Err(error) => return SendServiceFuture::ready(Err(error)),
        };

        let reverbs_root = self.root.join("reverbs");
        let file_candidate = join_with_suffix(&reverbs_root, &segments, ".wav");
        match read_file_bytes(&file_candidate) {
            Ok(bytes) => SendServiceFuture::ready(Ok(bytes)),
            Err(AssetStoreError::Missing) => {
                let dir_candidate = join_segments(&reverbs_root, &segments).join("ir.wav");
                SendServiceFuture::ready(read_file_bytes(&dir_candidate))
            }
            Err(error) => SendServiceFuture::ready(Err(error)),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn join_segments(base: &Path, segments: &[&str]) -> PathBuf {
    let mut path = base.to_path_buf();
    for segment in segments {
        path.push(segment);
    }

    path
}

#[cfg(not(target_arch = "wasm32"))]
fn join_with_suffix(base: &Path, segments: &[&str], suffix: &str) -> PathBuf {
    let mut path = base.to_path_buf();
    if let Some((last, prefix)) = segments.split_last() {
        for segment in prefix {
            path.push(segment);
        }
        path.push(format!("{last}{suffix}"));
    }

    path
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(
    clippy::disallowed_methods,
    reason = "native FsAudioAssetStore host service reads audio assets off-thread (ADR-0073 §5)"
)]
fn read_file_bytes(path: &Path) -> Result<Vec<u8>, AssetStoreError> {
    fs::read(path).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            AssetStoreError::Missing
        } else {
            AssetStoreError::Io(text!("{error}"))
        }
    })
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(
    clippy::disallowed_methods,
    reason = "native FsAudioAssetStore host service checks manifest layout off-thread (ADR-0073 §5)"
)]
fn is_existing_file(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
}
