//! Deterministic tests for [`CompiledScore`], piecewise tempo-map transport, sample-accurate live scheduling,
//! loop wrapping, `Pause`/`Stop`/`SeekBeat`, and off-thread [`CompiledScore`] retirement (ADR-0073 §3, §7).

use crate::engine::bridge::{AudioBridge, AudioCommand};
use crate::engine::mixer_engine::{MixerConfig, MixerEngine};
use crate::engine::timeline::{
    CompiledScore, DEFAULT_BEATS_PER_MINUTE, MAX_BEATS_PER_MINUTE, MIN_BEATS_PER_MINUTE, TimelineEventKind,
};
use crate::ids::TrackId;
use crate::mail::PedalKind;
use crate::score::{Score, ScoreNote, ScorePedal, ScoreTrack, TempoPoint, TransportCommand};
use alloc::vec;
use alloc::vec::Vec;

const TEST_RATE_HERTZ: u32 = 48_000;

fn render_chunked(engine: &mut MixerEngine, total_frames: usize, block_frames: usize) -> Vec<f32> {
    let mut output = vec![0.0_f32; total_frames * 2];
    let mut cursor = 0_usize;
    while cursor < total_frames {
        let count = (total_frames - cursor).min(block_frames);
        engine.render_block(&mut output[cursor * 2..(cursor + count) * 2]);
        cursor += count;
    }

    output
}

fn first_audible_frame(interleaved: &[f32], threshold: f32) -> Option<usize> {
    interleaved.chunks_exact(2).position(|pair| pair[0].abs() > threshold || pair[1].abs() > threshold)
}

#[test]
fn compiled_score_sanitizes_tempo_map_and_orders_same_beat_events() {
    // Catches unsorted or out-of-range tempo maps, missing beat-0 anchor, non-zero-alloc empty defaults, and
    // same-timestamp NoteOn/NoteOff collisions where a re-struck pitch could be killed by the prior note's NoteOff.
    let empty = CompiledScore::default();
    assert!(!empty.has_heap_allocations(), "CompiledScore::default must perform zero heap allocations");
    assert!(empty.is_empty());
    assert_eq!(empty.advance_beat_micros(0, 24_000, TEST_RATE_HERTZ, 1.0), 1_000_000);
    assert!((empty.frames_between_beats(0, 1_000_000, TEST_RATE_HERTZ, 1.0) - 24_000.0).abs() < 1e-6);

    let track = TrackId::new(1);
    let score = Score {
        tempo_map: vec![
            TempoPoint { beat_micros: 2_000_000, beats_per_minute: 5_000.0 },
            TempoPoint { beat_micros: 1_000_000, beats_per_minute: 2.0 },
            TempoPoint { beat_micros: 1_000_000, beats_per_minute: f32::NAN },
        ],
        tracks: vec![ScoreTrack {
            track,
            notes: vec![
                ScoreNote { start_beat_micros: 0, duration_beat_micros: 500_000, pitch_midi: 60, velocity: 0.8 },
                ScoreNote { start_beat_micros: 500_000, duration_beat_micros: 500_000, pitch_midi: 60, velocity: 0.9 },
                ScoreNote { start_beat_micros: 250_000, duration_beat_micros: 0, pitch_midi: 64, velocity: 0.7 },
            ],
            pedals: vec![ScorePedal { beat_micros: 500_000, kind: PedalKind::Sustain, amount: 0.0 }],
        }],
    };

    let compiled = CompiledScore::from_score(&score);
    assert!(compiled.has_heap_allocations());
    assert_eq!(
        compiled.tempo_map(),
        &[
            TempoPoint { beat_micros: 0, beats_per_minute: DEFAULT_BEATS_PER_MINUTE },
            TempoPoint { beat_micros: 1_000_000, beats_per_minute: DEFAULT_BEATS_PER_MINUTE },
            TempoPoint { beat_micros: 2_000_000, beats_per_minute: MAX_BEATS_PER_MINUTE },
        ]
    );

    let clamped_low = CompiledScore::from_score(&Score {
        tempo_map: vec![TempoPoint { beat_micros: 0, beats_per_minute: 1.0 }],
        tracks: Vec::new(),
    });
    assert_eq!(clamped_low.tempo_map()[0].beats_per_minute, MIN_BEATS_PER_MINUTE);

    let at_half_beat: Vec<TimelineEventKind> =
        compiled.events().iter().filter(|event| event.beat_micros == 500_000).map(|event| event.kind).collect();
    assert_eq!(
        at_half_beat,
        vec![
            TimelineEventKind::NoteOff { track, pitch_midi: 60 },
            TimelineEventKind::Pedal { track, kind: PedalKind::Sustain, amount: 0.0 },
            TimelineEventKind::NoteOn { track, pitch_midi: 60, velocity: 0.9 },
        ],
        "events at identical timestamps must fire NoteOff -> Pedal -> NoteOn"
    );
    assert_eq!(compiled.cursor_for_beat(500_000), 1);
}

