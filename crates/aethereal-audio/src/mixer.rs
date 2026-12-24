//! Studio mixer strip, 3-band parametric EQ, and master bus vocabulary (ADR-0073 §3).

use crate::ids::{ReverbId, TrackId};
use aethereal_data::Plain;

/// Parameters for one parametric equalizer band.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.audio.eq_band")]
pub struct EqBand {
    /// Center or corner frequency in hertz.
    pub cutoff_hertz: f32,
    /// Boost or cut gain in decibels (`-24.0..=24.0`).
    pub gain_decibels: f32,
    /// Quality factor controlling bandwidth (`0.1..=18.0`).
    pub q_factor: f32,
}

/// Three-band stereo parametric equalizer (low shelf, mid peaking, high shelf).
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.audio.three_band_eq")]
pub struct ThreeBandEq {
    /// Low-frequency shelving filter.
    pub low_shelf: EqBand,
    /// Mid-frequency peaking bell filter.
    pub mid_peak: EqBand,
    /// High-frequency shelving filter.
    pub high_shelf: EqBand,
    /// When `false`, the equalizer passes audio through untouched.
    pub enabled: bool,
}

impl Default for ThreeBandEq {
    fn default() -> Self {
        Self {
            low_shelf: EqBand { cutoff_hertz: 120.0, gain_decibels: 0.0, q_factor: 0.707 },
            mid_peak: EqBand { cutoff_hertz: 1_000.0, gain_decibels: 0.0, q_factor: 1.0 },
            high_shelf: EqBand { cutoff_hertz: 6_000.0, gain_decibels: 0.0, q_factor: 0.707 },
            enabled: true,
        }
    }
}

/// Per-track studio mixer channel strip.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.audio.track_strip")]
pub struct TrackStrip {
    /// Channel fader gain in decibels (`0.0` is unity).
    pub gain_decibels: f32,
    /// Constant-power stereo pan position (`-1.0` full left, `0.0` center, `1.0` full right).
    pub pan_ratio: f32,
    /// Mid/side stereo width multiplier (`0.0` mono, `1.0` natural stereo, up to `2.0` wide).
    pub stereo_width: f32,
    /// Mutes the track when `true`.
    pub muted: bool,
    /// Solos the track when `true`; any soloed track mutes non-soloed tracks.
    pub solo: bool,
    /// Per-track three-band parametric equalizer.
    pub eq: ThreeBandEq,
    /// Aux send level to the master convolution reverb bus in decibels (`<= -90.0` is silent).
    pub reverb_send_decibels: f32,
}

impl Default for TrackStrip {
    fn default() -> Self {
        Self {
            gain_decibels: 0.0,
            pan_ratio: 0.0,
            stereo_width: 1.0,
            muted: false,
            solo: false,
            eq: ThreeBandEq::default(),
            reverb_send_decibels: -96.0,
        }
    }
}

/// Updates the channel strip settings for one track.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.audio.set_track_strip")]
pub struct SetTrackStrip {
    /// Target track.
    pub track: TrackId,
    /// New channel strip parameters.
    pub strip: TrackStrip,
}

/// Stereo master bus dynamics compressor settings.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.audio.bus_compressor")]
pub struct BusCompressor {
    /// Level above which gain reduction begins, in decibels full scale.
    pub threshold_decibels: f32,
    /// Compression slope ratio (`>= 1.0`, for example `4.0` for 4:1).
    pub ratio: f32,
    /// Envelope attack time constant in milliseconds.
    pub attack_millis: f32,
    /// Envelope release time constant in milliseconds.
    pub release_millis: f32,
    /// Post-compression makeup gain in decibels.
    pub makeup_decibels: f32,
    /// Enables or bypasses bus compression.
    pub enabled: bool,
}

impl Default for BusCompressor {
    fn default() -> Self {
        Self {
            threshold_decibels: -12.0,
            ratio: 2.5,
            attack_millis: 10.0,
            release_millis: 120.0,
            makeup_decibels: 0.0,
            enabled: false,
        }
    }
}

/// Master bus gain, convolution reverb return, bus compressor, and true-peak limiter ceiling.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.audio.master_bus")]
pub struct MasterBus {
    /// Master output trim gain in decibels.
    pub gain_decibels: f32,
    /// Optional active convolution reverb impulse response.
    pub reverb: Option<ReverbId>,
    /// Reverb wet return level in decibels.
    pub reverb_return_decibels: f32,
    /// Predelay before the convolution reverb wet tail, in milliseconds.
    pub reverb_predelay_millis: f32,
    /// Stereo bus glue compressor.
    pub compressor: BusCompressor,
    /// Safety limiter ceiling in decibels true peak (default `-1.0`).
    pub limiter_ceiling_decibels: f32,
}

impl Default for MasterBus {
    fn default() -> Self {
        Self {
            gain_decibels: 0.0,
            reverb: None,
            reverb_return_decibels: -6.0,
            reverb_predelay_millis: 12.0,
            compressor: BusCompressor::default(),
            limiter_ceiling_decibels: -1.0,
        }
    }
}

/// Updates the master bus mixer and dynamics configuration.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.audio.set_master_bus")]
pub struct SetMasterBus {
    /// New master bus configuration.
    pub bus: MasterBus,
}
