//! Real-time native desktop audio output backed by `cpal` (ADR-0073 §6).
//!
//! When a desktop program lists [`Audio`](aethereal_audio::Audio), its bootstrap serves an [`AudioSink`] to the
//! desktop host. [`AudioOutput::open`] queries the selected `cpal` output device (defaulting to
//! [`AudioDeviceSelection::SystemDefault`](aethereal_audio::AudioDeviceSelection::SystemDefault)), selects a stream
//! configuration matching the mixer sample rate when available, preallocates a reusable stereo scratch buffer before
//! opening the stream, and shares `AudioSink` with the `cpal` data callback via a non-blocking `try_lock()` so zero
//! heap allocations or blocking waits occur on the real-time audio thread.
//!
//! When the operating system switches or disconnects the active output device (such as connecting or unplugging
//! headphones on macOS), the error callback sets an atomic recovery flag and wakes the desktop event loop to tear down
//! the dead stream and reopen cleanly off the real-time thread, updating the mixer sample rate if the new device uses a
//! different rate. Transient buffer underrun/overrun errors (`Xrun`) are rate-limited and coalesced instead of flooding
//! stderr.
//!
//! On headless machines or containers without an output device, [`AudioOutput::open`] logs a warning and degrades
//! cleanly to an inactive handle rather than failing desktop startup.

pub mod recovery;
#[cfg(test)]
mod tests;

use aethereal_audio::{
    AudioInactiveReason, AudioOutputCommand, AudioOutputDevice, AudioOutputHost, AudioOutputNotice, AudioOutputStatus,
    AudioSettingsSnapshot, AudioSink, DEFAULT_MAX_BLOCK_FRAMES, MasterOutputControl,
};
use aethereal_chassis_headless::Monotonic;
use aethereal_data::Str;
use aethereal_substrate::Clock;
use core::fmt;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering, fence};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, SampleFormat, SizedSample, Stream, SupportedStreamConfig, SupportedStreamConfigRange};
use recovery::{
    ERROR_LOG_INTERVAL_NANOS, ErrorLogDecision, OpenDeviceOutcome, RateLimitedErrorLog, RecoverySchedule,
    RecoveryStateMachine, ResolvedDeviceTarget, StreamErrorClass, classify_stream_error, resolve_device_target,
};
use std::env;
use std::ffi::OsString;
use std::io::{self, Write as _};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};

/// Number of interleaved stereo `f32` samples preallocated for the `cpal` output callback scratch buffer.
const SCRATCH_SAMPLES: usize = DEFAULT_MAX_BLOCK_FRAMES * 2;

/// Lifecycle state of the `cpal` hardware stream owned by [`ManagedAudioOutput`].
enum LiveStream {
    /// No hardware stream is currently running, but the controller may open or recover one.
    Stopped,
    /// A hardware stream is currently running.
    Running { _stream: Stream },
    /// The owning [`AudioOutput`] was dropped; no replacement stream may ever be opened.
    Closed,
}

/// Optional observer callback invoked whenever host audio output state changes.
enum SnapshotListener {
    Unset,
    Notify(Arc<dyn Fn(AudioSettingsSnapshot) + Send + Sync>),
}

/// Monotonic watermark preventing stale out-of-order snapshots from overwriting newer ones on the listener feed.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum LastNotifiedRevision {
    #[default]
    Never,
    At(u64),
}

/// Serialized listener delivery state.
struct ListenerDelivery {
    target: SnapshotListener,
    last_notified: LastNotifiedRevision,
}

impl Default for ListenerDelivery {
    fn default() -> Self {
        Self { target: SnapshotListener::Unset, last_notified: LastNotifiedRevision::Never }
    }
}

/// Mutable host-side audio output state serialized strictly off the real-time audio callback thread.
struct ManagedState {
    stream: LiveStream,
    machine: RecoveryStateMachine,
}

