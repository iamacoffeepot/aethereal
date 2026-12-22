//! Manifest schema and strict validation for `.bloom` single-project bundles.

use aethereal_data::{KindName, Plain, Str};
use core::error::Error;
use core::fmt;

/// Current `.bloom` wire manifest format version.
pub const CURRENT_FORMAT_VERSION: u32 = 1;

/// Maximum allowed byte length of an optional inline SVG thumbnail in a `.bloom` manifest (64 KiB).
pub const MAX_THUMBNAIL_SVG_BYTES: usize = 64 * 1024;

/// Maximum allowed byte length of a validated project slug or pin name.
const MAX_SLUG_BYTES: usize = 64;

/// Maximum allowed byte length of a human-readable title or author string.
const MAX_TITLE_BYTES: usize = 128;

/// Maximum allowed byte length of a manifest description.
const MAX_DESCRIPTION_BYTES: usize = 2048;

/// Semantic version carried in a `.bloom` manifest (`major.minor.patch`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.bundle.version")]
pub struct BloomVersion {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl BloomVersion {
    /// Constructs a semantic version triple.
    #[must_use]
    pub const fn new(major: u32, minor: u32, patch: u32) -> Self {
        Self { major, minor, patch }
    }

    /// Parses a strict `MAJOR.MINOR.PATCH` version string.
    ///
    /// # Errors
    ///
    /// Returns [`ManifestError::InvalidVersion`] if the string does not have three base-10 `u32` components.
    pub fn parse(input: &str) -> Result<Self, ManifestError> {
        let mut parts = input.split('.');
        let parse_part = |part: Option<&str>| -> Result<u32, ManifestError> {
            let text = part.ok_or(ManifestError::InvalidVersion)?;
            if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(ManifestError::InvalidVersion);
            }
            text.parse::<u32>().map_err(|_| ManifestError::InvalidVersion)
        };
        let major = parse_part(parts.next())?;
        let minor = parse_part(parts.next())?;
        let patch = parse_part(parts.next())?;
        if parts.next().is_some() {
            return Err(ManifestError::InvalidVersion);
        }

        Ok(Self { major, minor, patch })
    }
}

impl fmt::Display for BloomVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// Which payload artifacts a `.bloom` bundle carries.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.bundle.mode")]
pub enum BundleMode {
    /// Carries both a prebuilt `.wasm` guest (instant run) and a `TreeArchive` source snapshot (remix/edit).
    #[default]
    Hybrid,
    /// Carries only the prebuilt `.wasm` guest (instant run, no source tree).
    PlayOnly,
    /// Carries only the `TreeArchive` source snapshot (compiled on demand via Sabi).
    SourceOnly,
}

impl BundleMode {
    /// Parses a CLI or `bloom.toml` mode name (`"hybrid"`, `"play-only"`, `"source-only"`).
    ///
    /// # Errors
    ///
    /// Returns [`ManifestError::InvalidMode`] for any unrecognised string.
    pub fn parse(input: &str) -> Result<Self, ManifestError> {
        match input {
            "hybrid" => Ok(Self::Hybrid),
            "play-only" => Ok(Self::PlayOnly),
            "source-only" => Ok(Self::SourceOnly),
            _ => Err(ManifestError::InvalidMode),
        }
    }

    /// Canonical lowercase kebab-case representation for `bloom.toml` and CLI output.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Hybrid => "hybrid",
            Self::PlayOnly => "play-only",
            Self::SourceOnly => "source-only",
        }
    }
}

impl fmt::Display for BundleMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Draw layer on `CorkBoard` where a `.bloom` entry screen is pinned.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.bundle.layer")]
pub enum BloomLayer {
    /// Background layer behind interactive screens.
    Back,
    /// Standard project stage layer (default for apps and games).
    #[default]
    Board,
    /// Overlay chrome layer above board screens.
    Top,
}

impl BloomLayer {
    /// Parses a `bloom.toml` layer name (`"back"`, `"board"`, `"top"`).
    ///
    /// # Errors
    ///
    /// Returns [`ManifestError::InvalidLayer`] for any unrecognised string.
    pub fn parse(input: &str) -> Result<Self, ManifestError> {
        match input {
            "back" => Ok(Self::Back),
            "board" => Ok(Self::Board),
            "top" => Ok(Self::Top),
            _ => Err(ManifestError::InvalidLayer),
        }
    }

    /// Canonical lowercase representation for `bloom.toml`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Back => "back",
            Self::Board => "board",
            Self::Top => "top",
        }
    }
}

impl fmt::Display for BloomLayer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Entry-point actor metadata describing how Bloomery pins the project on `CorkBoard`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.bundle.entry")]
pub struct BloomEntry {
    /// Pin name registered with `CorkBoard` (validated slug, typically matching `manifest.id`).
    pub pin_name: Str,
    /// Qualified Aethereal actor `KindName` exported by the guest `.wasm` module (e.g. `bloomery.pong`).
    pub actor_kind: KindName,
    /// Target `CorkBoard` draw layer (defaults to [`BloomLayer::Board`]).
    pub layer: BloomLayer,
}

