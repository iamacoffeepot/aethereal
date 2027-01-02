//! Unit tests for desktop audio PCM rendering, stream config ranking, device selection/fallback, stream error
//! classification, lock-free underrun log rate-limiting, and recovery backoff state machine.

use super::recovery::{
    ERROR_LOG_INTERVAL_NANOS, ErrorLogDecision, INITIAL_RETRY_BACKOFF_NANOS, MAX_AUTO_RECOVERY_ATTEMPTS,
    OpenDeviceOutcome, RateLimitedErrorLog, RecoverySchedule, RecoveryStateMachine, ResolvedDeviceTarget,
    StreamErrorClass, classify_stream_error, resolve_device_target, retry_backoff_nanos,
};
use super::{
    AudioDataPlatform, AudioOutput, LiveStream, ManagedAudioOutput, f32_to_f64, f32_to_i16, f32_to_i32, f32_to_u16,
    render_into_output_slice, sanitize_sample, select_output_config,
};
use aethereal_audio::{
    AudioBridge, AudioCommand, AudioDeviceSelection, AudioInactiveReason, AudioOutputDevice, AudioOutputNotice,
    AudioOutputStatus, AudioSink, MixerConfig, TrackId, TrackStrip,
};
use aethereal_data::Str;
use cpal::{ErrorKind, SampleFormat, SupportedBufferSize, SupportedStreamConfig, SupportedStreamConfigRange};
use std::ffi::OsString;
use std::path::PathBuf;

/// Creates a deterministic `AudioSink` with one panned note active so `L != R` and audio energy is non-zero.
fn panned_sounding_sink(pan_ratio: f32) -> (AudioBridge, AudioSink) {
    let (bridge, sink) = AudioBridge::pair(MixerConfig::default());
    let track = TrackId(1);
    let strip = TrackStrip { pan_ratio, ..TrackStrip::default() };

    assert!(bridge.send(AudioCommand::CreateTrack { track, instrument: None }).is_ok());
    assert!(bridge.send(AudioCommand::SetTrackStrip { track, strip }).is_ok());
    assert!(bridge.send(AudioCommand::NoteOn { track, pitch_midi: 60, velocity: 0.9, offset_frames: 0 }).is_ok());

    (bridge, sink)
}

#[test]
fn float_stereo_render_matches_audio_sink_process_block_exactly() {
    // Catches channel-indexing or scratch-copy bugs in the stereo f32 callback path.
    let (_ref_bridge, mut ref_sink) = panned_sounding_sink(-0.6);
    let (_out_bridge, mut out_sink) = panned_sounding_sink(-0.6);

    let frames = 128;
    let mut expected = vec![0.0_f32; frames * 2];
    ref_sink.process_block(&mut expected);

    let mut scratch = vec![0.0_f32; 512];
    let mut actual = vec![-9.0_f32; frames * 2];
    render_into_output_slice(&mut out_sink, &mut scratch, &mut actual, 2, sanitize_sample);

    assert_eq!(actual.len(), expected.len());
    assert!(actual.iter().any(|sample| sample.abs() > 1e-4), "expected audible signal");
    for (got, want) in actual.iter().zip(expected.iter()) {
        assert!((got - sanitize_sample(*want)).abs() <= 1e-6);
    }
}

#[test]
fn mono_render_downmixes_left_and_right_average() {
    // Catches mono downmix taking only one channel or summing without 0.5 attenuation.
    let (_ref_bridge, mut ref_sink) = panned_sounding_sink(-0.75);
    let (_out_bridge, mut out_sink) = panned_sounding_sink(-0.75);

    let frames = 96;
    let mut stereo = vec![0.0_f32; frames * 2];
    ref_sink.process_block(&mut stereo);
    assert!(
        stereo.chunks_exact(2).any(|pair| (pair[0] - pair[1]).abs() > 1e-4),
        "panned fixture must have distinct L and R channels"
    );

    let mut scratch = vec![0.0_f32; 256];
    let mut mono = vec![7.0_f32; frames];
    render_into_output_slice(&mut out_sink, &mut scratch, &mut mono, 1, sanitize_sample);

    for frame in 0..frames {
        let expected = sanitize_sample(0.5 * (stereo[frame * 2] + stereo[frame * 2 + 1]));
        assert!((mono[frame] - expected).abs() <= 1e-6);
    }
}

