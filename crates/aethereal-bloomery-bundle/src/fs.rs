//! Host filesystem helpers for reading/writing `.bloom` files and packing/materializing `bloom.toml` project folders
//! (behind the `fs` feature).

#![allow(clippy::disallowed_methods, reason = "host filesystem bundle packaging runs outside actor turns")]

use crate::archive::{BloomBundle, BundleError, DEFAULT_MAX_BLOOM_BYTES, pack_bloom, unpack_bloom};
use crate::manifest::{
    BloomEntry, BloomLayer, BloomManifest, BloomVersion, BundleMode, CURRENT_FORMAT_VERSION, ManifestError,
};
use aethereal_bloomery_tree::archive::{
    ArchiveError, default_workspace_filter, materialize_archive, snapshot_directory,
};
use aethereal_data::{KindName, Str};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;
use std::fs;
use std::io;
use std::path::Path;

/// Default filename for a project's human-editable Bloomery bundle manifest.
pub const BLOOM_TOML_NAME: &str = "bloom.toml";

/// Why a host filesystem `.bloom` operation failed.
#[derive(Debug)]
pub enum FsBundleError {
    /// Filesystem I/O failure.
    Io(io::Error),
    /// `bloom.toml` syntax or missing-field error.
    Toml(String),
    /// Manifest validation error.
    Manifest(ManifestError),
    /// `.bloom` bundle pack/unpack error.
    Bundle(BundleError),
    /// `TreeArchive` snapshotting or materialization error.
    Archive(ArchiveError),
}

impl fmt::Display for FsBundleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(why) => write!(f, "I/O error: {why}"),
            Self::Toml(why) => write!(f, "invalid {BLOOM_TOML_NAME}: {why}"),
            Self::Manifest(why) => write!(f, "invalid manifest: {why}"),
            Self::Bundle(why) => write!(f, "{why}"),
            Self::Archive(why) => write!(f, "{why}"),
        }
    }
}

impl Error for FsBundleError {}

impl From<io::Error> for FsBundleError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<ManifestError> for FsBundleError {
    fn from(error: ManifestError) -> Self {
        Self::Manifest(error)
    }
}

impl From<BundleError> for FsBundleError {
    fn from(error: BundleError) -> Self {
        Self::Bundle(error)
    }
}

impl From<ArchiveError> for FsBundleError {
    fn from(error: ArchiveError) -> Self {
        Self::Archive(error)
    }
}

/// Default source-tree filter for packing a `.bloom` project directory: extends [`default_workspace_filter`] by also
/// skipping `*.bloom` bundle outputs so packing a folder in place never embeds a previous bundle.
#[must_use]
pub fn default_bloom_source_filter(relative_path: &Path, is_directory: bool) -> bool {
    if !default_workspace_filter(relative_path, is_directory) {
        return false;
    }
    if !is_directory && relative_path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("bloom")) {
        return false;
    }

    true
}

/// Parses a `bloom.toml` document into a validated [`BloomManifest`].
///
/// # Errors
///
/// Returns [`FsBundleError::Toml`] on syntax or missing-field errors, or [`FsBundleError::Manifest`] on invalid field
/// values.
/// Reads a required string field from `table`.
fn required_str<'a>(table: &'a toml::Table, key: &str) -> Result<&'a str, FsBundleError> {
    table
        .get(key)
        .and_then(toml::Value::as_str)
        .ok_or_else(|| FsBundleError::Toml(format!("missing string field '{key}'")))
}

/// Reads an optional string field from `table`.
fn optional_str<'a>(table: &'a toml::Table, key: &str) -> Option<&'a str> {
    table.get(key).and_then(toml::Value::as_str)
}

pub fn parse_bloom_toml(text: &str) -> Result<BloomManifest, FsBundleError> {
    let table: toml::Table = text.parse().map_err(|error| FsBundleError::Toml(format!("{error}")))?;

    let id = required_str(&table, "id")?;
    let title = required_str(&table, "title")?;
    let description = optional_str(&table, "description").unwrap_or("");
    let author = optional_str(&table, "author").unwrap_or("");
    let version = BloomVersion::parse(optional_str(&table, "version").unwrap_or("0.1.0"))?;
    let min_bloomery_version = BloomVersion::parse(optional_str(&table, "min_bloomery_version").unwrap_or("0.1.0"))?;
    let mode = BundleMode::parse(optional_str(&table, "mode").unwrap_or("hybrid"))?;
    let crate_dir = optional_str(&table, "crate_dir").unwrap_or(".");
    let thumbnail_svg = optional_str(&table, "thumbnail_svg").map(Str::copy_str);

    let entry_table = table
        .get("entry")
        .and_then(toml::Value::as_table)
        .ok_or_else(|| FsBundleError::Toml(String::from("missing [entry] table")))?;
    let pin_name = optional_str(entry_table, "pin_name").unwrap_or(id);
    let actor_kind = required_str(entry_table, "actor_kind")?;
    let layer = BloomLayer::parse(optional_str(entry_table, "layer").unwrap_or("board"))?;

    let manifest = BloomManifest {
        format_version: CURRENT_FORMAT_VERSION,
        id: Str::copy_str(id),
        title: Str::copy_str(title),
        description: Str::copy_str(description),
        author: Str::copy_str(author),
        version,
        min_bloomery_version,
        mode,
        entry: BloomEntry {
            pin_name: Str::copy_str(pin_name),
            actor_kind: KindName::parse(actor_kind)
                .ok_or_else(|| FsBundleError::Toml(format!("invalid entry.actor_kind '{actor_kind}'")))?,
            layer,
        },
        crate_dir: Str::copy_str(crate_dir),
        thumbnail_svg,
    };
    manifest.validate()?;

    Ok(manifest)
}