/// Shared, thread-safe desktop audio controller backing both [`AudioOutput`] and [`AudioOutputHost`].
struct ManagedAudioOutput {
    /// Shared real-time mixer sink.
    ///
    /// Mutex rather than one-mail-at-a-time: the OS `cpal` audio callback thread renders from this sink asynchronously
    /// using strictly non-blocking `try_lock()`, while host device switching only locks it after dropping the prior
    /// `cpal::Stream` so sample-rate reconfiguration happens uncontended off the real-time thread.
    sink: Arc<Mutex<AudioSink>>,
    master_output: MasterOutputControl,
    /// Atomic flag set by the `cpal` error callback when device change or stream invalidation requires recovery.
    ///
    /// Atomic rather than one-mail-at-a-time: written asynchronously from `cpal`'s OS callback thread and read on the
    /// desktop event loop without locking.
    recovery_requested: AtomicBool,
    /// Monotonic generation bumped inside `self.state.lock()` before dropping an old stream so late callbacks from a
    /// prior stream are ignored and concurrent reopens never tag a newer stream with an older generation.
    ///
    /// Atomic rather than one-mail-at-a-time: read asynchronously from `cpal`'s OS callback thread.
    stream_generation: AtomicU64,
    /// Lock-free mirror of `machine.schedule()`'s `BackoffUntil { nanos }` (`0` = none, `nanos + 1` = scheduled).
    ///
    /// Atomic rather than one-mail-at-a-time: read twice per `about_to_wait` on `winit`'s event loop so slow OS audio
    /// device opens holding `self.state` on a background thread never stall the UI event loop.
    next_retry_at_nanos_plus_one: AtomicU64,
    xrun_log_limiter: RateLimitedErrorLog,
    other_log_limiter: RateLimitedErrorLog,
    clock: Monotonic,
    /// Single-assignment event-loop wake callback invoked lock-free from `cpal`'s error callback thread.
    ///
    /// `OnceLock` rather than a mutex: eliminates both `try_lock()` dropped wakes and holding a lock across `wake()`.
    waker: OnceLock<Arc<dyn Fn() + Send + Sync>>,
    /// Serialized listener pushing strictly monotonic [`AudioSettingsSnapshot`]s back to the Studio audio bridge.
    ///
    /// Mutex rather than one-mail-at-a-time: registered from a compute job and invoked from desktop recovery or
    /// control threads strictly after releasing `self.state`, never nested with `self.state`.
    listener: Mutex<ListenerDelivery>,
    /// Host stream handle and recovery state machine.
    ///
    /// Mutex rather than one-mail-at-a-time: accessed from both the desktop event loop (recovery) and compute jobs
    /// (`AudioOutputHost::apply`), never from the real-time audio callback thread.
    state: Mutex<ManagedState>,
}

/// Service adapter exposing [`ManagedAudioOutput`] through `Service<dyn AudioOutputHost>`.
struct DesktopAudioHost {
    managed: Arc<ManagedAudioOutput>,
}

impl AudioOutputHost for DesktopAudioHost {
    fn snapshot(&self) -> AudioSettingsSnapshot {
        self.managed.snapshot()
    }

    fn apply(&self, command: AudioOutputCommand) -> AudioSettingsSnapshot {
        self.managed.apply_command(command)
    }

    fn set_change_listener(&self, listener: Arc<dyn Fn(AudioSettingsSnapshot) + Send + Sync>) {
        self.managed.set_change_listener(listener);
    }
}

/// Live or inactive native desktop audio output controller (ADR-0073 §6).
///
/// Dropping an active `AudioOutput` stops and closes the underlying `cpal::Stream` permanently so lingering
/// `Service<dyn AudioOutputHost>` handles cannot reopen zombie hardware streams after shutdown.
pub struct AudioOutput {
    mode: AudioOutputMode,
}

enum AudioOutputMode {
    Inactive(AudioInactiveReason),
    Managed(Arc<ManagedAudioOutput>),
}

impl Drop for AudioOutput {
    fn drop(&mut self) {
        if let AudioOutputMode::Managed(managed) = &self.mode {
            managed.close();
        }
    }
}

impl AudioOutput {
    /// An inactive audio handle holding no hardware stream.
    #[must_use]
    pub const fn inactive(reason: AudioInactiveReason) -> Self {
        Self { mode: AudioOutputMode::Inactive(reason) }
    }

    /// Opens the system default `cpal` output device for `sink` and starts playback, retaining `sink` for automatic
    /// device-switch recovery and live device switching.
    ///
    /// Preallocates the stereo render scratch buffer before building the stream so the real-time callback performs
    /// zero heap allocations. If no audio output device exists or starting the stream fails, logs a warning and
    /// degrades gracefully to an inactive status while remaining ready to reconnect later.
    #[must_use]
    pub fn open(sink: AudioSink) -> Self {
        let managed = ManagedAudioOutput::new(sink);
        let _ = managed.reopen_stream(false, false);

        Self { mode: AudioOutputMode::Managed(managed) }
    }

    /// Returns a `Service<dyn AudioOutputHost>` implementation backed by this desktop output when `Audio` is configured.
    #[must_use]
    pub fn host_service(&self) -> Option<Arc<dyn AudioOutputHost>> {
        match &self.mode {
            AudioOutputMode::Inactive(_) => None,
            AudioOutputMode::Managed(managed) => Some(Arc::new(DesktopAudioHost { managed: Arc::clone(managed) })),
        }
    }

    /// Registers the event-loop wake callback invoked whenever `cpal` signals device-switch recovery.
    ///
    /// Immediately invokes `waker` if an OS route change already set `recovery_requested` between `AudioOutput::open`
    /// and this registration, preventing lost startup wakeups.
    pub fn set_recovery_waker(&self, waker: Arc<dyn Fn() + Send + Sync>) {
        if let AudioOutputMode::Managed(managed) = &self.mode {
            managed.set_recovery_waker(waker);
        }
    }