#[test]
fn multi_tempo_map_advances_beats_and_places_onsets_sample_accurately() {
    // Catches hardcoded 120 BPM transport drift and inaccurate beat-to-frame scheduling across tempo changes.
    let track = TrackId::new(1);
    let score = Score {
        tempo_map: vec![
            TempoPoint { beat_micros: 0, beats_per_minute: 60.0 },
            TempoPoint { beat_micros: 1_000_000, beats_per_minute: 180.0 },
        ],
        tracks: vec![ScoreTrack {
            track,
            notes: vec![
                // Beat 1.0 occurs at exact 1.0 s = 48_000 frames (60 BPM); duration 0.5 beats at 180 BPM = 8_000 frames.
                ScoreNote {
                    start_beat_micros: 1_000_000,
                    duration_beat_micros: 500_000,
                    pitch_midi: 60,
                    velocity: 0.9,
                },
            ],
            pedals: Vec::new(),
        }],
    };
    let compiled = CompiledScore::from_score(&score);

    // Verify exact piecewise math across the 60 BPM -> 180 BPM boundary.
    assert!((compiled.frames_between_beats(0, 1_000_000, TEST_RATE_HERTZ, 1.0) - 48_000.0).abs() < 1e-6);
    assert!((compiled.frames_between_beats(1_000_000, 2_000_000, TEST_RATE_HERTZ, 1.0) - 16_000.0).abs() < 1e-6);
    assert!((compiled.frames_between_beats(500_000, 1_500_000, TEST_RATE_HERTZ, 1.0) - 32_000.0).abs() < 1e-6);
    assert_eq!(compiled.advance_beat_micros(0, 48_000, TEST_RATE_HERTZ, 1.0), 1_000_000);
    assert_eq!(compiled.advance_beat_micros(0, 64_000, TEST_RATE_HERTZ, 1.0), 2_000_000);

    let mut engine = MixerEngine::new(MixerConfig { sample_rate_hertz: TEST_RATE_HERTZ, ..MixerConfig::default() });
    let mut discard = |_| {};
    assert!(engine.create_track(track, None));
    engine.set_score(compiled, &mut discard);
    engine.set_transport(TransportCommand::Play);

    // Render 64_000 frames in 256-frame blocks (so frame 48_000 falls mid-block at offset 128).
    let pcm = render_chunked(&mut engine, 64_000, 256);

    let onset_frame = first_audible_frame(&pcm, 1e-5).expect("score note at beat 1.0 must trigger live");
    assert_eq!(onset_frame, 48_000, "beat-1.0 note at 60 BPM must start on exact frame 48_000");
    assert_eq!(
        engine.telemetry().playhead_beat_micros,
        2_000_000,
        "chunked tempo-map playback must reach beat 2.0 at frame 64_000 without drift"
    );
    assert_eq!(engine.telemetry().playhead_frames, 64_000);
}

