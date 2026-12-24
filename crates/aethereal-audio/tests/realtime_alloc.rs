//! Real-time zero-allocation proof for [`AudioSink::process_block`] via a counting global allocator (ADR-0073 §2).

use aethereal_audio::{
    AudioBridge, AudioCommand, BusCompressor, ConvolverIr, EqBand, MasterBus, MixerConfig, PedalKind, SampleBank,
    SampleLoadError, ThreeBandEq, TrackId, TrackStrip, TransportCommand, encode_wav_pcm16,
};
use aethereal_data::{Str, text};
use std::alloc::{GlobalAlloc, Layout, System};
use std::f32::consts::TAU;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Serializes integration tests in this binary so process-wide `CountingAllocator` counters do not race under
/// multi-threaded `libtest` execution outside actor mail serialization.
static ALLOC_TEST_LOCK: Mutex<()> = Mutex::new(());

/// Arms heap counting strictly around `AudioSink::process_block`. Atomics are required because the process-wide
/// `#[global_allocator]` sits outside actor mail serialization.
static ARMED: AtomicBool = AtomicBool::new(false);

/// Heap allocations observed while [`ARMED`] is true.
static ALLOC_COUNT: AtomicU64 = AtomicU64::new(0);

/// Heap deallocations observed while [`ARMED`] is true.
static DEALLOC_COUNT: AtomicU64 = AtomicU64::new(0);

/// Process allocator delegating to [`System`] while counting allocations and deallocations when armed.
struct CountingAllocator;

// SAFETY: Every allocation call delegates unchanged to `std::alloc::System`; atomic counter increments perform no heap
// allocation and preserve the layout/pointer invariants required by `GlobalAlloc`.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if ARMED.load(Ordering::Relaxed) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        // SAFETY: Caller upholds the `GlobalAlloc::alloc` contract; forwarded directly to `System`.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if ARMED.load(Ordering::Relaxed) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        // SAFETY: Caller upholds the `GlobalAlloc::alloc_zeroed` contract; forwarded directly to `System`.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if ARMED.load(Ordering::Relaxed) {
            DEALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        // SAFETY: Caller upholds the `GlobalAlloc::dealloc` contract; forwarded directly to `System`.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if ARMED.load(Ordering::Relaxed) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            DEALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        // SAFETY: Caller upholds the `GlobalAlloc::realloc` contract; forwarded directly to `System`.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

#[allow(clippy::cast_precision_loss)]
fn synthetic_ir(frames: usize, decay: f32) -> Arc<ConvolverIr> {
    let left: Vec<f32> = (0..frames)
        .map(|index| (-decay * index as f32 / frames as f32).exp() * (0.13 * index as f32).sin() * 0.35)
        .collect();
    let right: Vec<f32> = (0..frames)
        .map(|index| (-decay * index as f32 / frames as f32).exp() * (0.19 * index as f32).cos() * 0.35)
        .collect();

    Arc::new(ConvolverIr::from_stereo_ir(&left, &right, 48_000, 128).expect("synthetic stereo IR partitions cleanly"))
}

fn configure_initial_mix(
    bridge: &AudioBridge,
    track_a: TrackId,
    track_b: TrackId,
    ir: Arc<ConvolverIr>,
    bank: Arc<SampleBank>,
) {
    assert!(bridge.send(AudioCommand::CreateTrack { track: track_a, instrument: None }).is_ok());
    assert!(bridge.send(AudioCommand::CreateTrack { track: track_b, instrument: None }).is_ok());
    assert!(bridge.send(AudioCommand::SetReverbIr { ir: Some(ir) }).is_ok());
    assert!(bridge.send(AudioCommand::SetTrackSampleBank { track: track_a, bank: Some(bank) }).is_ok());
    assert!(bridge.send(AudioCommand::SetTransport { command: TransportCommand::Play }).is_ok());
    assert!(
        bridge
            .send(AudioCommand::SetMasterBus {
                bus: MasterBus {
                    reverb_return_decibels: 0.0,
                    reverb_predelay_millis: 8.0,
                    compressor: BusCompressor {
                        threshold_decibels: -16.0,
                        ratio: 4.0,
                        attack_millis: 5.0,
                        release_millis: 80.0,
                        makeup_decibels: 1.0,
                        enabled: true,
                    },
                    ..MasterBus::default()
                },
            })
            .is_ok()
    );
    assert!(
        bridge
            .send(AudioCommand::SetTrackStrip {
                track: track_a,
                strip: TrackStrip {
                    reverb_send_decibels: -2.0,
                    pan_ratio: -0.25,
                    stereo_width: 1.2,
                    eq: ThreeBandEq {
                        low_shelf: EqBand { cutoff_hertz: 120.0, gain_decibels: 2.0, q_factor: 0.707 },
                        mid_peak: EqBand { cutoff_hertz: 1_200.0, gain_decibels: -1.5, q_factor: 1.2 },
                        high_shelf: EqBand { cutoff_hertz: 6_500.0, gain_decibels: 1.5, q_factor: 0.707 },
                        enabled: true,
                    },
                    ..TrackStrip::default()
                },
            })
            .is_ok()
    );
}