#[test]
fn multichannel_render_writes_stereo_pair_and_zeroes_extra_channels() {
    // Catches stale data or mis-strided writes on 4-channel and 6-channel hardware layouts.
    for channel_count in [4_usize, 6_usize] {
        let (_ref_bridge, mut ref_sink) = panned_sounding_sink(0.5);
        let (_out_bridge, mut out_sink) = panned_sounding_sink(0.5);

        let frames = 64;
        let mut stereo = vec![0.0_f32; frames * 2];
        ref_sink.process_block(&mut stereo);

        let mut scratch = vec![0.0_f32; 256];
        let mut out = vec![42.0_f32; frames * channel_count];
        render_into_output_slice(&mut out_sink, &mut scratch, &mut out, channel_count, sanitize_sample);

        for frame in 0..frames {
            let base = frame * channel_count;
            assert!((out[base] - sanitize_sample(stereo[frame * 2])).abs() <= 1e-6);
            assert!((out[base + 1] - sanitize_sample(stereo[frame * 2 + 1])).abs() <= 1e-6);
            for extra_channel in 2..channel_count {
                assert_eq!(out[base + extra_channel], 0.0, "extra channel {extra_channel} must be silent");
            }
        }
    }
}

#[test]
fn pcm_sample_conversions_stay_bounded_monotonic_and_nan_safe() {
    // Catches integer wraparound at +1.0 / out-of-range inputs and NaN propagation.
    assert_eq!(f32_to_i16(-2.0), i16::MIN);
    assert_eq!(f32_to_i16(-1.0), i16::MIN);
    assert_eq!(f32_to_i16(0.0), 0);
    assert_eq!(f32_to_i16(1.0), i16::MAX);
    assert_eq!(f32_to_i16(2.0), i16::MAX);
    assert_eq!(f32_to_i16(f32::NAN), 0);
    assert_eq!(f32_to_i16(f32::INFINITY), 0);
    assert_eq!(f32_to_i16(f32::NEG_INFINITY), 0);

    assert_eq!(f32_to_u16(-2.0), u16::MIN);
    assert_eq!(f32_to_u16(-1.0), u16::MIN);
    assert_eq!(f32_to_u16(0.0), 32_768);
    assert_eq!(f32_to_u16(1.0), u16::MAX);
    assert_eq!(f32_to_u16(2.0), u16::MAX);
    assert_eq!(f32_to_u16(f32::NAN), 32_768);

    assert_eq!(f32_to_i32(-1.0), i32::MIN);
    assert_eq!(f32_to_i32(0.0), 0);
    assert_eq!(f32_to_i32(1.0), i32::MAX);
    assert_eq!(f32_to_i32(f32::NAN), 0);

    assert_eq!(f32_to_f64(f32::NAN), 0.0);
    assert_eq!(f32_to_f64(1.5), 1.0);
    assert_eq!(f32_to_f64(-1.5), -1.0);

    let (_i16_bridge, mut i16_sink) = panned_sounding_sink(0.25);
    let mut scratch = vec![0.0_f32; 256];
    let mut signed_pcm = vec![0_i16; 128 * 2];
    render_into_output_slice(&mut i16_sink, &mut scratch, &mut signed_pcm, 2, f32_to_i16);
    assert!(signed_pcm.iter().any(|&sample| sample != 0), "i16 output must carry audible signal");

    let (_u16_bridge, mut u16_sink) = panned_sounding_sink(0.25);
    let mut unsigned_pcm = vec![0_u16; 128 * 2];
    render_into_output_slice(&mut u16_sink, &mut scratch, &mut unsigned_pcm, 2, f32_to_u16);
    assert!(unsigned_pcm.iter().any(|&sample| sample != 32_768), "u16 output must deviate from equilibrium");
}

