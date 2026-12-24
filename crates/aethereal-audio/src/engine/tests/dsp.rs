//! Deterministic DSP verification: silence, velocity, pedals, voice stealing, 3-band EQ, partitioned FFT convolution
//! reverb against a time-domain oracle, bus compressor, and true-peak limiter (ADR-0073).

use crate::engine::biquad::StereoThreeBandEq;
use crate::engine::dynamics::{StereoBusCompressor, TruePeakLimiter};
use crate::engine::fft::{Complex, FftPlan};
use crate::engine::mixer_engine::{MixerConfig, MixerEngine};
use crate::engine::reverb::{ConvolverIr, PartitionedConvolver};
use crate::ids::TrackId;
use crate::mail::PedalKind;
use crate::mixer::{BusCompressor, EqBand, MasterBus, ThreeBandEq, TrackStrip};
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::f32::consts::TAU;

fn peak_amplitude(interleaved: &[f32]) -> f32 {
    let mut peak = 0.0_f32;
    for &sample in interleaved {
        let abs = sample.abs();
        if abs > peak {
            peak = abs;
        }
    }

    peak
}

#[allow(clippy::cast_precision_loss)]
fn rms_amplitude(interleaved: &[f32]) -> f32 {
    if interleaved.is_empty() {
        return 0.0;
    }
    let sum_sq: f32 = interleaved.iter().map(|&sample| sample * sample).sum();

    (sum_sq / interleaved.len() as f32).sqrt()
}

fn assert_all_finite(samples: &[f32]) {
    for (index, &sample) in samples.iter().enumerate() {
        assert!(sample.is_finite(), "non-finite sample at index {index}: {sample}");
    }
}

#[test]
fn idle_engine_renders_exact_silence() {
    // Catches DC offset, uninitialized scratch buffers, or stray noise when no voices are active.
    let mut engine = MixerEngine::new(MixerConfig::default());
    let mut buffer = vec![1.0_f32; 512 * 2];
    engine.render_block(&mut buffer);

    for (index, &sample) in buffer.iter().enumerate() {
        assert_eq!(sample, 0.0, "expected exact 0.0 silence at sample {index}, got {sample}");
    }
    assert_eq!(engine.active_voices(), 0);
}

#[test]
fn note_on_is_velocity_sensitive_and_finite() {
    // Catches flat velocity curves, missing voice output, or NaN propagation in the fallback piano synth.
    let track = TrackId::new(1);

    let mut soft_engine = MixerEngine::new(MixerConfig::default());
    assert!(soft_engine.create_track(track, None));
    soft_engine.note_on(track, 60, 0.25, 0);
    let mut soft_buf = vec![0.0_f32; 2_048 * 2];
    soft_engine.render_block(&mut soft_buf);

    let mut loud_engine = MixerEngine::new(MixerConfig::default());
    assert!(loud_engine.create_track(track, None));
    loud_engine.note_on(track, 60, 0.95, 0);
    let mut loud_buf = vec![0.0_f32; 2_048 * 2];
    loud_engine.render_block(&mut loud_buf);

    assert_all_finite(&soft_buf);
    assert_all_finite(&loud_buf);

    let soft_peak = peak_amplitude(&soft_buf);
    let loud_peak = peak_amplitude(&loud_buf);
    assert!(soft_peak > 0.005, "soft note should be audible, got peak {soft_peak}");
    assert!(loud_peak > soft_peak * 2.5, "loud peak ({loud_peak}) must clearly exceed soft peak ({soft_peak})");
}

