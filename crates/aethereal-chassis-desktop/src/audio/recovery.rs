//! Pure stream-error classification, lock-free underrun log rate-limiting, device-selection fallback, and recovery
//! backoff state machine for desktop audio output (ADR-0073 §6).
//!
//! Kept free of OS audio calls so every transition is deterministically verified on headless CI runners.

use aethereal_audio::{
    AudioDeviceSelection, AudioInactiveReason, AudioOutputDevice, AudioOutputNotice, AudioOutputStatus,
    AudioSettingsSnapshot, sanitize_master_gain,
};
use aethereal_data::{Str, text};
use core::sync::atomic::{AtomicU64, Ordering};

/// Coalescing window for repeated transient underrun/overrun and non-fatal stream error logs (5 seconds).
pub const ERROR_LOG_INTERVAL_NANOS: u64 = 5_000_000_000;

/// Initial retry backoff after an automatic stream recovery attempt fails (250 milliseconds).
pub const INITIAL_RETRY_BACKOFF_NANOS: u64 = 250_000_000;

/// Maximum retry backoff between automatic stream recovery attempts (2 seconds).
pub const MAX_RETRY_BACKOFF_NANOS: u64 = 2_000_000_000;

/// Maximum consecutive automatic recovery failures before pausing retries until user reconnect or a new OS event.
pub const MAX_AUTO_RECOVERY_ATTEMPTS: u32 = 3;

/// Classification of an incoming `cpal` stream error callback event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamErrorClass {
    /// Device changed, disappeared, or stream was invalidated: drop and reopen the stream off the audio thread.
    RecoveryNeeded,
    /// Transient buffer underrun or overrun (`Xrun`): keep streaming and rate-limit stderr logs.
    TransientXrun,
    /// Other non-fatal stream error: rate-limit stderr logs.
    Other,
}

/// Classifies a `cpal` stream error by structured [`cpal::ErrorKind`] and backend message text.
#[must_use]
pub fn classify_stream_error(kind: cpal::ErrorKind, message: &str) -> StreamErrorClass {
    match kind {
        cpal::ErrorKind::DeviceChanged
        | cpal::ErrorKind::DeviceNotAvailable
        | cpal::ErrorKind::StreamInvalidated
        | cpal::ErrorKind::HostUnavailable => StreamErrorClass::RecoveryNeeded,
        cpal::ErrorKind::Xrun => StreamErrorClass::TransientXrun,
        _ => classify_error_message(message),
    }
}

fn classify_error_message(message: &str) -> StreamErrorClass {
    let lower = message.to_ascii_lowercase();
    let mentions_route_loss = lower.contains("default output device changed")
        || lower.contains("device changed")
        || lower.contains("device not available")
        || lower.contains("device disconnected")
        || lower.contains("stream invalidated")
        || lower.contains("no longer available");
    if mentions_route_loss {
        return StreamErrorClass::RecoveryNeeded;
    }

    let mentions_xrun = lower.contains("underrun") || lower.contains("overrun") || lower.contains("xrun");
    if mentions_xrun {
        return StreamErrorClass::TransientXrun;
    }

    StreamErrorClass::Other
}

/// Whether a stream error should be logged now or coalesced into the active rate-limit window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorLogDecision {
    /// Emit one log line, including how many identical/similar errors were suppressed since the prior emission.
    Emit { suppressed_since_last: u64 },
    /// Suppress this occurrence inside the current rate-limit window.
    Suppress,
}

/// Lock-free rate limiter for coalescing bursty stream error logs (such as macOS CoreAudio Xrun storms).
///
/// Atomics rather than one-mail-at-a-time: `cpal` invokes its stream error callback asynchronously on OS audio
/// monitor or callback threads outside the actor scheduler, so logging decisions must stay wait-free and lock-free.
pub struct RateLimitedErrorLog {
    interval_nanos: u64,
    /// `0` means never logged; `nanos + 1` stores the monotonic timestamp of the last emitted log line.
    last_logged_plus_one: AtomicU64,
    suppressed_count: AtomicU64,
}

impl RateLimitedErrorLog {
    /// Creates a rate limiter emitting at most once per `interval_nanos`.
    #[must_use]
    pub const fn new(interval_nanos: u64) -> Self {
        Self { interval_nanos, last_logged_plus_one: AtomicU64::new(0), suppressed_count: AtomicU64::new(0) }
    }

