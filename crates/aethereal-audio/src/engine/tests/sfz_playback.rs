//! Deterministic multi-sample SFZ playback tests: velocity layers, cubic Hermite pitch shifting, release triggers,
//! sustain pedal-state layers, deterministic round-robin, una corda low-pass darkening, choke groups, and fallback
//! synthesis (ADR-0073 §4).

use crate::engine::mixer_engine::{MixerConfig, MixerEngine};
use crate::engine::offline::encode_wav_pcm16;
use crate::engine::sfz::{SampleBank, SampleLoadError};
use crate::ids::TrackId;
use crate::mail::PedalKind;
use aethereal_data::{Str, text};
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::f32::consts::TAU;
use core::f64::consts::TAU as TAU_F64;

const SAMPLE_RATE_HERTZ: u32 = 48_000;

#[allow(clippy::cast_precision_loss)]
fn sine_wav(frequency_hertz: f32, frames: usize, amplitude: f32) -> Vec<u8> {
    let mut interleaved = Vec::with_capacity(frames * 2);
    for frame in 0..frames {
        let phase = TAU * frequency_hertz * (frame as f32) / (SAMPLE_RATE_HERTZ as f32);
        let sample = phase.sin() * amplitude;
        interleaved.push(sample);
        interleaved.push(sample);
    }

    encode_wav_pcm16(&interleaved, SAMPLE_RATE_HERTZ)
}

#[allow(clippy::cast_precision_loss)]
fn mono_rms(interleaved: &[f32]) -> f64 {
    let frames = interleaved.len() / 2;
    if frames == 0 {
        return 0.0;
    }

    let mut sum_sq = 0.0_f64;
    for pair in interleaved.chunks_exact(2) {
        let mono = 0.5 * f64::from(pair[0] + pair[1]);
        sum_sq += mono * mono;
    }

    (sum_sq / frames as f64).sqrt()
}

#[allow(clippy::cast_precision_loss)]
fn tone_magnitude(interleaved: &[f32], frequency_hertz: f32) -> f64 {
    let frames = interleaved.len() / 2;
    if frames == 0 {
        return 0.0;
    }

    let omega = TAU_F64 * f64::from(frequency_hertz) / f64::from(SAMPLE_RATE_HERTZ);
    let mut re = 0.0_f64;
    let mut im = 0.0_f64;
    for (frame, pair) in interleaved.chunks_exact(2).enumerate() {
        let mono = 0.5 * f64::from(pair[0] + pair[1]);
        let angle = omega * frame as f64;
        re += mono * angle.cos();
        im += mono * angle.sin();
    }

    2.0 * (re * re + im * im).sqrt() / frames as f64
}

fn assert_all_finite(samples: &[f32]) {
    for (index, &sample) in samples.iter().enumerate() {
        assert!(sample.is_finite(), "non-finite sample at index {index}: {sample}");
    }
}

fn build_bank(sfz: &str, files: &[(&str, Vec<u8>)]) -> Arc<SampleBank> {
    let bank = SampleBank::from_sfz(text!("test-sfz"), sfz, SAMPLE_RATE_HERTZ, |path| {
        for (name, bytes) in files {
            if *name == path {
                return Ok(bytes.clone());
            }
        }
        Err(SampleLoadError::AssetRead { path: Str::copy_str(path), reason: text!("missing fixture") })
    })
    .expect("test SFZ bank parses and decodes cleanly");

    Arc::new(bank)
}

fn engine_with_bank(bank: Arc<SampleBank>, track: TrackId) -> MixerEngine {
    let mut engine = MixerEngine::new(MixerConfig::default());
    assert!(engine.create_track(track, None));
    engine.set_track_sample_bank(track, Some(bank), &mut |_| {});

    engine
}