    /// Fast lock-free check indicating whether automatic stream recovery was requested by `cpal`.
    #[must_use]
    pub fn is_recovery_pending(&self) -> bool {
        match &self.mode {
            AudioOutputMode::Inactive(_) => false,
            AudioOutputMode::Managed(managed) => managed.recovery_requested.load(Ordering::Acquire),
        }
    }

    /// Lock-free read of the next monotonic timestamp in nanoseconds when a backed-off automatic recovery retry is
    /// due, if any.
    #[must_use]
    pub fn next_retry_at_nanos(&self) -> Option<u64> {
        let AudioOutputMode::Managed(managed) = &self.mode else {
            return None;
        };
        managed.next_retry_at_nanos()
    }

    /// Tears down a dead stream and reopens the selected output device when `cpal` requested recovery or a retry
    /// backoff has elapsed.
    pub fn recover_if_needed(&self) {
        if let AudioOutputMode::Managed(managed) = &self.mode {
            managed.recover_if_needed();
        }
    }

    /// Latest portable audio output snapshot.
    #[must_use]
    pub fn snapshot(&self) -> AudioSettingsSnapshot {
        match &self.mode {
            AudioOutputMode::Inactive(reason) => AudioSettingsSnapshot {
                status: AudioOutputStatus::Inactive { reason: *reason },
                ..AudioSettingsSnapshot::default()
            },
            AudioOutputMode::Managed(managed) => managed.snapshot(),
        }
    }

    /// Whether a live hardware output stream is currently running.
    #[must_use]
    pub fn is_active(&self) -> bool {
        matches!(self.snapshot().status, AudioOutputStatus::Active { .. })
    }

    /// Why this output handle is inactive, or `None` when a live hardware stream is active.
    #[must_use]
    pub fn inactive_reason(&self) -> Option<AudioInactiveReason> {
        match self.snapshot().status {
            AudioOutputStatus::Active { .. } => None,
            AudioOutputStatus::Inactive { reason } => Some(reason),
        }
    }

    /// Active stream sample rate in hertz, or `None` when inactive.
    #[must_use]
    pub fn sample_rate_hertz(&self) -> Option<u32> {
        match self.snapshot().status {
            AudioOutputStatus::Active { sample_rate_hertz, .. } => Some(sample_rate_hertz),
            AudioOutputStatus::Inactive { .. } => None,
        }
    }

    /// Active stream channel count, or `None` when inactive.
    #[must_use]
    pub fn channel_count(&self) -> Option<u16> {
        match self.snapshot().status {
            AudioOutputStatus::Active { channel_count, .. } => Some(channel_count),
            AudioOutputStatus::Inactive { .. } => None,
        }
    }
}

impl ManagedAudioOutput {
    fn new(sink: AudioSink) -> Arc<Self> {
        let master_output = sink.master_output();
        Arc::new(Self {
            sink: Arc::new(Mutex::new(sink)),
            master_output,
            recovery_requested: AtomicBool::new(false),
            stream_generation: AtomicU64::new(0),
            next_retry_at_nanos_plus_one: AtomicU64::new(0),
            xrun_log_limiter: RateLimitedErrorLog::new(ERROR_LOG_INTERVAL_NANOS),
            other_log_limiter: RateLimitedErrorLog::new(ERROR_LOG_INTERVAL_NANOS),
            clock: Monotonic::new(),
            waker: OnceLock::new(),
            listener: Mutex::new(ListenerDelivery::default()),
            state: Mutex::new(ManagedState { stream: LiveStream::Stopped, machine: RecoveryStateMachine::new() }),
        })
    }

    fn sync_next_retry_atomic(&self, schedule: RecoverySchedule) {
        let encoded = match schedule {
            RecoverySchedule::BackoffUntil { nanos } => nanos.saturating_add(1),
            RecoverySchedule::Idle | RecoverySchedule::Immediate => 0,
        };
        self.next_retry_at_nanos_plus_one.store(encoded, Ordering::Release);
    }

    fn next_retry_at_nanos(&self) -> Option<u64> {
        let encoded = self.next_retry_at_nanos_plus_one.load(Ordering::Acquire);
        encoded.checked_sub(1)
    }

    fn set_recovery_waker(&self, waker: Arc<dyn Fn() + Send + Sync>) {
        let _ = self.waker.set(waker);
        // Full sequential fence pairs with `recovery_requested.swap(true, SeqCst)` in `handle_stream_error` so on
        // weakly ordered CPUs (ARM64) neither side can miss the other's publication.
        fence(Ordering::SeqCst);
        if self.recovery_requested.load(Ordering::SeqCst) {
            if let Some(wake) = self.waker.get() {
                wake();
            }
        }
    }