#[test]
fn oversized_buffer_chunks_seamlessly_across_scratch_boundaries() {
    // Catches slice-bounds panics or dropped tail frames when an OS driver supplies more frames than scratch.
    let (_ref_bridge, mut ref_sink) = panned_sounding_sink(-0.3);
    let (_chunk_bridge, mut chunk_sink) = panned_sounding_sink(-0.3);

    let total_frames = 53;
    let mut expected = vec![0.0_f32; total_frames * 2];
    ref_sink.process_block(&mut expected);

    // Scratch holds only 16 stereo frames, forcing 4 iterations (16 + 16 + 16 + 5 = 53 frames).
    let mut small_scratch = vec![0.0_f32; 16 * 2];
    let mut actual = vec![0.0_f32; total_frames * 2];
    render_into_output_slice(&mut chunk_sink, &mut small_scratch, &mut actual, 2, sanitize_sample);

    assert_eq!(chunk_sink.engine().telemetry().playhead_frames, total_frames as u64);
    for (got, want) in actual.iter().zip(expected.iter()) {
        assert!((got - sanitize_sample(*want)).abs() <= 1e-6);
    }

    // Degenerate shapes must return cleanly without dividing by zero or panicking.
    let mut trailing = vec![9.0_f32; 5];
    render_into_output_slice(&mut chunk_sink, &mut small_scratch, &mut trailing, 2, sanitize_sample);
    assert_eq!(trailing[4], 0.0, "trailing partial frame sample must be zeroed");

    let mut empty = Vec::<f32>::new();
    render_into_output_slice(&mut chunk_sink, &mut small_scratch, &mut empty, 2, sanitize_sample);
    render_into_output_slice(&mut chunk_sink, &mut small_scratch, &mut trailing, 0, sanitize_sample);
}

#[test]
fn select_output_config_prefers_float_stereo_at_target_rate_and_falls_back_gracefully() {
    // Catches broken sample-rate or format ranking when a device exposes multiple config ranges.
    let mono_f32 = SupportedStreamConfigRange::new(1, 44_100, 96_000, SupportedBufferSize::Unknown, SampleFormat::F32);
    let signed_stereo =
        SupportedStreamConfigRange::new(2, 44_100, 96_000, SupportedBufferSize::Unknown, SampleFormat::I16);
    let unsigned_stereo =
        SupportedStreamConfigRange::new(2, 44_100, 96_000, SupportedBufferSize::Unknown, SampleFormat::U16);
    let float_stereo =
        SupportedStreamConfigRange::new(2, 44_100, 96_000, SupportedBufferSize::Unknown, SampleFormat::F32);
    let fallback_44100 = SupportedStreamConfig::new(2, 44_100, SupportedBufferSize::Unknown, SampleFormat::F32);

    let chosen =
        select_output_config(&[mono_f32, unsigned_stereo, signed_stereo, float_stereo], Some(fallback_44100), 48_000)
            .expect("must select matching config");
    assert!(chosen.rate_matched);
    assert_eq!(chosen.config.channels(), 2);
    assert_eq!(chosen.config.sample_format(), SampleFormat::F32);
    assert_eq!(chosen.config.sample_rate(), 48_000);

    let chosen_i16 = select_output_config(&[mono_f32, unsigned_stereo, signed_stereo], Some(fallback_44100), 48_000)
        .expect("must select stereo i16 when stereo f32 is absent");
    assert!(chosen_i16.rate_matched);
    assert_eq!(chosen_i16.config.channels(), 2);
    assert_eq!(chosen_i16.config.sample_format(), SampleFormat::I16);

    let only_44100 =
        SupportedStreamConfigRange::new(2, 44_100, 44_100, SupportedBufferSize::Unknown, SampleFormat::F32);
    let fell_back = select_output_config(&[only_44100], Some(fallback_44100), 48_000)
        .expect("must fall back to default output config when target rate is unavailable");
    assert!(!fell_back.rate_matched);
    assert_eq!(fell_back.config.sample_rate(), 44_100);

    assert!(select_output_config(&[], None, 48_000).is_none());
}