#[test]
fn sfz_velocity_layers_select_distinct_waveforms_and_scale_amplitude() {
    // Catches broken velocity-to-MIDI mapping, wrong layer selection, or missing `amp_veltrack` scaling.
    let sfz = "\
        <region> key=60 lovel=1 hivel=63 amp_veltrack=100 sample=soft.wav\n\
        <region> key=60 lovel=64 hivel=127 amp_veltrack=100 sample=loud.wav\n\
    ";
    let bank =
        build_bank(sfz, &[("soft.wav", sine_wav(300.0, 4_096, 0.7)), ("loud.wav", sine_wav(1_200.0, 4_096, 0.7))]);
    let track = TrackId::new(1);

    let mut soft_engine = engine_with_bank(Arc::clone(&bank), track);
    soft_engine.note_on(track, 60, 0.25, 0);
    let mut soft_buf = vec![0.0_f32; 2_048 * 2];
    soft_engine.render_block(&mut soft_buf);

    let mut loud_engine = engine_with_bank(bank, track);
    loud_engine.note_on(track, 60, 0.95, 0);
    let mut loud_buf = vec![0.0_f32; 2_048 * 2];
    loud_engine.render_block(&mut loud_buf);

    assert_all_finite(&soft_buf);
    assert_all_finite(&loud_buf);

    let soft_300 = tone_magnitude(&soft_buf, 300.0);
    let soft_1200 = tone_magnitude(&soft_buf, 1_200.0);
    assert!(soft_300 > 0.02, "soft layer should produce 300 Hz tone (got {soft_300})");
    assert!(soft_300 > soft_1200 * 10.0, "soft strike must select soft layer ({soft_300} vs {soft_1200})");

    let loud_300 = tone_magnitude(&loud_buf, 300.0);
    let loud_1200 = tone_magnitude(&loud_buf, 1_200.0);
    assert!(loud_1200 > 0.2, "loud layer should produce 1200 Hz tone (got {loud_1200})");
    assert!(loud_1200 > loud_300 * 10.0, "loud strike must select loud layer ({loud_1200} vs {loud_300})");
    assert!(mono_rms(&loud_buf) > mono_rms(&soft_buf) * 5.0, "loud strike must be substantially louder than soft");
}

#[test]
fn sfz_pitch_shifted_region_plays_at_octave_via_cubic_hermite() {
    // Catches wrong `playback_rate` semitone exponent or broken cubic Hermite boundary interpolation.
    let sfz = "<region> lokey=48 hikey=84 pitch_keycenter=60 amp_veltrack=0 sample=c4.wav\n";
    let bank = build_bank(sfz, &[("c4.wav", sine_wav(440.0, 4_800, 0.6))]);
    let track = TrackId::new(1);

    let mut engine = engine_with_bank(bank, track);
    engine.note_on(track, 72, 0.9, 0);
    let mut buffer = vec![0.0_f32; 2_048 * 2];
    engine.render_block(&mut buffer);

    assert_all_finite(&buffer);
    let base_mag = tone_magnitude(&buffer, 440.0);
    let octave_mag = tone_magnitude(&buffer, 880.0);
    assert!(octave_mag > 0.3, "MIDI 72 over pitch_keycenter=60 must render strong 880 Hz (got {octave_mag})");
    assert!(octave_mag > base_mag * 20.0, "880 Hz octave must dominate 440 Hz root ({octave_mag} vs {base_mag})");
}

#[test]
fn sfz_release_trigger_fires_on_note_off_and_waits_for_sustain_pedal_lift() {
    // Catches missing `trigger=release` playback, premature firing under sustain pedal, or leaking release voices into
    // held `sounding_notes` telemetry.
    let sfz = "\
        <region> key=60 ampeg_release=0.005 amp_veltrack=0 sample=attack.wav\n\
        <region> key=60 trigger=release amp_veltrack=0 sample=release.wav\n\
    ";
    let bank =
        build_bank(sfz, &[("attack.wav", sine_wav(300.0, 8_192, 0.5)), ("release.wav", sine_wav(2_400.0, 2_048, 0.5))]);
    let track = TrackId::new(1);

    // Dry key release fires the release sample immediately and clears held sounding_notes.
    let mut dry = engine_with_bank(Arc::clone(&bank), track);
    dry.note_on(track, 60, 0.8, 0);
    let mut attack_buf = vec![0.0_f32; 512 * 2];
    dry.render_block(&mut attack_buf);
    assert_eq!(dry.telemetry().sounding_count, 1);
    assert!(tone_magnitude(&attack_buf, 300.0) > 0.25);
    assert!(tone_magnitude(&attack_buf, 2_400.0) < 0.02);

    dry.note_off(track, 60, 0);
    let mut release_buf = vec![0.0_f32; 1_024 * 2];
    dry.render_block(&mut release_buf);
    assert_all_finite(&release_buf);
    assert!(
        tone_magnitude(&release_buf, 2_400.0) > 0.25,
        "NoteOff must trigger audible release sample (got {})",
        tone_magnitude(&release_buf, 2_400.0)
    );
    assert_eq!(dry.telemetry().sounding_count, 0, "release-trigger voice must not report as a held sounding note");

    // With sustain pedal held, NoteOff suppresses the release sample until the sustain pedal lifts.
    let mut sustained = engine_with_bank(bank, track);
    sustained.pedal(track, PedalKind::Sustain, 1.0, 0);
    sustained.note_on(track, 60, 0.8, 0);
    let mut scratch = vec![0.0_f32; 512 * 2];
    sustained.render_block(&mut scratch);

    sustained.note_off(track, 60, 0);
    let mut held_buf = vec![0.0_f32; 1_024 * 2];
    sustained.render_block(&mut held_buf);
    assert!(
        tone_magnitude(&held_buf, 2_400.0) < 0.02,
        "release sample must NOT fire while sustain pedal holds the key"
    );
    let held_telemetry = sustained.telemetry();
    assert_eq!(held_telemetry.sounding_count, 1);
    assert!(held_telemetry.sounding[0].sustained_by_pedal);

    sustained.pedal(track, PedalKind::Sustain, 0.0, 0);
    let mut pedal_up_buf = vec![0.0_f32; 1_024 * 2];
    sustained.render_block(&mut pedal_up_buf);
    assert_all_finite(&pedal_up_buf);
    assert!(
        tone_magnitude(&pedal_up_buf, 2_400.0) > 0.25,
        "lifting sustain pedal must trigger the deferred release sample (got {})",
        tone_magnitude(&pedal_up_buf, 2_400.0)
    );
    assert_eq!(sustained.telemetry().sounding_count, 0);
}