    /// Records one error occurrence at monotonic timestamp `now_nanos` without blocking.
    #[must_use]
    pub fn record_at(&self, now_nanos: u64) -> ErrorLogDecision {
        let encoded_now = now_nanos.saturating_add(1);
        let mut observed = self.last_logged_plus_one.load(Ordering::Acquire);

        loop {
            if observed == 0 {
                let claimed = self.last_logged_plus_one.compare_exchange_weak(
                    0,
                    encoded_now,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                );
                match claimed {
                    Ok(_) => return ErrorLogDecision::Emit { suppressed_since_last: 0 },
                    Err(actual) => {
                        observed = actual;
                        continue;
                    }
                }
            }

            let last_nanos = observed - 1;
            let elapsed = now_nanos.saturating_sub(last_nanos);
            if elapsed < self.interval_nanos {
                self.suppressed_count.fetch_add(1, Ordering::AcqRel);
                return ErrorLogDecision::Suppress;
            }

            let claimed = self.last_logged_plus_one.compare_exchange_weak(
                observed,
                encoded_now,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
            match claimed {
                Ok(_) => {
                    let suppressed_since_last = self.suppressed_count.swap(0, Ordering::AcqRel);
                    return ErrorLogDecision::Emit { suppressed_since_last };
                }
                Err(actual) => observed = actual,
            }
        }
    }

    /// Resets the logging window (for example after opening a fresh replacement stream).
    pub fn reset(&self) {
        self.last_logged_plus_one.store(0, Ordering::Release);
        self.suppressed_count.store(0, Ordering::Release);
    }
}

/// Resolution of a desired [`AudioDeviceSelection`] against the currently enumerated host devices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedDeviceTarget {
    /// Open the operating system default output device.
    SystemDefault,
    /// Open the enumerated device at `index` matching the requested `name`.
    Named { index: usize, name: Str },
    /// The previously selected named device is gone; fall back cleanly to the system default device.
    FallbackToDefault { missing_name: Str },
}

/// Resolves `selection` against `devices`, falling back to [`ResolvedDeviceTarget::FallbackToDefault`] when a named
/// device is no longer present.
#[must_use]
pub fn resolve_device_target(selection: &AudioDeviceSelection, devices: &[AudioOutputDevice]) -> ResolvedDeviceTarget {
    match selection {
        AudioDeviceSelection::SystemDefault => ResolvedDeviceTarget::SystemDefault,
        AudioDeviceSelection::Named(wanted) => {
            if let Some(index) = devices.iter().position(|device| device.name == *wanted) {
                ResolvedDeviceTarget::Named { index, name: wanted.clone() }
            } else {
                ResolvedDeviceTarget::FallbackToDefault { missing_name: wanted.clone() }
            }
        }
    }
}

/// When the host should attempt automatic audio stream recovery.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum RecoverySchedule {
    /// No automatic recovery is pending.
    #[default]
    Idle,
    /// Recover as soon as the desktop loop handles the wake.
    Immediate,
    /// Wait until monotonic `nanos` before retrying after a failed reopen.
    BackoffUntil { nanos: u64 },
}

/// Result of attempting to open a hardware output stream for one recovery or switch cycle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenDeviceOutcome {
    /// A hardware output stream opened and started cleanly.
    Opened { device_name: Str, sample_rate_hertz: u32, channel_count: u16, fallback_from: AudioOutputNotice },
    /// Opening or starting the hardware output stream failed.
    Failed { reason: AudioInactiveReason, fallback_from: AudioOutputNotice },
}

/// Pure, hardware-free state machine tracking audio output status, device list, selection, master level, and
/// automatic stream-recovery backoff.
#[derive(Debug, Clone, PartialEq)]
pub struct RecoveryStateMachine {
    revision: u64,
    status: AudioOutputStatus,
    selection: AudioDeviceSelection,
    devices: Vec<AudioOutputDevice>,
    master_gain: f32,
    muted: bool,
    notice: AudioOutputNotice,
    schedule: RecoverySchedule,
    consecutive_failures: u32,
}

impl Default for RecoveryStateMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl RecoveryStateMachine {
    /// Creates an initial state machine targeting [`AudioDeviceSelection::SystemDefault`] at unity unmuted gain.
    #[must_use]
    pub fn new() -> Self {
        Self {
            revision: 0,
            status: AudioOutputStatus::Inactive { reason: AudioInactiveReason::NotConfigured },
            selection: AudioDeviceSelection::SystemDefault,
            devices: Vec::new(),
            master_gain: 1.0,
            muted: false,
            notice: AudioOutputNotice::None,
            schedule: RecoverySchedule::Idle,
            consecutive_failures: 0,
        }
    }

    /// Current routing selection.
    #[must_use]
    pub const fn selection(&self) -> &AudioDeviceSelection {
        &self.selection
    }

    /// Current recovery schedule.
    #[must_use]
    pub const fn schedule(&self) -> RecoverySchedule {
        self.schedule
    }

    /// Whether a recovery attempt is due at monotonic `now_nanos`.
    #[must_use]
    pub const fn is_recovery_due(&self, now_nanos: u64) -> bool {
        match self.schedule {
            RecoverySchedule::Idle => false,
            RecoverySchedule::Immediate => true,
            RecoverySchedule::BackoffUntil { nanos } => now_nanos >= nanos,
        }
    }