fn enqueue_block_activity(
    bridge: &AudioBridge,
    block_index: u32,
    track_a: TrackId,
    track_b: TrackId,
    swapped_ir: &mut Option<Arc<ConvolverIr>>,
    swapped_bank: &mut Option<Arc<SampleBank>>,
) {
    match block_index {
        0 => {
            // Trigger 24 notes against max_voices = 16 to force voice stealing inside `process_block`.
            for note_offset in 0..24_u8 {
                let target = if note_offset % 2 == 0 {
                    track_a
                } else {
                    track_b
                };
                assert!(
                    bridge
                        .send(AudioCommand::NoteOn {
                            track: target,
                            pitch_midi: 48 + note_offset,
                            velocity: 0.85,
                            offset_frames: u32::from(note_offset) * 4,
                        })
                        .is_ok()
                );
            }
            assert!(
                bridge
                    .send(AudioCommand::Pedal {
                        track: track_a,
                        kind: PedalKind::Sustain,
                        amount: 0.75,
                        offset_frames: 16,
                    })
                    .is_ok()
            );
            assert!(
                bridge
                    .send(AudioCommand::Pedal { track: track_a, kind: PedalKind::Soft, amount: 0.5, offset_frames: 32 })
                    .is_ok()
            );
        }
        8 => {
            // Swap reverb IR and sample bank mid-render so displaced Arcs go to the retire ring without dropping.
            assert!(bridge.send(AudioCommand::SetReverbIr { ir: swapped_ir.take() }).is_ok());
            assert!(
                bridge.send(AudioCommand::SetTrackSampleBank { track: track_a, bank: swapped_bank.take() }).is_ok()
            );
            assert!(
                bridge
                    .send(AudioCommand::SetTrackStrip {
                        track: track_a,
                        strip: TrackStrip { pan_ratio: 0.65, reverb_send_decibels: 0.0, ..TrackStrip::default() },
                    })
                    .is_ok()
            );
        }
        16 => {
            assert!(
                bridge
                    .send(AudioCommand::Pedal {
                        track: track_a,
                        kind: PedalKind::Sostenuto,
                        amount: 1.0,
                        offset_frames: 0,
                    })
                    .is_ok()
            );
            assert!(
                bridge
                    .send(AudioCommand::Pedal {
                        track: track_a,
                        kind: PedalKind::Sustain,
                        amount: 0.0,
                        offset_frames: 16,
                    })
                    .is_ok()
            );
            for note_offset in 0..12_u8 {
                assert!(
                    bridge
                        .send(AudioCommand::NoteOff {
                            track: track_a,
                            pitch_midi: 48 + note_offset * 2,
                            offset_frames: 32,
                        })
                        .is_ok()
                );
            }
        }
        24 => {
            assert!(bridge.send(AudioCommand::AllNotesOff { track: None }).is_ok());
        }
        _ => {}
    }
}