#[test]
fn default_audio_assets_dir_follows_platform_conventions() {
    // Catches missing platform data-dir resolution or accepting relative XDG_DATA_HOME values.
    let env_from = |pairs: &'static [(&'static str, &'static str)]| {
        move |name: &str| pairs.iter().find(|&&(key, _)| key == name).map(|&(_, value)| OsString::from(value))
    };

    assert_eq!(
        AudioDataPlatform::MacOs.audio_assets_dir(env_from(&[("HOME", "/Users/someone")])),
        Some(PathBuf::from("/Users/someone/Library/Application Support/Aethereal/audio"))
    );
    assert_eq!(
        AudioDataPlatform::Windows.audio_assets_dir(env_from(&[("APPDATA", "C:\\Roaming")])),
        Some(PathBuf::from("C:\\Roaming").join("Aethereal").join("audio"))
    );
    assert_eq!(
        AudioDataPlatform::Unix
            .audio_assets_dir(env_from(&[("HOME", "/home/someone"), ("XDG_DATA_HOME", "/srv/data")])),
        Some(PathBuf::from("/srv/data/aethereal/audio"))
    );
    assert_eq!(
        AudioDataPlatform::Unix
            .audio_assets_dir(env_from(&[("HOME", "/home/someone"), ("XDG_DATA_HOME", "relative/data")])),
        Some(PathBuf::from("/home/someone/.local/share/aethereal/audio"))
    );
    assert_eq!(AudioDataPlatform::Unix.audio_assets_dir(env_from(&[])), None);
}

#[test]
fn device_selection_resolves_default_named_and_missing_fallback() {
    // Catches broken device matching or failing to fall back to SystemDefault when a previously chosen device unplugs.
    let devices = vec![
        AudioOutputDevice { name: Str::from_static("MacBook Pro Speakers"), is_default: true },
        AudioOutputDevice { name: Str::from_static("Studio Headphones"), is_default: false },
    ];

    assert_eq!(
        resolve_device_target(&AudioDeviceSelection::SystemDefault, &devices),
        ResolvedDeviceTarget::SystemDefault
    );
    assert_eq!(
        resolve_device_target(&AudioDeviceSelection::Named(Str::from_static("Studio Headphones")), &devices),
        ResolvedDeviceTarget::Named { index: 1, name: Str::from_static("Studio Headphones") }
    );
    assert_eq!(
        resolve_device_target(&AudioDeviceSelection::Named(Str::from_static("Unplugged DAC")), &devices),
        ResolvedDeviceTarget::FallbackToDefault { missing_name: Str::from_static("Unplugged DAC") }
    );
}

#[test]
fn stream_error_classification_separates_recovery_triggers_from_transient_xruns() {
    // Catches missing macOS default-device-change recovery triggers or mistakenly rebuilding on transient Xruns.
    assert_eq!(
        classify_stream_error(ErrorKind::DeviceChanged, "default output device changed"),
        StreamErrorClass::RecoveryNeeded
    );
    assert_eq!(
        classify_stream_error(ErrorKind::DeviceNotAvailable, "no default output device"),
        StreamErrorClass::RecoveryNeeded
    );
    assert_eq!(
        classify_stream_error(ErrorKind::StreamInvalidated, "stream invalidated"),
        StreamErrorClass::RecoveryNeeded
    );
    assert_eq!(
        classify_stream_error(ErrorKind::BackendError, "CoreAudio: default output device changed"),
        StreamErrorClass::RecoveryNeeded
    );
    assert_eq!(
        classify_stream_error(ErrorKind::Xrun, "A buffer underrun or overrun occurred."),
        StreamErrorClass::TransientXrun
    );
    assert_eq!(
        classify_stream_error(ErrorKind::BackendError, "A buffer underrun or overrun occurred."),
        StreamErrorClass::TransientXrun
    );
    assert_eq!(classify_stream_error(ErrorKind::PermissionDenied, "permission denied"), StreamErrorClass::Other);
}

