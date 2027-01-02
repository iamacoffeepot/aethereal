//! Deterministic offline rendering and RIFF/WAVE header/payload verification (ADR-0073 §3).

use crate::engine::mixer_engine::{MixerConfig, MixerEngine};
use crate::engine::mp3::{Mp3EncodeError, encode_mp3};
use crate::engine::offline::{encode_wav_f32, encode_wav_pcm16, render_score_offline, render_score_tracks_offline};
use crate::engine::timeline::CompiledScore;
use crate::ids::TrackId;
use crate::mail::{Mp3Bitrate, PedalKind};
use crate::mixer::{MasterBus, TrackStrip};
use crate::score::{Score, ScoreNote, ScorePedal, ScoreTrack, TempoPoint, TransportCommand};
use alloc::vec;
use alloc::vec::Vec;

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
fn offline_mp3_export_emits_valid_mpeg1_layer3_frames_with_info_header_and_is_deterministic() {
    // Catches invalid MPEG-1 Layer III framing, nondeterministic encoding, missing Info header, or ignored bitrate.
    let score = sample_score();
    let config = MixerConfig { sample_rate_hertz: 48_000, ..MixerConfig::default() };
    let strips = [(TrackId::new(1), TrackStrip::default(), None)];
    let rendered = render_score_offline(&score, config, 0, 1_000_000, 150, MasterBus::default(), &strips, None);

    let mp3_320_a = encode_mp3(&rendered.pcm_interleaved, rendered.sample_rate_hertz, Mp3Bitrate::Kilobits320)
        .expect("48 kHz 320 kbps MP3 encoding must succeed");
    let mp3_320_b = encode_mp3(&rendered.pcm_interleaved, rendered.sample_rate_hertz, Mp3Bitrate::Kilobits320)
        .expect("repeated 48 kHz 320 kbps MP3 encoding must succeed");
    let mp3_128 = encode_mp3(&rendered.pcm_interleaved, rendered.sample_rate_hertz, Mp3Bitrate::Kilobits128)
        .expect("48 kHz 128 kbps MP3 encoding must succeed");

    assert_eq!(mp3_320_a, mp3_320_b, "offline MP3 encoding must be bit-deterministic across repeated runs");
    assert!(mp3_320_a.len() > 2_048, "MP3 output must contain multiple audio frames, got {} bytes", mp3_320_a.len());
    assert!(mp3_320_a.len() > mp3_128.len(), "320 kbps CBR MP3 must be larger than 128 kbps for identical audio");

    // Verify MPEG-1 Layer III frame sync (`0xFF 0xFB` or `0xFF 0xFA`) and CBR `Info` header tag.
    assert_eq!(mp3_320_a[0], 0xFF);
    assert_eq!(mp3_320_a[1] & 0xFE, 0xFA, "header must signal MPEG-1 Layer III");
    assert!(mp3_320_a[..256].windows(4).any(|window| window == b"Info"), "first frame must carry CBR Info header");

    let rejected = encode_mp3(&rendered.pcm_interleaved, 96_000, Mp3Bitrate::Kilobits192);
    assert_eq!(rejected, Err(Mp3EncodeError::UnsupportedSampleRate { sample_rate_hertz: 96_000 }));
}

#[test]
fn offline_stem_filtering_isolates_selected_tracks_and_ignores_excluded_track_solo() {
    // Catches leaked notes from non-selected tracks or excluded tracks' solo flags muting a bounced stem.
    let track_a = TrackId::new(1);
    let track_b = TrackId::new(2);
    let track_silent = TrackId::new(3);
    let score = Score {
        tempo_map: vec![TempoPoint { beat_micros: 0, beats_per_minute: 120.0 }],
        tracks: vec![
            ScoreTrack {
                track: track_a,
                notes: vec![ScoreNote {
                    start_beat_micros: 0,
                    duration_beat_micros: 500_000,
                    pitch_midi: 60,
                    velocity: 0.85,
                }],
                pedals: Vec::new(),
            },
            ScoreTrack {
                track: track_b,
                notes: vec![ScoreNote {
                    start_beat_micros: 0,
                    duration_beat_micros: 500_000,
                    pitch_midi: 72,
                    velocity: 0.85,
                }],
                pedals: Vec::new(),
            },
            ScoreTrack { track: track_silent, notes: Vec::new(), pedals: Vec::new() },
        ],
    };
    let config = MixerConfig { sample_rate_hertz: 48_000, ..MixerConfig::default() };
    let strips = [
        (track_a, TrackStrip::default(), None),
        (track_b, TrackStrip { solo: true, ..TrackStrip::default() }, None),
        (track_silent, TrackStrip::default(), None),
    ];

    let stem_a =
        render_score_tracks_offline(&score, config, 0, 500_000, 100, MasterBus::default(), &strips, None, &[track_a]);
    let stem_b =
        render_score_tracks_offline(&score, config, 0, 500_000, 100, MasterBus::default(), &strips, None, &[track_b]);
    let stem_silent = render_score_tracks_offline(
        &score,
        config,
        0,
        500_000,
        100,
        MasterBus::default(),
        &strips,
        None,
        &[track_silent],
    );
    let plain_strips = [
        (track_a, TrackStrip::default(), None),
        (track_b, TrackStrip::default(), None),
        (track_silent, TrackStrip::default(), None),
    ];
    let full_mix =
        render_score_tracks_offline(&score, config, 0, 500_000, 100, MasterBus::default(), &plain_strips, None, &[]);

    assert!(stem_a.peak_decibels > -40.0, "track A stem must remain audible even when excluded track B is soloed");
    assert!(stem_b.peak_decibels > -40.0, "track B stem must be audible");
    assert!(
        stem_silent.peak_decibels < -100.0,
        "silent track stem must render silence, got {}",
        stem_silent.peak_decibels
    );
    assert_ne!(stem_a.pcm_interleaved, full_mix.pcm_interleaved, "track A stem must differ from full 2-track mix");
    assert_ne!(stem_a.pcm_interleaved, stem_b.pcm_interleaved, "track A and track B stems must differ");
}