/// Renders a validated [`BloomManifest`] as deterministic `bloom.toml` text.
#[must_use]
pub fn render_bloom_toml(manifest: &BloomManifest) -> String {
    let mut out = String::new();
    push_kv(&mut out, "id", manifest.id.as_str());
    push_kv(&mut out, "title", manifest.title.as_str());
    if !manifest.description.is_empty() {
        push_kv(&mut out, "description", manifest.description.as_str());
    }
    if !manifest.author.is_empty() {
        push_kv(&mut out, "author", manifest.author.as_str());
    }
    push_kv(&mut out, "version", &manifest.version.to_string());
    push_kv(&mut out, "min_bloomery_version", &manifest.min_bloomery_version.to_string());
    push_kv(&mut out, "mode", manifest.mode.as_str());
    push_kv(&mut out, "crate_dir", manifest.crate_dir.as_str());
    if let Some(svg) = &manifest.thumbnail_svg {
        push_kv(&mut out, "thumbnail_svg", svg.as_str());
    }
    out.push_str("\n[entry]\n");
    push_kv(&mut out, "pin_name", manifest.entry.pin_name.as_str());
    push_kv(&mut out, "actor_kind", manifest.entry.actor_kind.as_str());
    push_kv(&mut out, "layer", manifest.entry.layer.as_str());

    out
}

/// Writes one escaped TOML string key/value pair line.
fn push_kv(out: &mut String, key: &str, value: &str) {
    out.push_str(key);
    out.push_str(" = \"");
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push_str("\"\n");
}

/// Packs a project directory containing `bloom.toml` (plus an optional prebuilt `.wasm` byte slice) into a
/// [`BloomBundle`], overriding the manifest mode when `mode_override` is provided.
///
/// # Errors
///
/// Returns [`FsBundleError`] on I/O, `bloom.toml` parse, snapshot, or validation failure.
pub fn pack_directory(
    project_dir: &Path,
    wasm: Option<Vec<u8>>,
    mode_override: Option<BundleMode>,
) -> Result<BloomBundle, FsBundleError> {
    let toml_text = fs::read_to_string(project_dir.join(BLOOM_TOML_NAME))?;
    let mut manifest = parse_bloom_toml(&toml_text)?;
    if let Some(mode) = mode_override {
        manifest.mode = mode;
    }

    let bundle = match manifest.mode {
        BundleMode::Hybrid => {
            let wasm =
                wasm.ok_or(BundleError::ModeMismatch { mode: BundleMode::Hybrid, has_wasm: false, has_source: true })?;
            let source = snapshot_directory(project_dir, default_bloom_source_filter)?;
            BloomBundle::hybrid(manifest, wasm, source)
        }
        BundleMode::PlayOnly => {
            let wasm = wasm.ok_or(BundleError::ModeMismatch {
                mode: BundleMode::PlayOnly,
                has_wasm: false,
                has_source: false,
            })?;
            BloomBundle::play_only(manifest, wasm)
        }
        BundleMode::SourceOnly => {
            let source = snapshot_directory(project_dir, default_bloom_source_filter)?;
            BloomBundle::source_only(manifest, source)
        }
    };
    bundle.validate()?;

    Ok(bundle)
}

/// Writes `bundle` as a compressed `.bloom` file at `destination`.
///
/// # Errors
///
/// Returns [`FsBundleError`] if packing or writing fails.
pub fn write_bloom_file(bundle: &BloomBundle, destination: &Path) -> Result<usize, FsBundleError> {
    let bytes = pack_bloom(bundle)?;
    if let Some(parent) = destination.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    fs::write(destination, &bytes)?;

    Ok(bytes.len())
}

/// Reads and unpacks a `.bloom` file from `path` within [`DEFAULT_MAX_BLOOM_BYTES`].
///
/// # Errors
///
/// Returns [`FsBundleError`] if reading, decompressing, or validating fails.
pub fn read_bloom_file(path: &Path) -> Result<BloomBundle, FsBundleError> {
    let bytes = fs::read(path)?;
    Ok(unpack_bloom(&bytes, DEFAULT_MAX_BLOOM_BYTES)?)
}

/// Materializes a bundle's `source` tree (and ensures `bloom.toml` exists) into `destination`.
///
/// # Errors
///
/// Returns [`FsBundleError`] if the bundle is `PlayOnly` (no source) or materialization fails.
pub fn unpack_to_directory(bundle: &BloomBundle, destination: &Path) -> Result<(), FsBundleError> {
    let Some(source) = &bundle.source else {
        return Err(BundleError::ModeMismatch {
            mode: bundle.manifest.mode,
            has_wasm: bundle.wasm.is_some(),
            has_source: false,
        }
        .into());
    };
    materialize_archive(source, destination)?;
    let toml_path = destination.join(BLOOM_TOML_NAME);
    if !toml_path.exists() {
        fs::write(toml_path, render_bloom_toml(&bundle.manifest))?;
    }

    Ok(())
}