    /// Records a stream error that requires recovery, scheduling an immediate reopen.
    pub fn request_recovery(&mut self) {
        self.consecutive_failures = 0;
        self.schedule = RecoverySchedule::Immediate;
    }

    /// Updates the desired device selection and clears prior fallback notices.
    pub fn set_selection(&mut self, selection: AudioDeviceSelection) {
        self.selection = selection;
        self.notice = AudioOutputNotice::None;
        self.consecutive_failures = 0;
        self.schedule = RecoverySchedule::Idle;
    }

    /// Replaces the enumerated device list without reopening the stream.
    pub fn set_devices(&mut self, devices: Vec<AudioOutputDevice>) {
        self.devices = devices;
        self.bump_revision();
    }

    /// Updates master gain (`0.0..=1.0`) and bumps snapshot revision.
    pub fn set_master_gain(&mut self, gain: f32) -> f32 {
        let clamped = sanitize_master_gain(gain);
        self.master_gain = clamped;
        self.bump_revision();

        clamped
    }

    /// Updates muted flag and bumps snapshot revision.
    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
        self.bump_revision();
    }

    /// Dismisses any active notice.
    pub fn dismiss_notice(&mut self) {
        if self.notice.is_present() {
            self.notice = AudioOutputNotice::None;
            self.bump_revision();
        }
    }

    /// Applies the outcome of opening or recovering a hardware output stream.
    ///
    /// When `automatic` is `true` and opening failed, schedules bounded exponential backoff up to
    /// [`MAX_AUTO_RECOVERY_ATTEMPTS`] consecutive failures.
    pub fn apply_open_outcome(
        &mut self,
        devices: Vec<AudioOutputDevice>,
        outcome: OpenDeviceOutcome,
        automatic: bool,
        now_nanos: u64,
    ) {
        self.devices = devices;

        match outcome {
            OpenDeviceOutcome::Opened { device_name, sample_rate_hertz, channel_count, fallback_from } => {
                if fallback_from.is_present() {
                    self.selection = AudioDeviceSelection::SystemDefault;
                    self.notice = fallback_from;
                } else {
                    self.notice = AudioOutputNotice::None;
                }
                self.status = AudioOutputStatus::Active { device_name, sample_rate_hertz, channel_count };
                self.consecutive_failures = 0;
                self.schedule = RecoverySchedule::Idle;
            }
            OpenDeviceOutcome::Failed { reason, fallback_from } => {
                if fallback_from.is_present() {
                    self.selection = AudioDeviceSelection::SystemDefault;
                    self.notice = fallback_from;
                }
                self.status = AudioOutputStatus::Inactive { reason };
                if automatic {
                    self.consecutive_failures = self.consecutive_failures.saturating_add(1);
                    if self.consecutive_failures < MAX_AUTO_RECOVERY_ATTEMPTS {
                        let backoff = retry_backoff_nanos(self.consecutive_failures);
                        self.schedule = RecoverySchedule::BackoffUntil { nanos: now_nanos.saturating_add(backoff) };
                    } else {
                        self.schedule = RecoverySchedule::Idle;
                        if !self.notice.is_present() {
                            self.notice = AudioOutputNotice::Message(Str::from_static(
                                "Audio output recovery failed after multiple attempts. Select a device or click Reconnect.",
                            ));
                        }
                    }
                } else {
                    self.consecutive_failures = 0;
                    self.schedule = RecoverySchedule::Idle;
                }
            }
        }

        self.bump_revision();
    }

    /// Builds a fallback notice for a missing named output device.
    #[must_use]
    pub fn fallback_notice(missing_name: &Str) -> AudioOutputNotice {
        AudioOutputNotice::Message(text!(
            "Output device '{}' is unavailable; switched to System Default.",
            missing_name.as_str()
        ))
    }

    /// Current portable snapshot for Studio UI and observers.
    #[must_use]
    pub fn snapshot(&self) -> AudioSettingsSnapshot {
        AudioSettingsSnapshot {
            revision: self.revision,
            status: self.status.clone(),
            selection: self.selection.clone(),
            devices: self.devices.clone(),
            master_gain: self.master_gain,
            muted: self.muted,
            notice: self.notice.clone(),
        }
    }

    fn bump_revision(&mut self) {
        self.revision = self.revision.saturating_add(1);
    }
}

/// Computes bounded exponential backoff in nanoseconds for failure attempt `attempt` (`1`-based).
#[must_use]
pub const fn retry_backoff_nanos(attempt: u32) -> u64 {
    let raw_shift = attempt.saturating_sub(1);
    let shift = if raw_shift > 4 {
        4
    } else {
        raw_shift
    };
    let scaled = INITIAL_RETRY_BACKOFF_NANOS.saturating_mul(1_u64 << shift);
    if scaled > MAX_RETRY_BACKOFF_NANOS {
        MAX_RETRY_BACKOFF_NANOS
    } else {
        scaled
    }
}
