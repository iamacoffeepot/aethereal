//! Lock-free `AudioBridge` / `AudioSink` verification: commands, telemetry, and off-thread `Arc` retirement
//! (ADR-0073 §2).

use crate::engine::bridge::{AudioBridge, AudioCommand, AudioSink};
use crate::engine::mixer_engine::MixerConfig;
use crate::engine::reverb::ConvolverIr;
use crate::engine::sfz::SampleBank;
use crate::engine::smoother::decibels_to_linear;
use crate::ids::TrackId;
use crate::mail::PedalKind;
use crate::mixer::TrackStrip;
use aethereal_data::text;
use alloc::sync::{Arc, Weak};
use alloc::vec;
use alloc::vec::Vec;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

#[test]
fn bridge_pushes_commands_publishes_telemetry_and_retires_arcs_off_audio_thread() {
    // Catches audio-thread Arc drops (which would call `free` inside the DAC callback) and missing telemetry updates.
    let (mut bridge, mut sink) = AudioBridge::pair(MixerConfig::default());
    let track = TrackId::new(1);

    assert!(bridge.send(AudioCommand::CreateTrack { track, instrument: None }).is_ok());

    let ir_one = Arc::new(
        ConvolverIr::from_stereo_ir(&[1.0, 0.4, 0.2], &[1.0, 0.3, 0.1], 48_000, 128)
            .expect("small stereo IR partitions cleanly"),
    );
    let ir_one_weak = Arc::downgrade(&ir_one);

    let bank_one = Arc::new(SampleBank::empty_placeholder(text!("test-grand"), 48_000, 8, 1_048_576));
    let bank_one_weak = Arc::downgrade(&bank_one);

    // Install initial Arc assets on the audio thread.
    assert!(bridge.send(AudioCommand::SetReverbIr { ir: Some(ir_one) }).is_ok());
    assert!(bridge.send(AudioCommand::SetTrackSampleBank { track, bank: Some(bank_one) }).is_ok());
    assert!(bridge.send(AudioCommand::NoteOn { track, pitch_midi: 60, velocity: 0.9, offset_frames: 0 }).is_ok());

    let mut block = vec![0.0_f32; 512 * 2];
    sink.process_block(&mut block);

    assert_eq!(Arc::strong_count(&ir_one_weak.upgrade().expect("ir_one held by engine")), 2);
    assert_eq!(Arc::strong_count(&bank_one_weak.upgrade().expect("bank_one held by engine")), 2);

    let telemetry = bridge.latest_telemetry();
    assert_eq!(telemetry.playhead_frames, 512);
    assert_eq!(telemetry.active_voices, 1);
    assert_eq!(telemetry.sounding_notes.len(), 1);
    assert_eq!(telemetry.sounding_notes[0].pitch_midi, 60);
    assert!(telemetry.master_peak_decibels[0] > -60.0);

    // Replace both assets with None: audio thread must push old Arcs onto retire ring WITHOUT dropping them!
    assert!(bridge.send(AudioCommand::SetReverbIr { ir: None }).is_ok());
    assert!(bridge.send(AudioCommand::SetTrackSampleBank { track, bank: None }).is_ok());
    sink.process_block(&mut block);

    assert_eq!(ir_one_weak.strong_count(), 1, "audio thread must NOT drop replaced Arc<ConvolverIr>");
    assert_eq!(bank_one_weak.strong_count(), 1, "audio thread must NOT drop replaced Arc<SampleBank>");
    assert_eq!(bridge.pending_retired_count(), 2);

    // Producer thread drains the retire ring -> strong count drops to 0 safely off the audio thread.
    let retired = bridge.drain_retired();
    assert_eq!(retired, 2);
    assert_eq!(ir_one_weak.strong_count(), 0, "ConvolverIr must be dropped once producer drains retire queue");
    assert_eq!(bank_one_weak.strong_count(), 0, "SampleBank must be dropped once producer drains retire queue");
}

fn send_retrying(bridge: &AudioBridge, mut command: AudioCommand) {
    while let Err(returned) = bridge.send(command) {
        command = returned;
        thread::yield_now();
    }
}

fn render_checked_blocks(sink: &mut AudioSink, block: &mut [f32], count: usize, limiter_ceiling: f32, phase: &str) {
    for _ in 0..count {
        sink.process_block(block);
        for &sample in block.iter() {
            assert!(sample.is_finite(), "consumer rendered non-finite sample in {phase}");
            assert!(sample.abs() <= limiter_ceiling, "consumer exceeded limiter ceiling in {phase}: {sample}");
        }
    }
}