#[test]
fn sfz_pedal_state_layers_select_pedal_up_vs_pedal_down_samples() {
    // Catches broken `locc64`/`hicc64` sustain CC64 plumbing during region selection.
    let sfz = "\
        <region> key=60 locc64=0 hicc64=63 amp_veltrack=0 sample=up.wav\n\
        <region> key=60 locc64=64 hicc64=127 amp_veltrack=0 sample=down.wav\n\
    ";
    let bank = build_bank(sfz, &[("up.wav", sine_wav(350.0, 4_096, 0.6)), ("down.wav", sine_wav(1_400.0, 4_096, 0.6))]);
    let track = TrackId::new(1);

    let mut up_engine = engine_with_bank(Arc::clone(&bank), track);
    up_engine.note_on(track, 60, 0.85, 0);
    let mut up_buf = vec![0.0_f32; 2_048 * 2];
    up_engine.render_block(&mut up_buf);

    let mut down_engine = engine_with_bank(bank, track);
    down_engine.pedal(track, PedalKind::Sustain, 1.0, 0);
    down_engine.note_on(track, 60, 0.85, 0);
    let mut down_buf = vec![0.0_f32; 2_048 * 2];
    down_engine.render_block(&mut down_buf);

    assert!(tone_magnitude(&up_buf, 350.0) > tone_magnitude(&up_buf, 1_400.0) * 10.0);
    assert!(tone_magnitude(&down_buf, 1_400.0) > tone_magnitude(&down_buf, 350.0) * 10.0);
}

#[test]
fn sfz_round_robin_selects_distinct_layers_deterministically() {
    // Catches non-deterministic RNG seeding or stuck `lorand`/`hirand` draws that never alternate layers.
    let sfz = "\
        <region> key=60 lorand=0.0 hirand=0.5 amp_veltrack=0 sample=rr_a.wav\n\
        <region> key=60 lorand=0.5 hirand=1.0 amp_veltrack=0 sample=rr_b.wav\n\
    ";
    let bank =
        build_bank(sfz, &[("rr_a.wav", sine_wav(400.0, 1_024, 0.6)), ("rr_b.wav", sine_wav(1_600.0, 1_024, 0.6))]);
    let track = TrackId::new(1);

    let mut engine_one = engine_with_bank(Arc::clone(&bank), track);
    let mut engine_two = engine_with_bank(bank, track);

    let mut hit_a = 0_usize;
    let mut hit_b = 0_usize;
    let mut buf_one = vec![0.0_f32; 1_024 * 2];
    let mut buf_two = vec![0.0_f32; 1_024 * 2];

    for _ in 0..12 {
        engine_one.note_on(track, 60, 0.8, 0);
        engine_two.note_on(track, 60, 0.8, 0);
        engine_one.render_block(&mut buf_one);
        engine_two.render_block(&mut buf_two);
        assert_eq!(buf_one, buf_two, "round-robin PRNG must be bit-exact deterministic across engines");

        if tone_magnitude(&buf_one, 400.0) > tone_magnitude(&buf_one, 1_600.0) {
            hit_a += 1;
        } else {
            hit_b += 1;
        }
    }

    assert!(
        hit_a > 0 && hit_b > 0,
        "round-robin must visit both regions across repeated strikes (a={hit_a}, b={hit_b})"
    );
}