#[test]
fn live_play_fires_beat_zero_on_frame_zero_and_honors_sustain_pedal() {
    // Catches missed beat-0 onsets (off-by-one open interval) and missing live Pedal dispatch during score playback.
    let track = TrackId::new(1);
    let score = Score {
        tempo_map: vec![TempoPoint { beat_micros: 0, beats_per_minute: 120.0 }],
        tracks: vec![ScoreTrack {
            track,
            notes: vec![ScoreNote {
                start_beat_micros: 0,
                duration_beat_micros: 250_000,
                pitch_midi: 64,
                velocity: 0.9,
            }],
            pedals: vec![
                ScorePedal { beat_micros: 0, kind: PedalKind::Sustain, amount: 1.0 },
                ScorePedal { beat_micros: 750_000, kind: PedalKind::Sustain, amount: 0.0 },
            ],
        }],
    };
    let compiled = CompiledScore::from_score(&score);

    let mut engine = MixerEngine::new(MixerConfig { sample_rate_hertz: TEST_RATE_HERTZ, ..MixerConfig::default() });
    let mut discard = |_| {};
    assert!(engine.create_track(track, None));
    engine.set_score(compiled, &mut discard);
    engine.set_transport(TransportCommand::Play);

    // Beat-0 note must fire on exact frame 0 of the first block.
    let first_block = render_chunked(&mut engine, 256, 256);
    assert_eq!(first_audible_frame(&first_block, 1e-5), Some(0), "beat-0 note must sound on frame 0");
    let first_telemetry = engine.telemetry();
    assert_eq!(first_telemetry.sounding_count, 1);
    assert_eq!(first_telemetry.sounding[0].pitch_midi, 64);
    assert!(!first_telemetry.sounding[0].sustained_by_pedal);

    // Advance past NoteOff at beat 250_000 (6_000 frames) to beat 500_000 (12_000 frames): sustain must hold the note.
    let _ = render_chunked(&mut engine, 12_000 - 256, 256);
    let held_telemetry = engine.telemetry();
    assert_eq!(held_telemetry.sounding_count, 1, "sustain pedal must keep note sounding past NoteOff");
    assert!(held_telemetry.sounding[0].sustained_by_pedal, "telemetry must report note as sustained by pedal");

    // Advance past sustain pedal-up at beat 750_000 (18_000 frames) plus release tail: voice must finish cleanly.
    let _ = render_chunked(&mut engine, 24_000, 256);
    assert_eq!(engine.active_voices(), 0, "note must release and finish cleanly after timed sustain pedal-up");
}

#[test]
fn tempo_scale_halves_onset_spacing_at_double_speed() {
    // Catches ignored `SetTempoScale` in beat advancement or event offset conversion.
    let track = TrackId::new(1);
    let score = Score {
        tempo_map: vec![TempoPoint { beat_micros: 0, beats_per_minute: 120.0 }],
        tracks: vec![ScoreTrack {
            track,
            notes: vec![ScoreNote {
                start_beat_micros: 1_000_000,
                duration_beat_micros: 250_000,
                pitch_midi: 67,
                velocity: 0.85,
            }],
            pedals: Vec::new(),
        }],
    };
    let compiled = CompiledScore::from_score(&score);

    let mut engine = MixerEngine::new(MixerConfig { sample_rate_hertz: TEST_RATE_HERTZ, ..MixerConfig::default() });
    let mut discard = |_| {};
    assert!(engine.create_track(track, None));
    engine.set_score(compiled, &mut discard);
    engine.set_transport(TransportCommand::SetTempoScale { ratio: 2.0 });
    engine.set_transport(TransportCommand::Play);

    // At 120 BPM * 2.0 = 240 BPM, beat 1.0 lands at 12_000 frames (half of 24_000) and beat 2.0 at 24_000 frames.
    let pcm = render_chunked(&mut engine, 24_000, 256);
    assert_eq!(first_audible_frame(&pcm, 1e-5), Some(12_000), "2.0x tempo scale must halve time to beat 1.0");
    assert_eq!(engine.telemetry().playhead_beat_micros, 2_000_000);
}