#[test]
fn rate_limited_error_log_coalesces_xrun_bursts_and_resets_cleanly() {
    // Catches stderr log flooding when CoreAudio emits 20+ buffer underrun errors per second.
    let limiter = RateLimitedErrorLog::new(ERROR_LOG_INTERVAL_NANOS);

    assert_eq!(limiter.record_at(1_000_000), ErrorLogDecision::Emit { suppressed_since_last: 0 });
    for step in 1..=25_u64 {
        let now_nanos = 1_000_000 + step * 100_000_000;
        assert_eq!(limiter.record_at(now_nanos), ErrorLogDecision::Suppress);
    }

    // Once the 5-second window elapses, one coalesced line reports all 25 suppressed occurrences.
    let after_window = 1_000_000 + ERROR_LOG_INTERVAL_NANOS;
    assert_eq!(limiter.record_at(after_window), ErrorLogDecision::Emit { suppressed_since_last: 25 });
    assert_eq!(limiter.record_at(after_window + 50_000_000), ErrorLogDecision::Suppress);

    // Reopening a fresh stream resets the window so the first error on the new stream logs immediately.
    limiter.reset();
    assert_eq!(limiter.record_at(after_window + 60_000_000), ErrorLogDecision::Emit { suppressed_since_last: 0 });
}

#[test]
fn recovery_state_machine_handles_fallback_reopen_and_bounded_backoff() {
    // Catches runaway auto-retry loops on headless/disconnected hosts or lost notices on device fallback.
    let mut machine = RecoveryStateMachine::new();
    let speakers = vec![AudioOutputDevice { name: Str::from_static("Built-in Speakers"), is_default: true }];

    // Switching to a named device that disappears falls back to SystemDefault with a user-visible notice.
    machine.set_selection(AudioDeviceSelection::Named(Str::from_static("USB DAC")));
    let fallback_notice = RecoveryStateMachine::fallback_notice(&Str::from_static("USB DAC"));
    machine.apply_open_outcome(
        speakers.clone(),
        OpenDeviceOutcome::Opened {
            device_name: Str::from_static("Built-in Speakers"),
            sample_rate_hertz: 48_000,
            channel_count: 2,
            fallback_from: fallback_notice,
        },
        false,
        1_000,
    );
    let snap = machine.snapshot();
    assert_eq!(snap.selection, AudioDeviceSelection::SystemDefault);
    assert!(snap.notice.is_present());
    assert_eq!(
        snap.status,
        AudioOutputStatus::Active {
            device_name: Str::from_static("Built-in Speakers"),
            sample_rate_hertz: 48_000,
            channel_count: 2,
        }
    );

    // Automatic recovery schedules exponential backoff and caps retries after MAX_AUTO_RECOVERY_ATTEMPTS failures.
    machine.request_recovery();
    assert_eq!(machine.schedule(), RecoverySchedule::Immediate);
    assert!(machine.is_recovery_due(10_000));

    let mut now = 10_000_u64;
    for attempt in 1..=MAX_AUTO_RECOVERY_ATTEMPTS {
        machine.apply_open_outcome(
            Vec::new(),
            OpenDeviceOutcome::Failed {
                reason: AudioInactiveReason::NoOutputDevice,
                fallback_from: AudioOutputNotice::None,
            },
            true,
            now,
        );
        if attempt < MAX_AUTO_RECOVERY_ATTEMPTS {
            let expected_backoff = retry_backoff_nanos(attempt);
            assert_eq!(machine.schedule(), RecoverySchedule::BackoffUntil { nanos: now + expected_backoff });
            assert!(!machine.is_recovery_due(now + expected_backoff - 1));
            assert!(machine.is_recovery_due(now + expected_backoff));
            now += expected_backoff;
        } else {
            assert_eq!(machine.schedule(), RecoverySchedule::Idle, "retries must cap after max attempts");
            assert!(!machine.is_recovery_due(now + INITIAL_RETRY_BACKOFF_NANOS * 100));
            assert!(machine.snapshot().notice.is_present());
        }
    }

    // Dismissing the notice and manually reconnecting clears the notice and restores Active status.
    machine.dismiss_notice();
    assert!(!machine.snapshot().notice.is_present());
    machine.apply_open_outcome(
        speakers,
        OpenDeviceOutcome::Opened {
            device_name: Str::from_static("Built-in Speakers"),
            sample_rate_hertz: 44_100,
            channel_count: 2,
            fallback_from: AudioOutputNotice::None,
        },
        false,
        now + 1_000,
    );
    assert_eq!(
        machine.snapshot().status,
        AudioOutputStatus::Active {
            device_name: Str::from_static("Built-in Speakers"),
            sample_rate_hertz: 44_100,
            channel_count: 2,
        }
    );
}