    fn snapshot(&self) -> AudioSettingsSnapshot {
        let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        guard.machine.snapshot()
    }

    fn set_change_listener(&self, listener: Arc<dyn Fn(AudioSettingsSnapshot) + Send + Sync>) {
        let mut guard = self.listener.lock().unwrap_or_else(PoisonError::into_inner);
        guard.target = SnapshotListener::Notify(listener);
        guard.last_notified = LastNotifiedRevision::Never;
    }

    fn notify_listener(&self, snapshot: AudioSettingsSnapshot) {
        // Hold `self.listener` across monotonicity check + non-reentrant notification (never nested with `self.state`)
        // so concurrent threads cannot deliver a stale snapshot after a newer revision.
        let mut guard = self.listener.lock().unwrap_or_else(PoisonError::into_inner);
        if matches!(guard.target, SnapshotListener::Unset) {
            return;
        }
        if let LastNotifiedRevision::At(last) = guard.last_notified {
            if snapshot.revision <= last {
                return;
            }
        }
        guard.last_notified = LastNotifiedRevision::At(snapshot.revision);
        if let SnapshotListener::Notify(cb) = &guard.target {
            cb(snapshot);
        }
    }

    fn close(&self) {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        self.stream_generation.fetch_add(1, Ordering::AcqRel);
        self.recovery_requested.store(false, Ordering::Release);
        self.next_retry_at_nanos_plus_one.store(0, Ordering::Release);
        guard.stream = LiveStream::Closed;
    }

    fn handle_stream_error(&self, generation: u64, error: &cpal::Error) {
        if self.stream_generation.load(Ordering::Acquire) != generation {
            return;
        }

        let now_nanos = self.clock.nanos();
        let message = error.to_string();
        match classify_stream_error(error.kind(), &message) {
            StreamErrorClass::RecoveryNeeded => {
                let first_request = !self.recovery_requested.swap(true, Ordering::SeqCst);
                // Pairs with `fence(SeqCst)` in `set_recovery_waker` to form a full Dekker barrier across
                // `recovery_requested` and `waker` on weakly ordered architectures.
                fence(Ordering::SeqCst);
                if first_request {
                    log_audio_warning(format_args!("audio output route changed ({error}); scheduling stream recovery"));
                    if let Some(wake) = self.waker.get() {
                        wake();
                    }
                }
            }
            StreamErrorClass::TransientXrun => {
                if let ErrorLogDecision::Emit { suppressed_since_last } = self.xrun_log_limiter.record_at(now_nanos) {
                    log_rate_limited_stream_error(error, suppressed_since_last);
                }
            }
            StreamErrorClass::Other => {
                if let ErrorLogDecision::Emit { suppressed_since_last } = self.other_log_limiter.record_at(now_nanos) {
                    log_rate_limited_stream_error(error, suppressed_since_last);
                }
            }
        }
    }