#[test]
fn loop_wrap_releases_active_voices_and_retriggers_looped_notes_cleanly() {
    // Catches stuck voices across loop wraps, missed post-wrap re-triggers, and infinite loops on tiny loop spans.
    let track = TrackId::new(1);
    let score = Score {
        tempo_map: vec![TempoPoint { beat_micros: 0, beats_per_minute: 120.0 }],
        tracks: vec![ScoreTrack {
            track,
            notes: vec![
                // Duration intentionally exceeds loop_end (1_000_000) so wrap must release it cleanly.
                ScoreNote { start_beat_micros: 0, duration_beat_micros: 1_500_000, pitch_midi: 60, velocity: 0.9 },
                ScoreNote { start_beat_micros: 500_000, duration_beat_micros: 250_000, pitch_midi: 67, velocity: 0.85 },
            ],
            pedals: vec![ScorePedal { beat_micros: 0, kind: PedalKind::Sustain, amount: 1.0 }],
        }],
    };
    let compiled = CompiledScore::from_score(&score);

    let mut engine = MixerEngine::new(MixerConfig { sample_rate_hertz: TEST_RATE_HERTZ, ..MixerConfig::default() });
    let mut discard = |_| {};
    assert!(engine.create_track(track, None));
    engine.set_score(compiled, &mut discard);
    engine.set_transport(TransportCommand::SetLoop { start_beat_micros: 0, end_beat_micros: 1_000_000, enabled: true });
    engine.set_transport(TransportCommand::Play);

    // Loop span is 1 beat at 120 BPM = 24_000 frames. Render 3 full iterations in 512-frame chunks (mid-chunk wraps).
    let mut saw_second_iteration_retrigger = false;
    let mut saw_third_iteration_retrigger = false;
    let mut buffer = vec![0.0_f32; 512 * 2];

    for block in 0..144_usize {
        engine.render_block(&mut buffer);
        let telemetry = engine.telemetry();
        assert!(
            telemetry.playhead_beat_micros < 1_000_000,
            "looped playhead must remain inside [0, 1_000_000), got {}",
            telemetry.playhead_beat_micros
        );

        let frames_so_far = (block + 1) * 512;
        if (24_000..25_024).contains(&frames_so_far) {
            saw_second_iteration_retrigger |=
                telemetry.sounding[..usize::from(telemetry.sounding_count)].iter().any(|note| note.pitch_midi == 60);
        }
        if (48_000..49_024).contains(&frames_so_far) {
            saw_third_iteration_retrigger |=
                telemetry.sounding[..usize::from(telemetry.sounding_count)].iter().any(|note| note.pitch_midi == 60);
        }
    }

    assert!(saw_second_iteration_retrigger, "looped beat-0 note must re-trigger on iteration 2");
    assert!(saw_third_iteration_retrigger, "looped beat-0 note must re-trigger on iteration 3");

    // Degenerate 1-micro-beat loop span must terminate cleanly without hanging or producing non-finite samples.
    engine.set_transport(TransportCommand::SetLoop { start_beat_micros: 0, end_beat_micros: 1, enabled: true });
    engine.render_block(&mut buffer);
    for &sample in &buffer {
        assert!(sample.is_finite(), "tiny loop wrap must produce finite samples");
    }

    engine.set_transport(TransportCommand::Stop);
    let _ = render_chunked(&mut engine, 24_000, 512);
    assert_eq!(engine.active_voices(), 0, "Stop after looping must leave zero stuck voices");
}

