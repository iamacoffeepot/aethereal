//! Typed identifiers and asset keys for the audio capability (ADR-0073).

use aethereal_data::{Plain, Str};

/// Handle identifying one logical mixer track owned by [`Audio`](crate::Audio).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "aether.audio.track_id")]
pub struct TrackId(pub u32);

impl TrackId {
    /// Creates a track identifier from its raw numeric value.
    #[must_use]
    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    /// Returns the raw numeric track identifier.
    #[must_use]
    pub const fn raw(self) -> u32 {
        self.0
    }
}

/// Handle identifying one loaded instrument bank owned by [`Audio`](crate::Audio).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "aether.audio.instrument_id")]
pub struct InstrumentId(pub u32);

impl InstrumentId {
    /// Creates an instrument identifier from its raw numeric value.
    #[must_use]
    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    /// Returns the raw numeric instrument identifier.
    #[must_use]
    pub const fn raw(self) -> u32 {
        self.0
    }
}

/// Handle identifying one loaded convolution reverb impulse response owned by [`Audio`](crate::Audio).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "aether.audio.reverb_id")]
pub struct ReverbId(pub u32);

impl ReverbId {
    /// Creates a reverb identifier from its raw numeric value.
    #[must_use]
    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    /// Returns the raw numeric reverb identifier.
    #[must_use]
    pub const fn raw(self) -> u32 {
        self.0
    }
}

/// Handle identifying one loaded musical score owned by [`Audio`](crate::Audio).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "aether.audio.score_id")]
pub struct ScoreId(pub u32);

impl ScoreId {
    /// Creates a score identifier from its raw numeric value.
    #[must_use]
    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    /// Returns the raw numeric score identifier.
    #[must_use]
    pub const fn raw(self) -> u32 {
        self.0
    }
}

/// Stable host-managed asset key referencing an instrument library or reverb impulse response (ADR-0073 §5).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "aether.audio.asset_key")]
pub struct AssetKey(pub Str);

impl AssetKey {
    /// Creates an asset key from an immutable [`Str`].
    #[must_use]
    pub const fn new(key: Str) -> Self {
        Self(key)
    }

    /// Returns the asset key as a string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}
