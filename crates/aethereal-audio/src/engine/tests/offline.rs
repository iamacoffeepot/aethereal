//! Deterministic offline rendering and RIFF/WAVE header/payload verification (ADR-0073 §3).

use crate::engine::mixer_engine::{MixerConfig, MixerEngine};
use crate::engine::offline::{encode_wav_f32, encode_wav_pcm16, render_offline, render_score_offline};
use crate::ids::TrackId;
use crate::mail::PedalKind;
use crate::mixer::{MasterBus, TrackStrip};
use crate::score::{Score, ScoreNote, ScorePedal, ScoreTrack, TempoPoint};
use alloc::vec;

fn sample_score() -> Score {
    Score {
        tempo_map: vec![TempoPoint { beat_micros: 0, beats_per_minute: 120.0 }],
        tracks: vec![ScoreTrack {
            track: TrackId::new(1),
            notes: vec![
                ScoreNote { start_beat_micros: 0, duration_beat_micros: 500_000, pitch_midi: 60, velocity: 0.85 },
                ScoreNote { start_beat_micros: 250_000, duration_beat_micros: 500_000, pitch_midi: 64, velocity: 0.75 },
                ScoreNote { start_beat_micros: 500_000, duration_beat_micros: 500_000, pitch_midi: 67, velocity: 0.80 },
            ],
            pedals: vec![
                ScorePedal { beat_micros: 0, kind: PedalKind::Sustain, amount: 1.0 },
                ScorePedal { beat_micros: 900_000, kind: PedalKind::Sustain, amount: 0.0 },
            ],
        }],
    }
}

#[test]
fn offline_wav_export_has_valid_riff_headers_and_is_bit_deterministic() {
    // Catches malformed RIFF/WAVE headers or nondeterministic DSP state across repeated offline bounces.
    let score = sample_score();
    let config = MixerConfig { sample_rate_hertz: 48_000, ..MixerConfig::default() };
    let strips = [(TrackId::new(1), TrackStrip::default(), None)];

    let run_a = render_score_offline(&score, config, 0, 1_000_000, 150, MasterBus::default(), &strips, None);
    let run_b = render_score_offline(&score, config, 0, 1_000_000, 150, MasterBus::default(), &strips, None);

    let wav_a = encode_wav_pcm16(&run_a.pcm_interleaved, run_a.sample_rate_hertz);
    let wav_b = encode_wav_pcm16(&run_b.pcm_interleaved, run_b.sample_rate_hertz);

    assert_eq!(wav_a, wav_b, "offline WAV bounce must be bit-exact deterministic across repeated runs");
    assert!(run_a.peak_decibels > -40.0, "rendered chord must be audible, got {} dBFS", run_a.peak_decibels);
    assert_eq!(run_a.duration_millis, 650);

    // Verify standard 44-byte PCM16 RIFF/WAVE header layout.
    assert!(wav_a.len() > 44);
    assert_eq!(&wav_a[0..4], b"RIFF");
    assert_eq!(&wav_a[8..12], b"WAVE");
    assert_eq!(&wav_a[12..16], b"fmt ");
    assert_eq!(u32::from_le_bytes([wav_a[16], wav_a[17], wav_a[18], wav_a[19]]), 16);
    assert_eq!(u16::from_le_bytes([wav_a[20], wav_a[21]]), 1);
    assert_eq!(u16::from_le_bytes([wav_a[22], wav_a[23]]), 2);
    assert_eq!(u32::from_le_bytes([wav_a[24], wav_a[25], wav_a[26], wav_a[27]]), 48_000);
    assert_eq!(u16::from_le_bytes([wav_a[34], wav_a[35]]), 16);
    assert_eq!(&wav_a[36..40], b"data");
    let data_bytes = u32::from_le_bytes([wav_a[40], wav_a[41], wav_a[42], wav_a[43]]) as usize;
    assert_eq!(wav_a.len(), 44 + data_bytes);

    // Also verify IEEE float32 WAV encoder header.
    let wav_f32 = encode_wav_f32(&run_a.pcm_interleaved, run_a.sample_rate_hertz);
    assert_eq!(&wav_f32[0..4], b"RIFF");
    assert_eq!(u16::from_le_bytes([wav_f32[20], wav_f32[21]]), 3);
    assert_eq!(u16::from_le_bytes([wav_f32[34], wav_f32[35]]), 32);
    assert_eq!(wav_f32.len(), 44 + run_a.pcm_interleaved.len() * 4);
}

#[test]
fn render_offline_matches_direct_block_rendering() {
    // Catches chunk-boundary truncation in `render_offline`.
    let track = TrackId::new(1);
    let mut engine_a = MixerEngine::new(MixerConfig::default());
    engine_a.note_on(track, 60, 0.8, 0);
    let offline = render_offline(&mut engine_a, 1_000, 128);

    let mut engine_b = MixerEngine::new(MixerConfig::default());
    engine_b.note_on(track, 60, 0.8, 0);
    let mut direct = vec![0.0_f32; 1_000 * 2];
    engine_b.render_block(&mut direct);

    assert_eq!(offline.len(), 2_000);
    for (a, b) in offline.iter().zip(&direct) {
        assert!((a - b).abs() < 1e-6, "chunked offline render must match single-block render");
    }
}