#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
fn run_concurrent_stress_producer(
    bridge: &mut AudioBridge,
    track: TrackId,
) -> (Vec<Weak<ConvolverIr>>, Vec<Weak<SampleBank>>, usize) {
    let mut weak_irs = Vec::with_capacity(100);
    let mut weak_banks = Vec::with_capacity(100);
    let mut total_retired = 0_usize;

    for step in 0..300_u32 {
        let pitch = 48_u8 + (step % 36) as u8;
        send_retrying(
            bridge,
            AudioCommand::NoteOn { track, pitch_midi: pitch, velocity: 0.75, offset_frames: step % 64 },
        );
        send_retrying(
            bridge,
            AudioCommand::Pedal {
                track,
                kind: PedalKind::Sustain,
                amount: if step % 2 == 0 {
                    1.0
                } else {
                    0.0
                },
                offset_frames: 0,
            },
        );
        let pan_ratio = ((step % 21) as f32 / 10.0) - 1.0;
        send_retrying(
            bridge,
            AudioCommand::SetTrackStrip {
                track,
                strip: TrackStrip { pan_ratio, reverb_send_decibels: -6.0, ..TrackStrip::default() },
            },
        );
        send_retrying(bridge, AudioCommand::NoteOff { track, pitch_midi: pitch, offset_frames: 64 });

        if step % 3 == 0 {
            let ir = Arc::new(
                ConvolverIr::from_stereo_ir(&[0.8, 0.3, 0.1], &[0.8, 0.25, 0.05], 48_000, 128)
                    .expect("small stereo IR partitions cleanly"),
            );
            weak_irs.push(Arc::downgrade(&ir));
            send_retrying(bridge, AudioCommand::SetReverbIr { ir: Some(ir) });

            let bank = Arc::new(SampleBank::empty_placeholder(
                text!("concurrent-bank"),
                48_000,
                2,
                u64::from(step + 1) * 1_024,
            ));
            weak_banks.push(Arc::downgrade(&bank));
            send_retrying(bridge, AudioCommand::SetTrackSampleBank { track, bank: Some(bank) });
        }

        total_retired += bridge.drain_retired();
        let _ = bridge.latest_telemetry();
    }

    send_retrying(bridge, AudioCommand::SetReverbIr { ir: None });
    send_retrying(bridge, AudioCommand::SetTrackSampleBank { track, bank: None });

    (weak_irs, weak_banks, total_retired)
}

#[test]
fn bridge_two_thread_stress_preserves_finite_output_and_retires_all_arcs_off_audio_thread() {
    // Catches data races, leaked Arcs across the lock-free bridge, or limiter/NaN violations when the producer and
    // audio callback execute concurrently across two OS threads.
    let (mut bridge, mut sink) = AudioBridge::pair(MixerConfig::default());
    let track = TrackId::new(1);
    let limiter_ceiling = decibels_to_linear(-1.0) + 1e-4;

    // Single atomic stop flag coordinates consumer exit once the concurrent producer finishes.
    let done = AtomicBool::new(false);

    let (weak_irs, weak_banks, mut total_retired) = thread::scope(|scope| {
        let consumer = scope.spawn(|| {
            let mut block = vec![0.0_f32; 128 * 2];
            let mut blocks_rendered = 0_usize;
            while !done.load(Ordering::Acquire) || blocks_rendered < 4 {
                render_checked_blocks(&mut sink, &mut block, 1, limiter_ceiling, "concurrent stress");
                blocks_rendered += 1;
            }
            render_checked_blocks(&mut sink, &mut block, 4, limiter_ceiling, "final flush");
        });

        send_retrying(&bridge, AudioCommand::CreateTrack { track, instrument: None });
        let producer_result = run_concurrent_stress_producer(&mut bridge, track);
        done.store(true, Ordering::Release);

        consumer.join().expect("consumer thread panicked");

        producer_result
    });

    total_retired += bridge.drain_retired();
    let expected_swaps = weak_irs.len() + weak_banks.len();
    assert_eq!(expected_swaps, 200);
    assert_eq!(total_retired, expected_swaps, "every swapped asset must retire through the producer queue");
    assert!(weak_irs.iter().all(|weak| weak.strong_count() == 0), "convolver IR leaked");
    assert!(weak_banks.iter().all(|weak| weak.strong_count() == 0), "sample bank leaked");
    assert!(bridge.latest_telemetry().playhead_frames > 0, "consumer thread must advance playhead_frames");
}