#[test]
fn audio_output_open_handles_headless_or_live_host_without_panicking() {
    // Catches desktop startup crashing on headless CI runners with no audio output hardware.
    let inactive = AudioOutput::inactive(AudioInactiveReason::NotConfigured);
    assert!(!inactive.is_active());
    assert_eq!(inactive.inactive_reason(), Some(AudioInactiveReason::NotConfigured));
    assert_eq!(inactive.sample_rate_hertz(), None);
    assert_eq!(inactive.channel_count(), None);
    assert!(inactive.host_service().is_none());

    let (_bridge, sink) = AudioBridge::pair(MixerConfig::default());
    let output = AudioOutput::open(sink);
    assert!(output.host_service().is_some(), "managed desktop audio must expose AudioOutputHost service");
    if output.is_active() {
        assert_eq!(output.inactive_reason(), None);
        assert!(output.sample_rate_hertz().is_some_and(|rate| rate > 0));
        assert!(output.channel_count().is_some_and(|channels| channels > 0));
    } else {
        assert!(output.inactive_reason().is_some());
    }
    drop(output);
}

#[test]
fn close_transitions_to_closed_prevents_zombie_reopen_and_breaks_arc_cycles() {
    // Catches post-drop zombie stream creation from lingering AudioOutputHost handles and Arc reference leaks.
    let (_bridge, sink) = AudioBridge::pair(MixerConfig::default());
    let managed = ManagedAudioOutput::new(sink);
    let weak = std::sync::Arc::downgrade(&managed);

    let before_close = managed.snapshot();
    managed.close();
    {
        let guard = managed.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(matches!(guard.stream, LiveStream::Closed));
    }

    // Reopen, SelectDevice, and recover_if_needed after close must never reopen or advance revision.
    let after_reopen = managed.reopen_stream(false, false);
    assert_eq!(after_reopen.revision, before_close.revision);
    let after_select = managed.apply_command(aethereal_audio::AudioOutputCommand::SelectDevice(
        AudioDeviceSelection::Named(Str::from_static("Late Device")),
    ));
    assert_eq!(after_select.revision, before_close.revision);
    managed.recover_if_needed();
    assert_eq!(managed.next_retry_at_nanos(), None);

    drop(managed);
    assert_eq!(weak.strong_count(), 0, "ManagedAudioOutput must deallocate cleanly with zero Arc cycle");
}

#[test]
fn early_recovery_request_before_waker_registration_wakes_immediately_on_register() {
    // Catches lost startup wakeups when CoreAudio signals a default-device change between open() and set_recovery_waker().
    use core::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    let (_bridge, sink) = AudioBridge::pair(MixerConfig::default());
    let managed = ManagedAudioOutput::new(sink);
    let generation = managed.stream_generation.load(Ordering::Acquire);
    let err = cpal::Error::with_message(ErrorKind::DeviceChanged, "default output device changed");
    managed.handle_stream_error(generation, &err);
    assert!(managed.recovery_requested.load(Ordering::Acquire));

    let wake_count = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&wake_count);
    managed.set_recovery_waker(Arc::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    }));
    assert_eq!(
        wake_count.load(Ordering::SeqCst),
        1,
        "registering waker after an earlier recovery error must fire immediately"
    );

    // Late error from a superseded generation must be ignored completely.
    let stale_generation = generation.wrapping_sub(1);
    managed.recovery_requested.store(false, Ordering::Release);
    managed.handle_stream_error(stale_generation, &err);
    assert!(!managed.recovery_requested.load(Ordering::Acquire));
    assert_eq!(wake_count.load(Ordering::SeqCst), 1);
}