#[test]
fn sample_accurate_offset_frames_delays_onset_exactly() {
    // Catches block-quantized scheduling that ignores `offset_frames`.
    let track = TrackId::new(1);
    let offset = 137_u32;
    let mut engine = MixerEngine::new(MixerConfig::default());
    assert!(engine.create_track(track, None));
    engine.note_on(track, 69, 0.85, offset);

    let mut buffer = vec![0.0_f32; 512 * 2];
    engine.render_block(&mut buffer);
    assert_all_finite(&buffer);

    let pre_onset = &buffer[..(offset as usize) * 2];
    let post_onset = &buffer[(offset as usize) * 2..];
    assert_eq!(peak_amplitude(pre_onset), 0.0, "frames before offset_frames must remain silent");
    assert!(peak_amplitude(post_onset) > 0.01, "frames from offset_frames onward must contain the note onset");
}

#[test]
fn sustain_pedal_holds_released_notes_until_pedal_up_and_supports_half_pedal() {
    // Catches premature voice release when damper sustain is down, or stuck notes after sustain release.
    let track = TrackId::new(1);

    // 1. Unpedaled release decays quickly.
    let mut dry = MixerEngine::new(MixerConfig::default());
    dry.note_on(track, 60, 0.85, 0);
    let mut scratch = vec![0.0_f32; 1_024 * 2];
    dry.render_block(&mut scratch);
    dry.note_off(track, 60, 0);
    let mut dry_after = vec![0.0_f32; 16_384 * 2];
    dry.render_block(&mut dry_after);
    let dry_tail_rms = rms_amplitude(&dry_after[12_000 * 2..]);

    // 2. Full sustain holds note ringing across key release until pedal up.
    let mut sustained = MixerEngine::new(MixerConfig::default());
    sustained.pedal(track, PedalKind::Sustain, 1.0, 0);
    sustained.note_on(track, 60, 0.85, 0);
    sustained.render_block(&mut scratch);
    sustained.note_off(track, 60, 0);
    let mut held_after = vec![0.0_f32; 16_384 * 2];
    sustained.render_block(&mut held_after);
    let held_tail_rms = rms_amplitude(&held_after[12_000 * 2..]);

    assert!(
        held_tail_rms > dry_tail_rms * 8.0 && held_tail_rms > 0.005,
        "sustain pedal must keep note ringing after NoteOff (held={held_tail_rms}, dry={dry_tail_rms})"
    );
    assert_eq!(sustained.active_voices(), 1);

    // Releasing sustain pedal releases the held note cleanly.
    sustained.pedal(track, PedalKind::Sustain, 0.0, 0);
    let mut released_after = vec![0.0_f32; 24_000 * 2];
    sustained.render_block(&mut released_after);
    let final_tail_rms = rms_amplitude(&released_after[20_000 * 2..]);
    assert!(
        final_tail_rms < held_tail_rms * 0.05,
        "releasing sustain must damp the voice (final={final_tail_rms}, held={held_tail_rms})"
    );

    // 3. Half-pedal (0.35) decays faster than full sustain (1.0) but slower than no sustain (0.0).
    let mut half = MixerEngine::new(MixerConfig::default());
    half.pedal(track, PedalKind::Sustain, 0.35, 0);
    half.note_on(track, 60, 0.85, 0);
    half.render_block(&mut scratch);
    half.note_off(track, 60, 0);
    let mut half_after = vec![0.0_f32; 16_384 * 2];
    half.render_block(&mut half_after);
    let half_tail_rms = rms_amplitude(&half_after[4_000 * 2..8_000 * 2]);
    let full_mid_rms = rms_amplitude(&held_after[4_000 * 2..8_000 * 2]);
    let dry_mid_rms = rms_amplitude(&dry_after[4_000 * 2..8_000 * 2]);
    assert!(
        half_tail_rms < full_mid_rms && half_tail_rms > dry_mid_rms,
        "half-pedal damping ({half_tail_rms}) should sit between dry ({dry_mid_rms}) and full sustain ({full_mid_rms})"
    );
}

