//! Lock-free `AudioBridge` / `AudioSink` verification: commands, telemetry, and off-thread `Arc` retirement
//! (ADR-0073 §2).

use crate::engine::bridge::{AudioBridge, AudioCommand};
use crate::engine::mixer_engine::MixerConfig;
use crate::engine::reverb::ConvolverIr;
use crate::engine::synth::SampleBank;
use crate::ids::TrackId;
use aethereal_data::text;
use alloc::sync::Arc;
use alloc::vec;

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

    let bank_one = Arc::new(SampleBank {
        name: text!("test-grand"),
        region_count: 88,
        velocity_layers: 8,
        memory_bytes: 1_048_576,
    });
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
