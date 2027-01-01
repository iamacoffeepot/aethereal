//! Why an asset is not read, written, or found.

use crate::{AssetKind, MANIFEST_FILE};
use aethereal_actor::Refused;
use aethereal_data::{DecodeError, EncodeError, EnvelopeError, FrameError, JsonError, MigrateError, Str};
use aethereal_ichor_mesh::SculptRefused;
use alloc::boxed::Box;
use core::error::Error;
use core::fmt;

/// A slot that a character cannot do without.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CharacterSlot {
    /// Its `Form`.
    Form,
    /// Its `RigSpec`.
    Rig,
    /// Its `Likeness`.
    Likeness,
    /// Its [`Materials`](crate::Materials).
    Materials,
}

impl fmt::Display for CharacterSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Form => "form",
            Self::Rig => "rig",
            Self::Likeness => "likeness",
            Self::Materials => "materials",
        })
    }
}

/// Why an asset is not read, written, or found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssetError {
    /// The source holds no manifest.
    NoManifest,
    /// The manifest is not UTF-8.
    ManifestText,
    /// The manifest's JSON is not an [`AssetManifest`](crate::AssetManifest)'s.
    Json(JsonError),
    /// The asset is of another kind than was asked for.
    WrongKind {
        /// What was asked for.
        wanted: AssetKind,
        /// What the manifest says it is.
        given: AssetKind,
    },
    /// The manifest names no file for a slot that is needed.
    EmptySlot(CharacterSlot),
    /// The manifest names a file that is not there.
    MissingFile,
    /// A slot's envelope could not be decoded or migrated: it holds another kind, an unmigratable prior layout, or is
    /// damaged.
    Slot(EnvelopeError),
    /// The manifest's JSON is of the right shape, and not a manifest's value.
    Decode(DecodeError),
    /// The value cannot be written.
    Encode(EncodeError),
    /// A sculpt's file was refused.
    Sculpt(SculptRefused),
    /// The engine took no blob of a slot's bytes.
    Blob(Refused),
    /// What holds the files could not be read or written, as it says itself.
    Source(Str),
    /// A directory lies deeper than a search goes, or within itself.
    Nested,
    /// What went wrong with one file or directory.
    At {
        /// Its name in the bundle, or its path in the tree.
        path: Str,
        /// What went wrong.
        error: Box<Self>,
    },
}

impl AssetError {
    /// This error, of what is at `path`.
    #[must_use]
    pub fn at(self, path: &Str) -> Self {
        Self::At { path: path.clone(), error: Box::new(self) }
    }

    /// What went wrong, wherever it did.
    #[must_use]
    pub fn cause(&self) -> &Self {
        let mut cause = self;
        while let Self::At { error, .. } = cause {
            cause = error;
        }

        cause
    }

    /// Whether the file holds the kind asked for under an unmigratable layout from another release, so that it is to
    /// be made again from its source. One that is damaged, or that holds another kind, is not outdated.
    #[must_use]
    pub fn is_outdated(&self) -> bool {
        matches!(
            self.cause(),
            Self::Slot(
                EnvelopeError::Outer(FrameError::OutdatedLayout { .. })
                    | EnvelopeError::Inner(FrameError::OutdatedLayout { .. })
                    | EnvelopeError::Migrate(
                        MigrateError::Missing { .. }
                            | MigrateError::Mismatch { .. }
                            | MigrateError::UnknownVariant { .. },
                    )
            ) | Self::Sculpt(SculptRefused::Layout)
        )
    }
}

impl fmt::Display for AssetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoManifest => write!(f, "there is no {MANIFEST_FILE}"),
            Self::ManifestText => write!(f, "the manifest is not UTF-8"),
            Self::Json(error) => write!(f, "the manifest is refused: {error}"),
            Self::WrongKind { wanted, given } => write!(f, "the asset is a {given:?}, not a {wanted:?}"),
            Self::EmptySlot(slot) => write!(f, "the manifest names no file for the {slot} slot"),
            Self::MissingFile => write!(f, "the manifest names a file that is not there"),
            Self::Slot(error) if self.is_outdated() => write!(f, "rebuild the file from its source: {error}"),
            Self::Slot(error) => write!(f, "the file is refused: {error}"),
            Self::Decode(error) => write!(f, "the manifest does not decode: {error}"),
            Self::Encode(error) => write!(f, "the value does not encode: {error}"),
            Self::Sculpt(refused) => write!(f, "the sculpt is refused: {refused:?}"),
            Self::Blob(refused) => write!(f, "the engine took no blob: {refused}"),
            Self::Source(said) => write!(f, "the asset's source failed: {said}"),
            Self::Nested => write!(f, "the directory is nested too deep, or within itself"),
            Self::At { path, error } => write!(f, "{path}: {error}"),
        }
    }
}

impl Error for AssetError {}

impl From<JsonError> for AssetError {
    fn from(error: JsonError) -> Self {
        Self::Json(error)
    }
}

impl From<DecodeError> for AssetError {
    fn from(error: DecodeError) -> Self {
        Self::Decode(error)
    }
}

impl From<EnvelopeError> for AssetError {
    fn from(error: EnvelopeError) -> Self {
        Self::Slot(error)
    }
}

impl From<EncodeError> for AssetError {
    fn from(error: EncodeError) -> Self {
        Self::Encode(error)
    }
}

impl From<SculptRefused> for AssetError {
    fn from(refused: SculptRefused) -> Self {
        Self::Sculpt(refused)
    }
}

impl From<Refused> for AssetError {
    fn from(refused: Refused) -> Self {
        Self::Blob(refused)
    }
}