#[test]
fn lock_free_next_retry_at_nanos_mirrors_backoff_schedule_and_clears_on_idle_or_close() {
    // Catches stale atomic retry deadlines or lock-free mirror drift from RecoveryStateMachine.
    let (_bridge, sink) = AudioBridge::pair(MixerConfig::default());
    let managed = ManagedAudioOutput::new(sink);
    assert_eq!(managed.next_retry_at_nanos(), None);

    managed.sync_next_retry_atomic(RecoverySchedule::BackoffUntil { nanos: 987_654_321 });
    assert_eq!(managed.next_retry_at_nanos(), Some(987_654_321));

    managed.sync_next_retry_atomic(RecoverySchedule::Immediate);
    assert_eq!(managed.next_retry_at_nanos(), None);

    managed.sync_next_retry_atomic(RecoverySchedule::BackoffUntil { nanos: 123_456 });
    assert_eq!(managed.next_retry_at_nanos(), Some(123_456));
    managed.close();
    assert_eq!(managed.next_retry_at_nanos(), None);
}

#[test]
fn notify_listener_drops_stale_and_duplicate_revisions_strictly() {
    // Catches out-of-order listener notifications overwriting a newer snapshot with a stale revision.
    use std::sync::{Arc, Mutex, PoisonError};

    let (_bridge, sink) = AudioBridge::pair(MixerConfig::default());
    let managed = ManagedAudioOutput::new(sink);
    let received: Arc<Mutex<Vec<u64>>> = Arc::new(Mutex::new(Vec::new()));
    let sink_log = Arc::clone(&received);
    managed.set_change_listener(Arc::new(move |snap| {
        sink_log.lock().unwrap_or_else(PoisonError::into_inner).push(snap.revision);
    }));

    for revision in [2_u64, 5, 3, 5, 6, 1, 7] {
        let mut snap = managed.snapshot();
        snap.revision = revision;
        managed.notify_listener(snap);
    }

    let got = received.lock().unwrap_or_else(PoisonError::into_inner).clone();
    assert_eq!(got, vec![2, 5, 6, 7], "listener must only receive strictly increasing revisions");
}

#[test]
fn concurrent_master_gain_and_mute_updates_keep_atomics_and_snapshot_consistent() {
    // Catches divergence between lock-free MasterOutputControl atomics and AudioSettingsSnapshot under concurrent edits.
    use aethereal_audio::AudioOutputCommand;
    use std::sync::Arc;
    use std::thread;

    let (_bridge, sink) = AudioBridge::pair(MixerConfig::default());
    let managed = ManagedAudioOutput::new(sink);

    thread::scope(|scope| {
        for worker in 0..4_u32 {
            let controller = Arc::clone(&managed);
            scope.spawn(move || {
                for step in 0..50_u32 {
                    let gain = f32::from((worker * 10 + step) as u16 % 101) / 100.0;
                    let _ = controller.apply_command(AudioOutputCommand::SetMasterGain(gain));
                    let _ = controller.apply_command(AudioOutputCommand::SetMuted((worker + step).is_multiple_of(2)));
                }
            });
        }
    });

    let snap = managed.snapshot();
    assert!(
        (managed.master_output.gain() - snap.master_gain).abs() <= f32::EPSILON,
        "master_output gain ({}) must match snapshot ({})",
        managed.master_output.gain(),
        snap.master_gain
    );
    assert_eq!(managed.master_output.is_muted(), snap.muted, "master_output mute must match snapshot mute");
}