/// Self-describing metadata header stored inside every `.bloom` bundle.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.bundle.manifest")]
pub struct BloomManifest {
    /// Wire format version; must equal [`CURRENT_FORMAT_VERSION`].
    pub format_version: u32,
    /// Stable lowercase slug identifying the project (used for journal branch `project/<id>` and filenames).
    pub id: Str,
    /// Human-readable project display title.
    pub title: Str,
    /// Short summary of what the project or app does.
    pub description: Str,
    /// Author name or handle.
    pub author: Str,
    /// Semantic version of this project release.
    pub version: BloomVersion,
    /// Minimum Bloomery host version required to run or build this project.
    pub min_bloomery_version: BloomVersion,
    /// Whether this bundle carries hybrid (`.wasm` + source), play-only, or source-only payloads.
    pub mode: BundleMode,
    /// Guest actor entry point pinned onto `CorkBoard` when opened.
    pub entry: BloomEntry,
    /// Relative path inside the `source` tree to the guest crate directory containing `Cargo.toml` (`"."` for root).
    pub crate_dir: Str,
    /// Optional inline SVG thumbnail mark rendered on project cards and the import review sheet.
    pub thumbnail_svg: Option<Str>,
}

/// Why a [`BloomManifest`] or its string fields failed validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestError {
    UnsupportedFormatVersion(u32),
    InvalidSlug,
    EmptyTitle,
    TitleTooLong,
    DescriptionTooLong,
    AuthorTooLong,
    InvalidVersion,
    InvalidMode,
    InvalidLayer,
    InvalidPinName,
    EmptyActorKind,
    InvalidCrateDir,
    ThumbnailTooLarge,
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedFormatVersion(version) => write!(f, "unsupported .bloom format version {version}"),
            Self::InvalidSlug => f.write_str("project id must be 1..=64 lowercase ASCII letters, digits, '-' or '_'"),
            Self::EmptyTitle => f.write_str("project title must not be empty"),
            Self::TitleTooLong => write!(f, "project title exceeds {MAX_TITLE_BYTES} bytes"),
            Self::DescriptionTooLong => write!(f, "project description exceeds {MAX_DESCRIPTION_BYTES} bytes"),
            Self::AuthorTooLong => write!(f, "project author exceeds {MAX_TITLE_BYTES} bytes"),
            Self::InvalidVersion => f.write_str("version must be MAJOR.MINOR.PATCH"),
            Self::InvalidMode => f.write_str("bundle mode must be 'hybrid', 'play-only', or 'source-only'"),
            Self::InvalidLayer => f.write_str("entry layer must be 'back', 'board', or 'top'"),
            Self::InvalidPinName => f.write_str("entry pin_name must be a valid slug"),
            Self::EmptyActorKind => f.write_str("entry actor_kind must not be empty"),
            Self::InvalidCrateDir => f.write_str("crate_dir must be '.' or a relative path without '..' segments"),
            Self::ThumbnailTooLarge => write!(f, "thumbnail SVG exceeds {MAX_THUMBNAIL_SVG_BYTES} bytes"),
        }
    }
}

impl Error for ManifestError {}

impl BloomManifest {
    /// Validates every field of this manifest against length, character-set, and path-safety rules.
    ///
    /// # Errors
    ///
    /// Returns the first [`ManifestError`] encountered.
    pub fn validate(&self) -> Result<(), ManifestError> {
        if self.format_version != CURRENT_FORMAT_VERSION {
            return Err(ManifestError::UnsupportedFormatVersion(self.format_version));
        }
        validate_slug(self.id.as_str()).map_err(|_| ManifestError::InvalidSlug)?;
        if self.title.as_str().trim().is_empty() {
            return Err(ManifestError::EmptyTitle);
        }
        if self.title.len() > MAX_TITLE_BYTES {
            return Err(ManifestError::TitleTooLong);
        }
        if self.description.len() > MAX_DESCRIPTION_BYTES {
            return Err(ManifestError::DescriptionTooLong);
        }
        if self.author.len() > MAX_TITLE_BYTES {
            return Err(ManifestError::AuthorTooLong);
        }
        validate_slug(self.entry.pin_name.as_str()).map_err(|_| ManifestError::InvalidPinName)?;
        if self.entry.actor_kind.as_str().is_empty() {
            return Err(ManifestError::EmptyActorKind);
        }
        validate_crate_dir(self.crate_dir.as_str())?;
        if let Some(svg) = &self.thumbnail_svg {
            if svg.len() > MAX_THUMBNAIL_SVG_BYTES {
                return Err(ManifestError::ThumbnailTooLarge);
            }
        }

        Ok(())
    }
}

/// Validates a project slug or pin name: 1..=64 bytes, starting with lowercase ASCII alphanumeric and containing only
/// lowercase ASCII letters, digits, `'-'`, or `'_'`.
///
/// # Errors
///
/// Returns [`ManifestError::InvalidSlug`] if `slug` violates these bounds.
pub fn validate_slug(slug: &str) -> Result<(), ManifestError> {
    let bytes = slug.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_SLUG_BYTES {
        return Err(ManifestError::InvalidSlug);
    }
    let starts_alnum = bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit();
    let valid_chars =
        bytes.iter().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(*byte, b'-' | b'_'));
    if !starts_alnum || !valid_chars {
        return Err(ManifestError::InvalidSlug);
    }

    Ok(())
}

/// Validates a relative `crate_dir` inside the bundle's source tree (`"."` or slash-separated segments with no empty,
/// `"."`, `".."`, or backslash components).
///
/// # Errors
///
/// Returns [`ManifestError::InvalidCrateDir`] on invalid or traversal paths.
pub fn validate_crate_dir(crate_dir: &str) -> Result<(), ManifestError> {
    if crate_dir == "." {
        return Ok(());
    }
    if crate_dir.is_empty()
        || crate_dir.starts_with('/')
        || crate_dir.ends_with('/')
        || crate_dir.contains('\\')
        || crate_dir.contains('\0')
    {
        return Err(ManifestError::InvalidCrateDir);
    }
    for segment in crate_dir.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(ManifestError::InvalidCrateDir);
        }
    }

    Ok(())
}