    fn recover_if_needed(self: &Arc<Self>) {
        let now_nanos = self.clock.nanos();
        let should_run = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if matches!(guard.stream, LiveStream::Closed) {
                self.recovery_requested.store(false, Ordering::Release);
                self.next_retry_at_nanos_plus_one.store(0, Ordering::Release);
                return;
            }
            if self.recovery_requested.swap(false, Ordering::AcqRel) {
                guard.machine.request_recovery();
                self.sync_next_retry_atomic(guard.machine.schedule());
            }
            guard.machine.is_recovery_due(now_nanos)
        };
        if should_run {
            let _ = self.reopen_stream(true, true);
        }
    }

    fn apply_command(self: &Arc<Self>, command: AudioOutputCommand) -> AudioSettingsSnapshot {
        match command {
            AudioOutputCommand::RefreshDevices => {
                let devices = enumerate_output_device_descriptors().devices;
                let snapshot = {
                    let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                    guard.machine.set_devices(devices);
                    guard.machine.snapshot()
                };
                self.notify_listener(snapshot.clone());
                snapshot
            }
            AudioOutputCommand::Reconnect => self.reopen_stream(false, true),
            AudioOutputCommand::SelectDevice(selection) => {
                {
                    let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                    if matches!(guard.stream, LiveStream::Closed) {
                        return guard.machine.snapshot();
                    }
                    guard.machine.set_selection(selection);
                    self.sync_next_retry_atomic(guard.machine.schedule());
                }
                self.reopen_stream(false, true)
            }
            AudioOutputCommand::SetMasterGain(gain) => {
                let snapshot = {
                    let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                    let clamped = self.master_output.set_gain(gain);
                    let _ = guard.machine.set_master_gain(clamped);
                    guard.machine.snapshot()
                };
                self.notify_listener(snapshot.clone());
                snapshot
            }
            AudioOutputCommand::SetMuted(muted) => {
                let snapshot = {
                    let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                    self.master_output.set_muted(muted);
                    guard.machine.set_muted(muted);
                    guard.machine.snapshot()
                };
                self.notify_listener(snapshot.clone());
                snapshot
            }
            AudioOutputCommand::DismissNotice => {
                let snapshot = {
                    let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                    guard.machine.dismiss_notice();
                    guard.machine.snapshot()
                };
                self.notify_listener(snapshot.clone());
                snapshot
            }
        }
    }

    fn reopen_stream(self: &Arc<Self>, automatic: bool, notify: bool) -> AudioSettingsSnapshot {
        let now_nanos = self.clock.nanos();

        let snapshot = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if matches!(guard.stream, LiveStream::Closed) {
                return guard.machine.snapshot();
            }

            // Bump generation and tear down any prior hardware stream strictly under `self.state` so concurrent
            // reopens never tag a newer stream with an older generation or clobber a fresh stream's flags.
            let next_generation = self.stream_generation.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
            guard.stream = LiveStream::Stopped;
            self.recovery_requested.store(false, Ordering::Release);
            self.xrun_log_limiter.reset();
            self.other_log_limiter.reset();

            let enumerated = enumerate_output_device_descriptors();
            let resolved = resolve_device_target(guard.machine.selection(), &enumerated.devices);
            let (chosen_device, fallback_notice) = match resolved {
                ResolvedDeviceTarget::SystemDefault => (enumerated.default_device, AudioOutputNotice::None),
                ResolvedDeviceTarget::Named { index, .. } => {
                    (enumerated.raw_devices.into_iter().nth(index), AudioOutputNotice::None)
                }
                ResolvedDeviceTarget::FallbackToDefault { missing_name } => {
                    let notice = RecoveryStateMachine::fallback_notice(&missing_name);
                    log_audio_warning(format_args!(
                        "selected audio output device '{}' is unavailable; falling back to system default",
                        missing_name.as_str()
                    ));
                    (enumerated.default_device, notice)
                }
            };

            let (live_stream, outcome) = match chosen_device {
                None => {
                    log_audio_warning(format_args!(
                        "no default audio output device available; continuing without hardware audio"
                    ));
                    (
                        LiveStream::Stopped,
                        OpenDeviceOutcome::Failed {
                            reason: AudioInactiveReason::NoOutputDevice,
                            fallback_from: fallback_notice,
                        },
                    )
                }
                Some(device) => self.open_device_stream(&device, next_generation, fallback_notice),
            };

            guard.stream = live_stream;
            guard.machine.apply_open_outcome(enumerated.devices, outcome, automatic, now_nanos);
            self.sync_next_retry_atomic(guard.machine.schedule());
            guard.machine.snapshot()
        };

        if notify {
            self.notify_listener(snapshot.clone());
        }

        snapshot
    }

    fn open_device_stream(
        self: &Arc<Self>,
        device: &Device,
        generation: u64,
        fallback_from: AudioOutputNotice,
    ) -> (LiveStream, OpenDeviceOutcome) {
        let device_name = device_display_name(device);
        let target_sample_rate_hertz = {
            let sink_guard = self.sink.lock().unwrap_or_else(PoisonError::into_inner);
            sink_guard.engine().sample_rate_hertz()
        };

        let supported: Vec<SupportedStreamConfigRange> = match device.supported_output_configs() {
            Ok(configs) => configs.collect(),
            Err(error) => {
                log_audio_warning(format_args!("could not query audio output configs: {error}"));
                Vec::new()
            }
        };
        let default_config = device.default_output_config().ok();
        let selected = select_output_config(&supported, default_config, target_sample_rate_hertz);
        let Some(selected) = selected else {
            log_audio_warning(format_args!(
                "audio output device '{}' offered no supported configuration; continuing without hardware audio",
                device_name.as_str()
            ));
            return (
                LiveStream::Stopped,
                OpenDeviceOutcome::Failed { reason: AudioInactiveReason::NoSupportedConfig, fallback_from },
            );
        };

        let actual_sample_rate_hertz = selected.config.sample_rate();
        if actual_sample_rate_hertz != target_sample_rate_hertz {
            log_audio_warning(format_args!(
                "audio output device '{}' uses {actual_sample_rate_hertz} Hz (mixer was {target_sample_rate_hertz} Hz); reconfiguring mixer sample rate",
                device_name.as_str()
            ));
            let mut sink_guard = self.sink.lock().unwrap_or_else(PoisonError::into_inner);
            sink_guard.set_sample_rate_hertz(actual_sample_rate_hertz);
        }

        let channel_count = selected.config.channels();
        let sample_format = selected.config.sample_format();
        let scratch = vec![0.0_f32; SCRATCH_SAMPLES];
        let weak_self = Arc::downgrade(self);
        let stream = match build_output_stream_for_config(
            device,
            selected.config,
            Arc::clone(&self.sink),
            scratch,
            weak_self,
            generation,
        ) {
            Ok(stream) => stream,
            Err(error) => {
                log_audio_warning(format_args!(
                    "failed to open audio output stream on '{}' ({actual_sample_rate_hertz} Hz, {channel_count} ch, {sample_format}): {error}",
                    device_name.as_str()
                ));
                return (
                    LiveStream::Stopped,
                    OpenDeviceOutcome::Failed { reason: AudioInactiveReason::StreamStartFailed, fallback_from },
                );
            }
        };

        if let Err(error) = stream.play() {
            log_audio_warning(format_args!(
                "failed to start audio output stream on '{}': {error}",
                device_name.as_str()
            ));
            return (
                LiveStream::Stopped,
                OpenDeviceOutcome::Failed { reason: AudioInactiveReason::StreamStartFailed, fallback_from },
            );
        }

        (
            LiveStream::Running { _stream: stream },
            OpenDeviceOutcome::Opened {
                device_name,
                sample_rate_hertz: actual_sample_rate_hertz,
                channel_count,
                fallback_from,
            },
        )
    }
}