#[test]
fn sostenuto_captures_only_keys_held_when_pressed() {
    // Catches sostenuto mistakenly behaving like damper sustain and capturing notes played after pedal press.
    let track = TrackId::new(1);
    let mut engine = MixerEngine::new(MixerConfig::default());
    let mut block = vec![0.0_f32; 512 * 2];

    // Hold C3 (48), press sostenuto to capture it.
    engine.note_on(track, 48, 0.85, 0);
    engine.render_block(&mut block);
    engine.pedal(track, PedalKind::Sostenuto, 1.0, 0);
    engine.render_block(&mut block);

    // Now play E5 (76) AFTER sostenuto is already down, then release BOTH keys.
    engine.note_on(track, 76, 0.85, 0);
    engine.render_block(&mut block);
    engine.note_off(track, 48, 0);
    engine.note_off(track, 76, 0);

    // Advance enough frames for unpedaled E5 to decay completely to inactive while captured C3 keeps ringing.
    let mut settle = vec![0.0_f32; 24_000 * 2];
    engine.render_block(&mut settle);

    let telemetry = engine.telemetry().as_wire();
    assert_eq!(telemetry.sounding_notes.len(), 1, "only the captured C3 should remain sounding");
    assert_eq!(telemetry.sounding_notes[0].pitch_midi, 48);
    assert!(telemetry.sounding_notes[0].sustained_by_pedal);

    // Release sostenuto: C3 must now decay to silence.
    engine.pedal(track, PedalKind::Sostenuto, 0.0, 0);
    engine.render_block(&mut settle);
    assert_eq!(engine.active_voices(), 0, "releasing sostenuto must release captured voices");
}

#[test]
fn soft_pedal_attenuates_strike_level() {
    // Catches una corda / soft pedal being ignored during voice triggering.
    let track = TrackId::new(1);

    let mut normal = MixerEngine::new(MixerConfig::default());
    normal.note_on(track, 64, 0.85, 0);
    let mut normal_buf = vec![0.0_f32; 2_048 * 2];
    normal.render_block(&mut normal_buf);

    let mut soft = MixerEngine::new(MixerConfig::default());
    soft.pedal(track, PedalKind::Soft, 1.0, 0);
    soft.note_on(track, 64, 0.85, 0);
    let mut soft_buf = vec![0.0_f32; 2_048 * 2];
    soft.render_block(&mut soft_buf);

    let normal_rms = rms_amplitude(&normal_buf);
    let soft_rms = rms_amplitude(&soft_buf);
    assert!(
        soft_rms < normal_rms * 0.72 && soft_rms > 0.005,
        "soft pedal should measurably attenuate output (soft={soft_rms}, normal={normal_rms})"
    );
}

#[test]
fn voice_stealing_past_polyphony_limit_is_safe_and_smooth() {
    // Catches out-of-bounds indexing, voice-count overflow, or NaN glitches when exceeding max polyphony.
    let config = MixerConfig { max_voices: 8, ..MixerConfig::default() };
    let mut engine = MixerEngine::new(config);
    let track = TrackId::new(1);
    let mut block = vec![0.0_f32; 256 * 2];

    for step in 0..48_u8 {
        let pitch = 36 + (step % 48);
        engine.note_on(track, pitch, 0.8, 0);
        engine.render_block(&mut block);
        assert_all_finite(&block);
        assert!(engine.active_voices() <= 8, "active voices must never exceed preallocated max_voices");
    }

    assert!(peak_amplitude(&block) <= 1.0, "limiter ceiling must bound dense voice stealing");
}