#[test]
fn pause_stop_and_seek_beat_leave_zero_stuck_voices_and_resume_accurately() {
    // Catches stuck notes on Pause/SeekBeat and stale `score_cursor` failing to play notes at the sought beat.
    let track = TrackId::new(1);
    let score = Score {
        tempo_map: vec![TempoPoint { beat_micros: 0, beats_per_minute: 120.0 }],
        tracks: vec![ScoreTrack {
            track,
            notes: vec![
                ScoreNote { start_beat_micros: 0, duration_beat_micros: 1_000_000, pitch_midi: 60, velocity: 0.9 },
                ScoreNote {
                    start_beat_micros: 2_000_000,
                    duration_beat_micros: 500_000,
                    pitch_midi: 72,
                    velocity: 0.9,
                },
            ],
            pedals: vec![ScorePedal { beat_micros: 0, kind: PedalKind::Sustain, amount: 1.0 }],
        }],
    };
    let compiled = CompiledScore::from_score(&score);

    let mut engine = MixerEngine::new(MixerConfig { sample_rate_hertz: TEST_RATE_HERTZ, ..MixerConfig::default() });
    let mut discard = |_| {};
    assert!(engine.create_track(track, None));
    engine.set_score(compiled, &mut discard);
    engine.set_transport(TransportCommand::Play);

    let _ = render_chunked(&mut engine, 512, 512);
    let paused_beat = engine.telemetry().playhead_beat_micros;
    assert!(paused_beat > 0);
    assert_eq!(engine.telemetry().sounding_count, 1);

    // Pause must release held and sustained voices and freeze the playhead.
    engine.set_transport(TransportCommand::Pause);
    let _ = render_chunked(&mut engine, 24_000, 512);
    assert_eq!(engine.active_voices(), 0, "Pause must release active and pedal-sustained voices");
    assert_eq!(engine.telemetry().playhead_beat_micros, paused_beat, "Pause must keep playhead position");

    // SeekBeat to 2_000_000 and Play must trigger pitch 72 on frame 0 without re-triggering pitch 60.
    engine.set_transport(TransportCommand::SeekBeat { beat_micros: 2_000_000 });
    engine.set_transport(TransportCommand::Play);
    let resumed = render_chunked(&mut engine, 512, 512);
    assert_eq!(first_audible_frame(&resumed, 1e-5), Some(0), "SeekBeat + Play must trigger note at sought beat");
    let resumed_telemetry = engine.telemetry();
    assert_eq!(resumed_telemetry.sounding_count, 1);
    assert_eq!(resumed_telemetry.sounding[0].pitch_midi, 72);

    // Stop must rewind to beat 0 and release voices cleanly.
    engine.set_transport(TransportCommand::Stop);
    let _ = render_chunked(&mut engine, 24_000, 512);
    assert!(!engine.telemetry().transport_playing);
    assert_eq!(engine.telemetry().playhead_beat_micros, 0);
    assert_eq!(engine.active_voices(), 0);
}

#[test]
fn set_score_retires_displaced_compiled_score_off_thread() {
    // Catches spurious retire-queue entries when replacing the empty default score and verifies that replacing a
    // heap-backed `CompiledScore` moves it onto the off-thread retire queue rather than dropping it on the audio thread.
    let (bridge, mut sink) = AudioBridge::pair(MixerConfig::default());
    let track = TrackId::new(1);

    let score_one = CompiledScore::from_score(&Score {
        tempo_map: vec![TempoPoint { beat_micros: 0, beats_per_minute: 120.0 }],
        tracks: vec![ScoreTrack {
            track,
            notes: vec![ScoreNote {
                start_beat_micros: 0,
                duration_beat_micros: 500_000,
                pitch_midi: 60,
                velocity: 0.8,
            }],
            pedals: Vec::new(),
        }],
    });
    assert!(score_one.has_heap_allocations());

    assert!(bridge.send(AudioCommand::CreateTrack { track, instrument: None }).is_ok());
    assert!(bridge.send(AudioCommand::SetScore { score: score_one }).is_ok());
    assert!(bridge.send(AudioCommand::SetTransport { command: TransportCommand::Play }).is_ok());

    let mut buffer = vec![0.0_f32; 256 * 2];
    sink.process_block(&mut buffer);
    assert_eq!(
        bridge.pending_retired_count(),
        0,
        "replacing initial zero-allocation default CompiledScore must not pollute retire queue"
    );

    // Swap in empty default score: audio thread must push heap-backed `score_one` onto the retire ring.
    assert!(bridge.send(AudioCommand::SetScore { score: CompiledScore::default() }).is_ok());
    sink.process_block(&mut buffer);
    assert_eq!(bridge.pending_retired_count(), 1, "displaced CompiledScore must await off-thread drain");

    // Producer thread drains and drops the retired `CompiledScore` safely off-thread.
    assert_eq!(bridge.drain_retired(), 1);
    assert_eq!(bridge.pending_retired_count(), 0);
}