struct EnumeratedOutputs {
    default_device: Option<Device>,
    raw_devices: Vec<Device>,
    devices: Vec<AudioOutputDevice>,
}

fn enumerate_output_device_descriptors() -> EnumeratedOutputs {
    let host = cpal::default_host();
    let default_device = host.default_output_device();
    let default_name = default_device.as_ref().map(device_display_name);

    let mut raw_devices = Vec::new();
    let mut devices = Vec::new();
    if let Ok(iter) = host.output_devices() {
        for device in iter {
            let name = device_display_name(&device);
            let is_default = default_name.as_ref().is_some_and(|def| *def == name);
            devices.push(AudioOutputDevice { name, is_default });
            raw_devices.push(device);
        }
    }

    EnumeratedOutputs { default_device, raw_devices, devices }
}

fn device_display_name(device: &Device) -> Str {
    match device.description() {
        Ok(desc) => {
            let name = desc.name().trim();
            if name.is_empty() {
                Str::from_static("Audio Output")
            } else {
                Str::copy_str(name)
            }
        }
        Err(_) => Str::from_static("Audio Output"),
    }
}

/// Output stream configuration chosen by [`select_output_config`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectedOutputConfig {
    /// Concrete `cpal` stream configuration ready to open.
    pub config: SupportedStreamConfig,
    /// Whether `config.sample_rate()` matches the mixer engine sample rate exactly.
    pub rate_matched: bool,
}

/// Selects the best supported output stream configuration for `target_sample_rate_hertz`.
///
/// Prefers configurations supporting `target_sample_rate_hertz` in stereo `F32`, then stereo `I16` / `U16` / `I32` /
/// `F64`, then any matching channel layout at `target_sample_rate_hertz`. Falls back to `default_config` when no
/// supported range includes the target sample rate.
#[must_use]
pub fn select_output_config(
    supported: &[SupportedStreamConfigRange],
    default_config: Option<SupportedStreamConfig>,
    target_sample_rate_hertz: u32,
) -> Option<SelectedOutputConfig> {
    let mut best: Option<((u8, u8, u16), SupportedStreamConfigRange)> = None;
    for &range in supported {
        if !range.contains_rate(target_sample_rate_hertz) {
            continue;
        }
        let Some(rank) = config_rank(range.channels(), range.sample_format()) else {
            continue;
        };
        let is_better = match best {
            None => true,
            Some((best_rank, _)) => rank < best_rank,
        };
        if is_better {
            best = Some((rank, range));
        }
    }

    if let Some((_, range)) = best {
        if let Some(config) = range.try_with_sample_rate(target_sample_rate_hertz) {
            return Some(SelectedOutputConfig { config, rate_matched: true });
        }
    }

    let fallback = default_config?;
    let _ = config_rank(fallback.channels(), fallback.sample_format())?;
    let rate_matched = fallback.sample_rate() == target_sample_rate_hertz;

    Some(SelectedOutputConfig { config: fallback, rate_matched })
}