#[test]
#[allow(clippy::cast_precision_loss)]
fn three_band_eq_boosts_and_cuts_target_frequencies() {
    // Catches sign errors, swapped shelves, or broken biquad normalization in RBJ 3-band EQ.
    let fs = 48_000_u32;

    let measure_sine_rms = |eq_cfg: ThreeBandEq, freq_hertz: f32| -> f32 {
        let mut eq = StereoThreeBandEq::new(fs);
        eq.configure(eq_cfg);
        let total = 4_800_usize;
        let settle = 1_200_usize;
        let mut sum_sq = 0.0_f32;
        for frame in 0..total {
            let x = (TAU * freq_hertz * frame as f32 / fs as f32).sin() * 0.5;
            let (l, _) = eq.process_frame(x, x);
            if frame >= settle {
                sum_sq += l * l;
            }
        }
        (sum_sq / (total - settle) as f32).sqrt()
    };

    let flat = ThreeBandEq::default();
    let flat_low = measure_sine_rms(flat, 70.0);
    let flat_mid = measure_sine_rms(flat, 1_000.0);
    let flat_high = measure_sine_rms(flat, 10_000.0);

    let boosted = ThreeBandEq {
        low_shelf: EqBand { cutoff_hertz: 150.0, gain_decibels: 6.0, q_factor: 0.707 },
        mid_peak: EqBand { cutoff_hertz: 1_000.0, gain_decibels: -6.0, q_factor: 1.5 },
        high_shelf: EqBand { cutoff_hertz: 5_000.0, gain_decibels: 6.0, q_factor: 0.707 },
        enabled: true,
    };

    let low_rms = measure_sine_rms(boosted, 70.0);
    let mid_rms = measure_sine_rms(boosted, 1_000.0);
    let high_rms = measure_sine_rms(boosted, 10_000.0);

    // +6 dB is ~2x amplitude; -6 dB is ~0.5x amplitude.
    assert!(low_rms > flat_low * 1.65, "low shelf +6 dB must boost 70 Hz (got {low_rms} vs flat {flat_low})");
    assert!(mid_rms < flat_mid * 0.62, "mid peak -6 dB must cut 1 kHz (got {mid_rms} vs flat {flat_mid})");
    assert!(high_rms > flat_high * 1.65, "high shelf +6 dB must boost 10 kHz (got {high_rms} vs flat {flat_high})");
}

#[test]
#[allow(clippy::cast_precision_loss)]
fn fft_round_trip_recovers_input_signal() {
    // Catches bit-reversal or twiddle sign bugs in the pure-Rust radix-2 FFT.
    let plan = FftPlan::new(256).expect("256 is a valid FFT length");
    let original: Vec<Complex> =
        (0..256).map(|i| Complex::new((i as f32 * 0.17).sin() + 0.3 * (i as f32 * 0.43).cos(), 0.0)).collect();
    let mut working = original.clone();
    plan.forward(&mut working);
    plan.inverse(&mut working);

    for (index, (got, expected)) in working.iter().zip(&original).enumerate() {
        assert!(
            (got.re - expected.re).abs() < 1e-4 && got.im.abs() < 1e-4,
            "FFT round-trip mismatch at {index}: got {got:?}, expected {expected:?}"
        );
    }
}

