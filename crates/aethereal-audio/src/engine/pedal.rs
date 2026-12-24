//! Acoustic piano pedal state machine: damper sustain (with half-pedaling), sostenuto, and soft (ADR-0073 §4).

use crate::mail::PedalKind;

/// Sustain depth at or above which dampers are lifted enough to hold released keys.
const SUSTAIN_HOLD_THRESHOLD: f32 = 0.15;

/// Sostenuto switch threshold for capturing currently held keys.
const SOSTENUTO_ENGAGE_THRESHOLD: f32 = 0.5;

/// Action returned when a pedal update requires releasing previously held voices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PedalAction {
    /// No voices need immediate release.
    None,
    /// Release voices that are no longer physically held and not captured by sostenuto.
    ReleaseUnheldSustain,
    /// Release voices that were captured by sostenuto and are neither held nor sustained.
    ReleaseSostenuto,
}

/// Per-track acoustic piano pedal state with zero heap allocations.
#[derive(Debug, Clone)]
pub struct TrackPedals {
    keys_held: [bool; 128],
    sostenuto_captured: [bool; 128],
    sustain_amount: f32,
    sostenuto_active: bool,
    soft_amount: f32,
}

impl Default for TrackPedals {
    fn default() -> Self {
        Self::new()
    }
}

impl TrackPedals {
    /// Creates a clean pedal state with all pedals up and no keys pressed.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            keys_held: [false; 128],
            sostenuto_captured: [false; 128],
            sustain_amount: 0.0,
            sostenuto_active: false,
            soft_amount: 0.0,
        }
    }

    /// Resets all keys and pedal holds.
    pub fn reset(&mut self) {
        self.keys_held = [false; 128];
        self.sostenuto_captured = [false; 128];
        self.sustain_amount = 0.0;
        self.sostenuto_active = false;
        self.soft_amount = 0.0;
    }

    /// Records a physical key press.
    pub fn key_down(&mut self, pitch_midi: u8) {
        let index = usize::from(pitch_midi.min(127));
        self.keys_held[index] = true;
    }

    /// Records a physical key release.
    ///
    /// Returns `true` when the voice should enter damper release immediately, or `false` when sustain or sostenuto
    /// keeps the voice ringing.
    pub fn key_up(&mut self, pitch_midi: u8) -> bool {
        let index = usize::from(pitch_midi.min(127));
        self.keys_held[index] = false;

        !self.is_pitch_held_by_pedal(pitch_midi)
    }

    /// Applies a pedal depth update and reports whether held voices should now release.
    pub fn set_pedal(&mut self, kind: PedalKind, amount: f32) -> PedalAction {
        let clamped = if amount.is_finite() {
            amount.clamp(0.0, 1.0)
        } else {
            0.0
        };
        match kind {
            PedalKind::Sustain => {
                let was_holding = self.sustain_amount >= SUSTAIN_HOLD_THRESHOLD;
                self.sustain_amount = clamped;
                let still_holding = self.sustain_amount >= SUSTAIN_HOLD_THRESHOLD;
                if was_holding && !still_holding {
                    return PedalAction::ReleaseUnheldSustain;
                }

                PedalAction::None
            }
            PedalKind::Sostenuto => {
                let was_active = self.sostenuto_active;
                let now_active = clamped >= SOSTENUTO_ENGAGE_THRESHOLD;
                self.sostenuto_active = now_active;
                if !was_active && now_active {
                    self.sostenuto_captured = self.keys_held;
                    return PedalAction::None;
                }
                if was_active && !now_active {
                    self.sostenuto_captured = [false; 128];
                    return PedalAction::ReleaseSostenuto;
                }

                PedalAction::None
            }
            PedalKind::Soft => {
                self.soft_amount = clamped;

                PedalAction::None
            }
        }
    }

    /// Returns whether `pitch_midi` is currently held by either sustain or sostenuto.
    #[must_use]
    pub fn is_pitch_held_by_pedal(&self, pitch_midi: u8) -> bool {
        let index = usize::from(pitch_midi.min(127));
        let sustained = self.sustain_amount >= SUSTAIN_HOLD_THRESHOLD;
        let captured = self.sostenuto_active && self.sostenuto_captured[index];

        sustained || captured
    }

    /// Returns whether `pitch_midi` is physically held down.
    #[must_use]
    pub fn is_key_held(&self, pitch_midi: u8) -> bool {
        self.keys_held[usize::from(pitch_midi.min(127))]
    }

    /// Extra damping factor in `0.0..=1.0` applied to a pedal-sustained voice at `pitch_midi`.
    ///
    /// Notes captured by the sostenuto pedal keep their dampers fully lifted (`0.0`) regardless of sustain pedal depth.
    /// Otherwise, sustain depth above `0.75` is undamped (`0.0`) and half-pedaling (`0.15..0.75`) rises smoothly
    /// toward `1.0` as the damper grazes the string.
    #[must_use]
    pub fn half_pedal_damping_for_pitch(&self, pitch_midi: u8) -> f32 {
        let index = usize::from(pitch_midi.min(127));
        if self.sostenuto_active && self.sostenuto_captured[index] {
            return 0.0;
        }
        if self.sustain_amount >= 0.75 {
            return 0.0;
        }
        if self.sustain_amount < SUSTAIN_HOLD_THRESHOLD {
            return 1.0;
        }

        let normalized = (0.75 - self.sustain_amount) / (0.75 - SUSTAIN_HOLD_THRESHOLD);

        normalized.clamp(0.0, 1.0)
    }

    /// Current damper sustain pedal depth mapped to MIDI CC64 (`0..=127`).
    #[must_use]
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn sustain_cc(&self) -> u8 {
        (self.sustain_amount * 127.0).round().clamp(0.0, 127.0) as u8
    }

    /// Current una corda (soft pedal) depth in `0.0..=1.0`.
    #[must_use]
    pub const fn soft_amount(&self) -> f32 {
        self.soft_amount
    }
}