/// Renders stereo audio from `sink` into an arbitrary interleaved hardware buffer `out` with zero heap allocations.
///
/// Chunks `out` to at most `scratch.len() / 2` stereo frames per `sink.process_block` call, mapping stereo `(L, R)`
/// onto mono (`0.5 * (L + R)`), stereo (`(L, R)`), or multi-channel (`(L, R)` on channels 0–1 and `0.0` on extra
/// channels). Any trailing partial frame is zeroed cleanly.
pub fn render_into_output_slice<S>(
    sink: &mut AudioSink,
    scratch: &mut [f32],
    out: &mut [S],
    channel_count: usize,
    convert: impl Fn(f32) -> S,
) {
    if channel_count == 0 || out.is_empty() {
        return;
    }

    let max_scratch_frames = scratch.len() / 2;
    if max_scratch_frames == 0 {
        for sample in out {
            *sample = convert(0.0);
        }
        return;
    }

    let total_frames = out.len() / channel_count;
    let mut rendered_frames = 0_usize;
    while rendered_frames < total_frames {
        let frames = (total_frames - rendered_frames).min(max_scratch_frames);
        let stereo_slice = &mut scratch[..frames * 2];
        sink.process_block(stereo_slice);

        let out_start = rendered_frames * channel_count;
        let out_end = (rendered_frames + frames) * channel_count;
        let out_chunk = &mut out[out_start..out_end];

        if channel_count == 1 {
            for frame in 0..frames {
                let left = stereo_slice[frame * 2];
                let right = stereo_slice[frame * 2 + 1];
                out_chunk[frame] = convert(0.5 * (left + right));
            }
        } else if channel_count == 2 {
            for frame in 0..frames {
                let base = frame * 2;
                out_chunk[base] = convert(stereo_slice[base]);
                out_chunk[base + 1] = convert(stereo_slice[base + 1]);
            }
        } else {
            for frame in 0..frames {
                let stereo_base = frame * 2;
                let out_base = frame * channel_count;
                out_chunk[out_base] = convert(stereo_slice[stereo_base]);
                out_chunk[out_base + 1] = convert(stereo_slice[stereo_base + 1]);
                for extra in &mut out_chunk[out_base + 2..out_base + channel_count] {
                    *extra = convert(0.0);
                }
            }
        }

        rendered_frames += frames;
    }

    for trailing in &mut out[total_frames * channel_count..] {
        *trailing = convert(0.0);
    }
}