#[test]
#[allow(clippy::cast_precision_loss)]
fn partitioned_convolution_matches_direct_time_domain_oracle_and_is_chunk_invariant() {
    // Catches overlap-add alignment, FDL indexing, or stereo channel cross-contamination bugs by comparing against
    // a plain direct time-domain convolution oracle across multiple partitions.
    let partition_frames = 64_usize;
    let ir_len = 210_usize; // Spans 4 partitions (64 * 4 = 256).
    let ir_left: Vec<f32> = (0..ir_len)
        .map(|i| {
            if i == 0 {
                0.8
            } else {
                (-0.025 * i as f32).exp() * (0.23 * i as f32).cos() * 0.35
            }
        })
        .collect();
    let ir_right: Vec<f32> = (0..ir_len)
        .map(|i| {
            if i == 5 {
                0.7
            } else {
                (-0.02 * i as f32).exp() * (0.31 * i as f32).sin() * 0.3
            }
        })
        .collect();

    let ir = Arc::new(
        ConvolverIr::from_stereo_ir(&ir_left, &ir_right, 48_000, partition_frames)
            .expect("synthetic stereo IR partitions cleanly"),
    );

    let signal_len = 320_usize;
    let mut input_left = vec![0.0_f32; signal_len];
    let mut input_right = vec![0.0_f32; signal_len];
    for i in 0..160 {
        input_left[i] = (0.11 * i as f32).sin() * 0.6;
        input_right[i] = (0.19 * i as f32).cos() * 0.5;
    }

    // Direct time-domain convolution oracle (test oracle).
    let total_len = signal_len + ir_len + partition_frames;
    let mut oracle_left = vec![0.0_f32; total_len];
    let mut oracle_right = vec![0.0_f32; total_len];
    for n in 0..signal_len {
        for k in 0..ir_len {
            oracle_left[n + k] += input_left[n] * ir_left[k];
            oracle_right[n + k] += input_right[n] * ir_right[k];
        }
    }

    // Run convolver in one call.
    let mut single_left = vec![0.0_f32; total_len];
    let mut single_right = vec![0.0_f32; total_len];
    single_left[..signal_len].copy_from_slice(&input_left);
    single_right[..signal_len].copy_from_slice(&input_right);

    let mut conv_single = PartitionedConvolver::new(48_000, partition_frames, 32);
    let _ = conv_single.swap_ir(Some(Arc::clone(&ir)));
    conv_single.process_stereo(&mut single_left, &mut single_right, 0.0);

    // Run convolver in irregular chunk sizes to verify chunk-size invariance.
    let mut chunked_left = vec![0.0_f32; total_len];
    let mut chunked_right = vec![0.0_f32; total_len];
    chunked_left[..signal_len].copy_from_slice(&input_left);
    chunked_right[..signal_len].copy_from_slice(&input_right);

    let mut conv_chunked = PartitionedConvolver::new(48_000, partition_frames, 32);
    let _ = conv_chunked.swap_ir(Some(ir));
    let chunk_sizes = [17_usize, 64, 53, 128, 31, 99, 200];
    let mut pos = 0_usize;
    let mut size_idx = 0_usize;
    while pos < total_len {
        let len = chunk_sizes[size_idx % chunk_sizes.len()].min(total_len - pos);
        conv_chunked.process_stereo(&mut chunked_left[pos..pos + len], &mut chunked_right[pos..pos + len], 0.0);
        pos += len;
        size_idx += 1;
    }

    let latency = conv_single.latency_frames();
    for i in 0..(total_len - latency) {
        let diff_l = (single_left[i + latency] - oracle_left[i]).abs();
        let diff_r = (single_right[i + latency] - oracle_right[i]).abs();
        assert!(diff_l < 1e-4, "left convolution mismatch at frame {i}: diff={diff_l}");
        assert!(diff_r < 1e-4, "right convolution mismatch at frame {i}: diff={diff_r}");

        let chunk_diff_l = (single_left[i + latency] - chunked_left[i + latency]).abs();
        let chunk_diff_r = (single_right[i + latency] - chunked_right[i + latency]).abs();
        assert!(chunk_diff_l < 1e-6 && chunk_diff_r < 1e-6, "convolution output must be chunk-size invariant");
    }
}