/// `score` played live from its beginning for `frames` frames, as the transport schedules it.
fn played(score: &Score, config: MixerConfig, frames: usize) -> Vec<f32> {
    let mut engine = MixerEngine::new(config);
    for track in &score.tracks {
        let _ = engine.create_track(track.track, None);
    }
    engine.set_score(CompiledScore::from_score(score), &mut |_| {});
    engine.set_transport(TransportCommand::Play);
    let mut heard = vec![0.0; frames * 2];
    for block in heard.chunks_mut(512) {
        engine.render_block(block);
    }

    heard
}

#[test]
fn a_bounce_is_what_playback_sounds() {
    // Catches the bounce ordering one beat's events by a rule of its own: a pedal pressed as a note ends is heard before
    // the release, so the note rings on in the file and not in the room. And a note of no length, which playback leaves
    // out, struck for a frame as a click.
    let track = TrackId::new(1);
    let score = Score {
        tempo_map: Vec::new(),
        tracks: vec![ScoreTrack {
            track,
            notes: vec![
                ScoreNote { start_beat_micros: 0, duration_beat_micros: 250_000, pitch_midi: 60, velocity: 0.85 },
                ScoreNote { start_beat_micros: 750_000, duration_beat_micros: 0, pitch_midi: 72, velocity: 0.85 },
            ],
            pedals: vec![ScorePedal { beat_micros: 250_000, kind: PedalKind::Sustain, amount: 1.0 }],
        }],
    };
    let config = MixerConfig { sample_rate_hertz: 48_000, ..MixerConfig::default() };

    let bounced = render_score_offline(&score, config, 0, 1_000_000, 0, MasterBus::default(), &[], None);

    assert!(bounced.peak_decibels > -40.0, "the first note is heard, got {} dBFS", bounced.peak_decibels);
    let played = played(&score, config, bounced.pcm_interleaved.len() / 2);
    let differs = played.iter().zip(&bounced.pcm_interleaved).position(|(played, bounced)| played != bounced);
    assert_eq!(differs, None, "the first sample of the bounce that playback does not sound");
}

#[test]
fn a_bounced_note_is_let_go_by_the_last_beat_ahead_of_its_pedal_and_a_frame_after_it_is_struck() {
    // Catches a note cut by the end of the bounce never released, so it holds at full level through the tail, or released
    // only after a pedal pressed on the last beat, which would hold it there; and one shorter than a frame let go on the
    // frame it is struck on.
    let track = TrackId::new(1);
    let note = |duration_beat_micros| ScoreNote {
        start_beat_micros: 250_000,
        duration_beat_micros,
        pitch_midi: 60,
        velocity: 0.85,
    };
    let score = |note| Score {
        tempo_map: Vec::new(),
        tracks: vec![ScoreTrack {
            track,
            notes: vec![note],
            pedals: vec![ScorePedal { beat_micros: 500_000, kind: PedalKind::Sustain, amount: 1.0 }],
        }],
    };
    let bounce = |score: &Score| {
        let config = MixerConfig { sample_rate_hertz: 48_000, ..MixerConfig::default() };
        render_score_offline(score, config, 0, 500_000, 500, MasterBus::default(), &[], None).pcm_interleaved
    };

    let held_past = bounce(&score(note(4_000_000)));
    let ended_there = bounce(&score(note(250_000)));

    assert!(held_past == ended_there, "a note held past the end sounds as one that ends there");

    // A frame is 41.7 micro-beats at 120 beats a minute, so a note of 42 is let go on the next.
    let shortest = bounce(&score(note(1)));
    let one_frame = bounce(&score(note(42)));
    assert!(shortest == one_frame, "a note shorter than a frame sounds as one of a frame");
}