/// Clamps finite samples into `[-1.0, 1.0]` and replaces `NaN` or infinities with `0.0`.
#[must_use]
pub fn sanitize_sample(sample: f32) -> f32 {
    if sample.is_finite() {
        sample.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

/// Converts a normalized floating-point sample to signed 16-bit PCM without overflow or wraparound.
#[must_use]
pub fn f32_to_i16(sample: f32) -> i16 {
    let clamped = sanitize_sample(sample);
    let scaled = if clamped < 0.0 {
        clamped * 32_768.0
    } else {
        clamped * 32_767.0
    };

    #[allow(clippy::cast_possible_truncation, reason = "clamped into [-1.0, 1.0] before scaling into i16 bounds")]
    let quantized = scaled.round() as i16;

    quantized
}

/// Converts a normalized floating-point sample to unsigned 16-bit PCM (`0.0 -> 32_768`).
#[must_use]
pub fn f32_to_u16(sample: f32) -> u16 {
    f32_to_i16(sample).cast_unsigned() ^ 0x8000
}

/// Converts a normalized floating-point sample to signed 32-bit PCM without overflow or wraparound.
#[must_use]
pub fn f32_to_i32(sample: f32) -> i32 {
    let clamped = f64::from(sanitize_sample(sample));
    let scaled = if clamped < 0.0 {
        clamped * 2_147_483_648.0
    } else {
        clamped * 2_147_483_647.0
    };

    #[allow(clippy::cast_possible_truncation, reason = "clamped into [-1.0, 1.0] before scaling into i32 bounds")]
    let quantized = scaled.round() as i32;

    quantized
}

/// Converts a normalized floating-point sample to `f64` clamped to `[-1.0, 1.0]`.
#[must_use]
pub fn f32_to_f64(sample: f32) -> f64 {
    f64::from(sanitize_sample(sample))
}

/// Platform convention for the default per-user audio asset directory (`<data_dir>/audio`, ADR-0073 §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code, reason = "each variant is selected by target_os and tested across all platforms")]
enum AudioDataPlatform {
    /// `$HOME/Library/Application Support/Aethereal/audio`.
    MacOs,
    /// `%APPDATA%\Aethereal\audio`.
    Windows,
    /// `$XDG_DATA_HOME/aethereal/audio`, or `$HOME/.local/share/aethereal/audio` when unset, empty, or relative.
    Unix,
}

impl AudioDataPlatform {
    /// The platform this desktop build targets.
    #[cfg(target_os = "macos")]
    pub const CURRENT: Self = Self::MacOs;

    /// The platform this desktop build targets.
    #[cfg(target_os = "windows")]
    pub const CURRENT: Self = Self::Windows;

    /// The platform this desktop build targets.
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    pub const CURRENT: Self = Self::Unix;

    /// Resolves `<data_dir>/audio` using `var` to read environment variables.
    #[must_use]
    pub fn audio_assets_dir(self, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
        let env_path = |name: &str| var(name).filter(|value| !value.is_empty()).map(PathBuf::from);

        let base = match self {
            Self::MacOs => {
                env_path("HOME").map(|home| home.join("Library").join("Application Support").join("Aethereal"))
            }
            Self::Windows => env_path("APPDATA").map(|roaming| roaming.join("Aethereal")),
            Self::Unix => env_path("XDG_DATA_HOME")
                .filter(|data| data.is_absolute())
                .or_else(|| env_path("HOME").map(|home| home.join(".local").join("share")))
                .map(|data| data.join("aethereal")),
        };

        base.map(|dir| dir.join("audio"))
    }
}

/// Default per-user audio assets directory (`<data_dir>/audio`) when the platform environment provides one.
#[must_use]
pub fn default_audio_assets_dir() -> Option<PathBuf> {
    AudioDataPlatform::CURRENT.audio_assets_dir(|name| env::var_os(name))
}

/// Ranks `(channel_count, sample_format)` where lower tuples are preferred, or `None` if unsupported.
const fn config_rank(channel_count: u16, sample_format: SampleFormat) -> Option<(u8, u8, u16)> {
    if channel_count == 0 {
        return None;
    }

    let format_rank = match sample_format {
        SampleFormat::F32 => 0,
        SampleFormat::I16 => 1,
        SampleFormat::U16 => 2,
        SampleFormat::I32 => 3,
        SampleFormat::F64 => 4,
        _ => return None,
    };

    let channel_rank = if channel_count == 2 {
        0
    } else if channel_count > 2 {
        1
    } else {
        2
    };

    Some((channel_rank, format_rank, channel_count))
}

fn build_output_stream_for_config(
    device: &Device,
    supported: SupportedStreamConfig,
    sink: Arc<Mutex<AudioSink>>,
    scratch: Vec<f32>,
    managed: Weak<ManagedAudioOutput>,
    generation: u64,
) -> Result<Stream, cpal::Error> {
    let channel_count = usize::from(supported.channels());
    let stream_config = supported.config();

    match supported.sample_format() {
        SampleFormat::F32 => build_typed_output_stream::<f32, _>(
            device,
            stream_config,
            sink,
            scratch,
            channel_count,
            sanitize_sample,
            managed,
            generation,
        ),
        SampleFormat::I16 => build_typed_output_stream::<i16, _>(
            device,
            stream_config,
            sink,
            scratch,
            channel_count,
            f32_to_i16,
            managed,
            generation,
        ),
        SampleFormat::U16 => build_typed_output_stream::<u16, _>(
            device,
            stream_config,
            sink,
            scratch,
            channel_count,
            f32_to_u16,
            managed,
            generation,
        ),
        SampleFormat::I32 => build_typed_output_stream::<i32, _>(
            device,
            stream_config,
            sink,
            scratch,
            channel_count,
            f32_to_i32,
            managed,
            generation,
        ),
        SampleFormat::F64 => build_typed_output_stream::<f64, _>(
            device,
            stream_config,
            sink,
            scratch,
            channel_count,
            f32_to_f64,
            managed,
            generation,
        ),
        other => Err(cpal::Error::with_message(
            cpal::ErrorKind::UnsupportedConfig,
            format!("unsupported audio output sample format: {other}"),
        )),
    }
}

#[allow(clippy::too_many_arguments)]
fn build_typed_output_stream<S, F>(
    device: &Device,
    stream_config: cpal::StreamConfig,
    sink: Arc<Mutex<AudioSink>>,
    mut scratch: Vec<f32>,
    channel_count: usize,
    convert: F,
    managed: Weak<ManagedAudioOutput>,
    generation: u64,
) -> Result<Stream, cpal::Error>
where
    S: SizedSample,
    F: Fn(f32) -> S + Send + 'static,
{
    device.build_output_stream(
        stream_config,
        move |out: &mut [S], _| {
            if let Ok(mut guard) = sink.try_lock() {
                render_into_output_slice(&mut guard, &mut scratch, out, channel_count, &convert);
            } else {
                for sample in out {
                    *sample = convert(0.0);
                }
            }
        },
        move |error| {
            if let Some(managed) = managed.upgrade() {
                managed.handle_stream_error(generation, &error);
            }
        },
        None,
    )
}

fn log_rate_limited_stream_error(error: &cpal::Error, suppressed_since_last: u64) {
    if suppressed_since_last == 0 {
        log_audio_warning(format_args!("audio output stream error: {error}"));
    } else {
        log_audio_warning(format_args!(
            "audio output stream error: {error} ({suppressed_since_last} similar errors suppressed)"
        ));
    }
}

/// Writes a non-panicking warning line to `stderr` (never unwraps or panics on broken pipe).
fn log_audio_warning(message: fmt::Arguments<'_>) {
    let mut stderr = io::stderr();
    let _ = writeln!(stderr, "aethereal-chassis-desktop audio: {message}");
}