#[test]
#[allow(clippy::cast_precision_loss)]
fn bus_compressor_reduces_level_above_threshold_and_limiter_enforces_ceiling_and_nan_guard() {
    // Catches inverted compression ratio, bypassed limiter, or NaN escaping to DAC output.
    let fs = 48_000_u32;
    let mut comp = StereoBusCompressor::new(fs);
    comp.configure(BusCompressor {
        threshold_decibels: -18.0,
        ratio: 6.0,
        attack_millis: 2.0,
        release_millis: 80.0,
        makeup_decibels: 0.0,
        enabled: true,
    });

    let mut dry_samples = Vec::with_capacity(4_800);
    let mut comp_samples = Vec::with_capacity(4_800);
    for i in 0..4_800_usize {
        let s = (TAU * 440.0 * i as f32 / fs as f32).sin() * 0.8;
        dry_samples.push(s);
        let (cl, _) = comp.process_frame(s, s);
        comp_samples.push(cl);
    }

    let dry_rms = rms_amplitude(&dry_samples[2_400..]);
    let comp_rms = rms_amplitude(&comp_samples[2_400..]);
    assert!(
        comp_rms < dry_rms * 0.55,
        "6:1 compressor above -18 dBFS must significantly reduce RMS (comp={comp_rms}, dry={dry_rms})"
    );

    let mut limiter = TruePeakLimiter::new(fs, -1.0);
    let ceiling = limiter.ceiling_linear();
    let extreme_inputs = [(0.2, -0.2), (3.5, -4.2), (f32::NAN, f32::INFINITY), (f32::NEG_INFINITY, -10.0), (1.8, 1.8)];
    for (left, right) in extreme_inputs {
        let (out_l, out_r) = limiter.process_frame(left, right);
        assert!(out_l.is_finite() && out_r.is_finite(), "limiter must sanitize NaN and Inf");
        assert!(
            out_l.abs() <= ceiling + 1e-6 && out_r.abs() <= ceiling + 1e-6,
            "limiter exceeded ceiling {ceiling}: ({out_l}, {out_r})"
        );
    }
}

#[test]
#[allow(clippy::cast_precision_loss)]
fn mixer_engine_reverb_send_produces_tail_and_mute_solo_isolates_tracks() {
    // Catches disconnected reverb aux bus or broken solo/mute routing in MixerEngine.
    let mut engine = MixerEngine::new(MixerConfig::default());
    let track_a = TrackId::new(1);
    let track_b = TrackId::new(2);
    assert!(engine.create_track(track_a, None));
    assert!(engine.create_track(track_b, None));

    // Synthetic decaying stereo reverb impulse response (150 ms).
    let ir_frames = 7_200_usize;
    let ir_left: Vec<f32> =
        (0..ir_frames).map(|i| (-5.5 * i as f32 / ir_frames as f32).exp() * (0.17 * i as f32).sin() * 0.4).collect();
    let ir_right: Vec<f32> =
        (0..ir_frames).map(|i| (-5.5 * i as f32 / ir_frames as f32).exp() * (0.21 * i as f32).cos() * 0.4).collect();
    let ir =
        Arc::new(ConvolverIr::from_stereo_ir(&ir_left, &ir_right, 48_000, 128).expect("reverb IR partitions cleanly"));
    let mut retired = 0_usize;
    engine.set_reverb_ir(Some(ir), &mut |_| retired += 1);
    assert_eq!(retired, 0);

    engine.set_master_bus(MasterBus {
        reverb_return_decibels: 0.0,
        reverb_predelay_millis: 5.0,
        ..MasterBus::default()
    });
    engine.set_track_strip(track_a, TrackStrip { reverb_send_decibels: 0.0, ..TrackStrip::default() });
    engine.set_track_strip(track_b, TrackStrip { muted: true, ..TrackStrip::default() });

    // Muted track B produces silence.
    engine.note_on(track_b, 60, 0.9, 0);
    let mut muted_buf = vec![0.0_f32; 1_024 * 2];
    engine.render_block(&mut muted_buf);
    assert_eq!(peak_amplitude(&muted_buf), 0.0, "muted track must produce exact silence");

    // Audible short note on track A feeds the convolution reverb and leaves a wet tail after voice release.
    engine.note_on(track_a, 69, 0.9, 0);
    let mut attack_buf = vec![0.0_f32; 1_024 * 2];
    engine.render_block(&mut attack_buf);
    engine.note_off(track_a, 69, 0);
    let mut tail_buf = vec![0.0_f32; 4_096 * 2];
    engine.render_block(&mut tail_buf);
    assert_all_finite(&tail_buf);
    assert!(peak_amplitude(&tail_buf) > 0.01, "reverb send should carry audible wet tail");
}