#[test]
fn process_block_performs_zero_heap_allocations_or_deallocations() {
    let _guard = ALLOC_TEST_LOCK.lock().expect("allocator test lock not poisoned");
    // Catches any accidental `Vec` growth, `Arc` drop, or temporary heap allocation inside `AudioSink::process_block`
    // under polyphonic voice stealing, pedal transitions, track strip updates, master dynamics, partitioned FFT
    // convolution reverb, and live asset replacement.
    let config = MixerConfig { max_voices: 16, ..MixerConfig::default() };
    let (bridge, mut sink) = AudioBridge::pair(config);
    let track_a = TrackId::new(1);
    let track_b = TrackId::new(2);

    let ir_one = synthetic_ir(2_048, 5.0);
    let ir_two = synthetic_ir(2_048, 7.0);
    let bank_one = Arc::new(SampleBank::empty_placeholder(text!("concert-grand"), 48_000, 8, 2_097_152));
    let bank_two = Arc::new(SampleBank::empty_placeholder(text!("felt-piano"), 48_000, 4, 1_048_576));

    configure_initial_mix(&bridge, track_a, track_b, ir_one, bank_one);

    let mut buffer = vec![0.0_f32; 256 * 2];
    sink.process_block(&mut buffer);

    let mut peak = 0.0_f32;
    let mut swapped_ir = Some(ir_two);
    let mut swapped_bank = Some(bank_two);

    for block_index in 0..32_u32 {
        enqueue_block_activity(&bridge, block_index, track_a, track_b, &mut swapped_ir, &mut swapped_bank);

        // Arm the global allocator strictly around the real-time audio callback.
        ALLOC_COUNT.store(0, Ordering::SeqCst);
        DEALLOC_COUNT.store(0, Ordering::SeqCst);
        ARMED.store(true, Ordering::SeqCst);

        sink.process_block(&mut buffer);

        ARMED.store(false, Ordering::SeqCst);
        let allocs = ALLOC_COUNT.load(Ordering::SeqCst);
        let deallocs = DEALLOC_COUNT.load(Ordering::SeqCst);

        assert_eq!(allocs, 0, "AudioSink::process_block performed {allocs} heap allocations on block {block_index}");
        assert_eq!(
            deallocs, 0,
            "AudioSink::process_block performed {deallocs} heap deallocations on block {block_index}"
        );

        for &sample in &buffer {
            assert!(sample.is_finite(), "non-finite sample on block {block_index}: {sample}");
            peak = peak.max(sample.abs());
        }
    }

    assert!(peak > 0.05, "audio engine must render audible signal during zero-alloc test (peak={peak})");
    assert_eq!(bridge.drain_retired(), 2, "swapped ConvolverIr and SampleBank must retire off the audio thread");
}

#[allow(clippy::cast_precision_loss)]
fn synthetic_sine_wav(frequency_hertz: f32, frames: usize) -> Vec<u8> {
    let mut interleaved = Vec::with_capacity(frames * 2);
    for frame in 0..frames {
        let sample = (TAU * frequency_hertz * frame as f32 / 48_000.0).sin() * 0.45;
        interleaved.push(sample);
        interleaved.push(sample);
    }

    encode_wav_pcm16(&interleaved, 48_000)
}

fn synthetic_sfz_bank(name: Str, attack_hertz: f32, release_hertz: f32) -> Arc<SampleBank> {
    let attack_wav = synthetic_sine_wav(attack_hertz, 2_048);
    let release_wav = synthetic_sine_wav(release_hertz, 512);
    let sfz = "\
        <region> lokey=0 hikey=127 pitch_keycenter=60 ampeg_release=0.010 sample=attack.wav\n\
        <region> lokey=0 hikey=127 trigger=release ampeg_release=0.010 sample=release.wav\n\
    ";
    let bank = SampleBank::from_sfz(name, sfz, 48_000, |path| match path {
        "attack.wav" => Ok(attack_wav.clone()),
        "release.wav" => Ok(release_wav.clone()),
        other => Err(SampleLoadError::AssetRead { path: Str::copy_str(other), reason: text!("missing") }),
    })
    .expect("synthetic SFZ bank loads cleanly");

    Arc::new(bank)
}