#[test]
fn sfz_soft_pedal_darkens_high_frequencies_via_una_corda_lowpass() {
    // Catches bypassed or broken una corda low-pass darkening on multi-sample voices.
    let sfz = "\
        <region> key=60 amp_veltrack=0 sample=low.wav\n\
        <region> key=62 amp_veltrack=0 sample=high.wav\n\
    ";
    let bank =
        build_bank(sfz, &[("low.wav", sine_wav(300.0, 4_096, 0.5)), ("high.wav", sine_wav(6_000.0, 4_096, 0.5))]);
    let track = TrackId::new(1);

    let measure_ratio = |soft_amount: f32| -> f64 {
        let mut low_engine = engine_with_bank(Arc::clone(&bank), track);
        if soft_amount > 0.0 {
            low_engine.pedal(track, PedalKind::Soft, soft_amount, 0);
        }
        low_engine.note_on(track, 60, 0.85, 0);
        let mut low_buf = vec![0.0_f32; 2_048 * 2];
        low_engine.render_block(&mut low_buf);

        let mut high_engine = engine_with_bank(Arc::clone(&bank), track);
        if soft_amount > 0.0 {
            high_engine.pedal(track, PedalKind::Soft, soft_amount, 0);
        }
        high_engine.note_on(track, 62, 0.85, 0);
        let mut high_buf = vec![0.0_f32; 2_048 * 2];
        high_engine.render_block(&mut high_buf);

        assert_all_finite(&low_buf);
        assert_all_finite(&high_buf);

        mono_rms(&high_buf) / mono_rms(&low_buf).max(1e-6)
    };

    let dry_ratio = measure_ratio(0.0);
    let soft_ratio = measure_ratio(1.0);
    assert!(
        soft_ratio < dry_ratio * 0.5,
        "full Soft pedal must strongly attenuate 6 kHz relative to 300 Hz (dry_ratio={dry_ratio}, soft_ratio={soft_ratio})"
    );
}

#[test]
fn sfz_choke_group_silences_target_group_without_affecting_other_voices() {
    // Catches inverted `group`/`off_by` choke logic or cross-group silencing bugs.
    let sfz = "\
        <region> key=46 group=1 off_by=1 ampeg_release=1.5 amp_veltrack=0 sample=open.wav\n\
        <region> key=42 group=1 amp_veltrack=0 sample=closed.wav\n\
        <region> key=51 group=2 off_by=2 amp_veltrack=0 sample=bell.wav\n\
    ";
    let bank = build_bank(
        sfz,
        &[
            ("open.wav", sine_wav(500.0, 16_384, 0.45)),
            ("closed.wav", sine_wav(2_000.0, 1_024, 0.45)),
            ("bell.wav", sine_wav(900.0, 16_384, 0.45)),
        ],
    );
    let track = TrackId::new(1);

    let mut engine = engine_with_bank(bank, track);
    engine.note_on(track, 46, 0.9, 0);
    engine.note_on(track, 51, 0.9, 0);
    // 960 frames at 48 kHz (20 ms) gives exact integer cycle counts for 500 Hz, 900 Hz, and 2000 Hz.
    let mut before = vec![0.0_f32; 960 * 2];
    engine.render_block(&mut before);
    let open_before = tone_magnitude(&before, 500.0);
    let bell_before = tone_magnitude(&before, 900.0);
    assert!(open_before > 0.2 && bell_before > 0.2);

    // Closed hi-hat (`group=1`) chokes open hi-hat (`off_by=1`) without disturbing group 2 bell.
    engine.note_on(track, 42, 0.9, 0);
    let mut transition = vec![0.0_f32; 2_048 * 2];
    engine.render_block(&mut transition);

    let mut after = vec![0.0_f32; 960 * 2];
    engine.render_block(&mut after);
    assert_all_finite(&after);

    let open_after = tone_magnitude(&after, 500.0);
    let bell_after = tone_magnitude(&after, 900.0);
    assert!(
        open_after < open_before * 0.03,
        "choke group must silence open hi-hat cleanly (before={open_before}, after={open_after})"
    );
    assert!(
        bell_after > bell_before * 0.8,
        "unrelated group 2 bell must keep ringing cleanly (before={bell_before}, after={bell_after})"
    );
}

#[test]
fn sfz_falls_back_to_builtin_synth_for_unmapped_pitches() {
    // Catches silent failure when an SFZ instrument only covers a subset of MIDI keys.
    let sfz = "<region> key=60 amp_veltrack=0 sample=c4.wav\n";
    let bank = build_bank(sfz, &[("c4.wav", sine_wav(261.63, 2_048, 0.5))]);
    let track = TrackId::new(1);

    let mut engine = engine_with_bank(bank, track);
    engine.note_on(track, 72, 0.85, 0);
    let mut buffer = vec![0.0_f32; 2_048 * 2];
    engine.render_block(&mut buffer);

    assert_all_finite(&buffer);
    assert!(mono_rms(&buffer) > 0.01, "unmapped pitch should fall back cleanly to built-in 6-partial synth");
}