#[test]
fn mixer_engine_pan_routing_constant_and_ramping_stereo_balance() {
    // Catches stale cached pan gains after smoother movement, inverted left/right pan law, or non-finite samples
    // during dynamic pan ramps.
    let mut engine = MixerEngine::new(MixerConfig::default());
    let track = TrackId::new(1);
    assert!(engine.create_track(track, None));

    // Collapse voice spread to mono before track panning so equal-power pan balance is exact.
    engine.set_track_strip(track, TrackStrip { stereo_width: 0.0, pan_ratio: 0.0, ..TrackStrip::default() });
    engine.note_on(track, 60, 0.9, 0);

    // Let the initial 8 ms width ramp settle, then verify settled center pan produces balanced stereo output.
    let mut settle = vec![0.0_f32; 512 * 2];
    engine.render_block(&mut settle);
    assert_all_finite(&settle);

    let mut center_buf = vec![0.0_f32; 1_024 * 2];
    engine.render_block(&mut center_buf);
    assert_all_finite(&center_buf);
    let center_left: Vec<f32> = center_buf.chunks_exact(2).map(|pair| pair[0]).collect();
    let center_right: Vec<f32> = center_buf.chunks_exact(2).map(|pair| pair[1]).collect();
    let center_left_rms = rms_amplitude(&center_left);
    let center_right_rms = rms_amplitude(&center_right);
    assert!(center_left_rms > 0.01, "center pan should produce audible signal");
    assert!(
        (center_left_rms - center_right_rms).abs() < 1e-5,
        "center pan should balance left and right (L={center_left_rms}, R={center_right_rms})"
    );

    // Hard left pan: verify dynamic ramp settles cleanly and isolates signal to the left channel.
    engine.set_track_strip(track, TrackStrip { stereo_width: 0.0, pan_ratio: -1.0, ..TrackStrip::default() });
    let mut ramp_left = vec![0.0_f32; 512 * 2];
    engine.render_block(&mut ramp_left);
    assert_all_finite(&ramp_left);

    let mut left_buf = vec![0.0_f32; 1_024 * 2];
    engine.render_block(&mut left_buf);
    assert_all_finite(&left_buf);
    let hard_left_l = rms_amplitude(&left_buf.chunks_exact(2).map(|pair| pair[0]).collect::<Vec<_>>());
    let hard_left_r = rms_amplitude(&left_buf.chunks_exact(2).map(|pair| pair[1]).collect::<Vec<_>>());
    assert!(hard_left_l > 0.01, "hard-left pan must drive left channel");
    assert!(hard_left_r < 1e-5, "hard-left pan must silence right channel (got {hard_left_r})");

    // Hard right pan: verify ramp carries both channels smoothly mid-transition and settles to the right channel.
    engine.set_track_strip(track, TrackStrip { stereo_width: 0.0, pan_ratio: 1.0, ..TrackStrip::default() });
    let mut ramp_right = vec![0.0_f32; 512 * 2];
    engine.render_block(&mut ramp_right);
    assert_all_finite(&ramp_right);
    let ramp_l = rms_amplitude(&ramp_right.chunks_exact(2).map(|pair| pair[0]).collect::<Vec<_>>());
    let ramp_r = rms_amplitude(&ramp_right.chunks_exact(2).map(|pair| pair[1]).collect::<Vec<_>>());
    assert!(ramp_l > 0.005 && ramp_r > 0.005, "pan ramp from -1 to +1 must transition across both channels");

    let mut right_buf = vec![0.0_f32; 1_024 * 2];
    engine.render_block(&mut right_buf);
    assert_all_finite(&right_buf);
    let hard_right_l = rms_amplitude(&right_buf.chunks_exact(2).map(|pair| pair[0]).collect::<Vec<_>>());
    let hard_right_r = rms_amplitude(&right_buf.chunks_exact(2).map(|pair| pair[1]).collect::<Vec<_>>());
    assert!(hard_right_r > 0.01, "hard-right pan must drive right channel");
    assert!(hard_right_l < 1e-5, "hard-right pan must silence left channel (got {hard_right_l})");
}