#[test]
fn process_block_sfz_multisample_zero_alloc_and_off_thread_retirement() {
    let _guard = ALLOC_TEST_LOCK.lock().expect("allocator test lock not poisoned");
    // Catches audio-thread heap allocation or `Arc<SampleBank>` drops during multi-sample voice playback, voice
    // stealing past `max_voices`, `trigger=release` spawning, and live mid-note `SetTrackSampleBank` replacement.
    let config = MixerConfig { max_voices: 16, ..MixerConfig::default() };
    let (bridge, mut sink) = AudioBridge::pair(config);
    let track = TrackId::new(1);

    let bank_one = synthetic_sfz_bank(text!("grand-one"), 440.0, 2_200.0);
    let bank_two = synthetic_sfz_bank(text!("grand-two"), 554.37, 2_600.0);
    let weak_one = Arc::downgrade(&bank_one);

    assert!(bridge.send(AudioCommand::CreateTrack { track, instrument: None }).is_ok());
    assert!(bridge.send(AudioCommand::SetTrackSampleBank { track, bank: Some(bank_one) }).is_ok());

    let mut buffer = vec![0.0_f32; 256 * 2];
    sink.process_block(&mut buffer);

    let mut swapped_bank = Some(bank_two);
    let mut peak = 0.0_f32;

    for block_index in 0..24_u32 {
        match block_index {
            0 => {
                // Trigger 24 notes into a 16-voice pool to force 8 immediate voice steals on bank_one.
                for note_offset in 0..24_u8 {
                    assert!(
                        bridge
                            .send(AudioCommand::NoteOn {
                                track,
                                pitch_midi: 48 + note_offset,
                                velocity: 0.85,
                                offset_frames: u32::from(note_offset) * 4,
                            })
                            .is_ok()
                    );
                }
            }
            2 => {
                // Release 12 notes to spawn `trigger=release` voices and force additional voice stealing.
                for note_offset in 0..12_u8 {
                    assert!(
                        bridge
                            .send(AudioCommand::NoteOff {
                                track,
                                pitch_midi: 48 + note_offset,
                                offset_frames: u32::from(note_offset) * 4,
                            })
                            .is_ok()
                    );
                }
            }
            4 => {
                // Swap `SampleBank` mid-note while voices from `bank_one` remain active, then trigger new notes.
                assert!(bridge.send(AudioCommand::SetTrackSampleBank { track, bank: swapped_bank.take() }).is_ok());
                for note_offset in 0..4_u8 {
                    assert!(
                        bridge
                            .send(AudioCommand::NoteOn {
                                track,
                                pitch_midi: 72 + note_offset,
                                velocity: 0.8,
                                offset_frames: 16 + u32::from(note_offset) * 8,
                            })
                            .is_ok()
                    );
                }
            }
            6 => {
                assert!(bridge.send(AudioCommand::AllNotesOff { track: Some(track) }).is_ok());
            }
            _ => {}
        }

        ALLOC_COUNT.store(0, Ordering::SeqCst);
        DEALLOC_COUNT.store(0, Ordering::SeqCst);
        ARMED.store(true, Ordering::SeqCst);

        sink.process_block(&mut buffer);

        ARMED.store(false, Ordering::SeqCst);
        let allocs = ALLOC_COUNT.load(Ordering::SeqCst);
        let deallocs = DEALLOC_COUNT.load(Ordering::SeqCst);

        assert_eq!(allocs, 0, "SFZ process_block performed {allocs} heap allocations on block {block_index}");
        assert_eq!(deallocs, 0, "SFZ process_block performed {deallocs} heap deallocations on block {block_index}");

        for &sample in &buffer {
            assert!(sample.is_finite(), "non-finite SFZ sample on block {block_index}: {sample}");
            peak = peak.max(sample.abs());
        }
    }

    assert!(peak > 0.05, "SFZ playback must produce audible signal (peak={peak})");
    assert_eq!(sink.engine().active_voices(), 0, "all SFZ voices should finish cleanly before retirement assertion");
    assert!(
        weak_one.strong_count() > 0,
        "replaced Arc<SampleBank> must remain alive in the retire queue until off-thread drain"
    );

    let retired = bridge.drain_retired();
    assert!(retired > 1, "track bank and finished/stolen voice references must retire off-thread (got {retired})");
    assert_eq!(weak_one.strong_count(), 0, "off-thread drain_retired must drop the displaced Arc<SampleBank>");
}
