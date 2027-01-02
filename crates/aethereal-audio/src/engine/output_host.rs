//! Host-provided audio output controller service seam (ADR-0073 §6).

use crate::output::{AudioOutputCommand, AudioSettingsSnapshot};
use alloc::sync::Arc;

/// Host service for enumerating desktop audio output devices, switching devices, recovering from OS route changes,
/// and adjusting master output gain/mute without exposing OS backend types to actors.
pub trait AudioOutputHost: Send + Sync + 'static {
    /// Returns the latest snapshot of audio output status, enumerated devices, selection, gain, and mute.
    fn snapshot(&self) -> AudioSettingsSnapshot;

    /// Applies one [`AudioOutputCommand`] and returns the updated snapshot.
    fn apply(&self, command: AudioOutputCommand) -> AudioSettingsSnapshot;

    /// Registers a reactive listener invoked whenever host audio output state changes (for example after automatic
    /// OS device-switch recovery).
    ///
    /// Listeners receive strictly monotonic revisions in serialized order and must act as non-reentrant notification
    /// sinks (for example pushing onto a lock-free `Feed`) without synchronously calling back into `AudioOutputHost`.
    fn set_change_listener(&self, listener: Arc<dyn Fn(AudioSettingsSnapshot) + Send + Sync>);
}