#[test]
fn master_output_gain_scales_smoothly_clamps_bounds_and_mute_outputs_exact_zero() {
    // Catches master gain NaN propagation, out-of-range gain amplification, zipper steps, or non-zero leakage while muted.
    let (bridge_ref, mut sink_ref) = AudioBridge::pair(MixerConfig::default());
    let (bridge_scaled, mut sink_scaled) = AudioBridge::pair(MixerConfig::default());
    let track = TrackId::new(1);

    for bridge in [&bridge_ref, &bridge_scaled] {
        assert!(bridge.send(AudioCommand::CreateTrack { track, instrument: None }).is_ok());
        assert!(bridge.send(AudioCommand::NoteOn { track, pitch_midi: 60, velocity: 0.9, offset_frames: 0 }).is_ok());
    }

    let control = bridge_scaled.master_output();
    assert_eq!(control.set_gain(2.5), 1.0, "gains above 1.0 must clamp to unity");
    assert_eq!(control.set_gain(-0.4), 0.0, "negative gains must clamp to 0.0");
    assert_eq!(control.set_gain(f32::NAN), 0.0, "NaN gain must sanitize to 0.0");
    assert_eq!(control.set_gain(f32::INFINITY), 0.0, "infinite gain must sanitize to 0.0");
    assert_eq!(control.set_gain(0.5), 0.5);

    // First block covers the 8 ms de-click ramp (384 frames at 48 kHz), converging cleanly without NaN.
    let mut ramp_ref = vec![0.0_f32; 512 * 2];
    let mut ramp_scaled = vec![0.0_f32; 512 * 2];
    sink_ref.process_block(&mut ramp_ref);
    sink_scaled.process_block(&mut ramp_scaled);
    assert!(ramp_scaled.iter().all(|sample| sample.is_finite()));

    // Once settled, output samples match exact 0.5 scaling of the unity reference sink.
    let mut steady_ref = vec![0.0_f32; 256 * 2];
    let mut steady_scaled = vec![0.0_f32; 256 * 2];
    sink_ref.process_block(&mut steady_ref);
    sink_scaled.process_block(&mut steady_scaled);
    assert!(steady_ref.iter().any(|sample| sample.abs() > 1e-4), "reference signal must be audible");
    for (got, want) in steady_scaled.iter().zip(steady_ref.iter()) {
        assert!((got - want * 0.5).abs() <= 1e-5, "got {got}, expected {}", want * 0.5);
    }

    // Muting must produce exact 0.0 on every sample immediately.
    control.set_muted(true);
    let mut muted_block = vec![1.0_f32; 128 * 2];
    sink_scaled.process_block(&mut muted_block);
    assert!(muted_block.iter().all(|&sample| sample == 0.0), "muted output must be exact zero");

    // Unmuting must restore finite audible output cleanly.
    control.set_muted(false);
    let mut unmuted_block = vec![0.0_f32; 512 * 2];
    sink_scaled.process_block(&mut unmuted_block);
    assert!(unmuted_block.iter().all(|sample| sample.is_finite()));
    assert!(unmuted_block.iter().any(|sample| sample.abs() > 1e-4), "unmuted signal must resume");
}

#[test]
fn audio_sink_set_sample_rate_hertz_reconfigures_engine_and_renders_cleanly() {
    // Catches stale DSP coefficients or panics when hardware device switching changes output sample rate.
    let (bridge, mut sink) = AudioBridge::pair(MixerConfig::default());
    let track = TrackId::new(1);
    assert_eq!(sink.engine().sample_rate_hertz(), 48_000);
    assert!(bridge.send(AudioCommand::CreateTrack { track, instrument: None }).is_ok());
    assert!(bridge.send(AudioCommand::NoteOn { track, pitch_midi: 64, velocity: 0.85, offset_frames: 0 }).is_ok());

    sink.set_sample_rate_hertz(44_100);
    assert_eq!(sink.engine().sample_rate_hertz(), 44_100);

    let mut block = vec![0.0_f32; 256 * 2];
    sink.process_block(&mut block);
    assert!(block.iter().all(|sample| sample.is_finite()));
    assert!(block.iter().any(|sample| sample.abs() > 1e-4), "reconfigured sink must keep rendering audible audio");
}
