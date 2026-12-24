//! Real-time zero-allocation proof for [`AudioSink::process_block`] via a counting global allocator (ADR-0073 §2).

use aethereal_audio::{
    AudioBridge, AudioCommand, BusCompressor, ConvolverIr, EqBand, MasterBus, MixerConfig, PedalKind, SampleBank,
    ThreeBandEq, TrackId, TrackStrip, TransportCommand,
};
use aethereal_data::text;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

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
    // Catches any accidental `Vec` growth, `Arc` drop, or temporary heap allocation inside `AudioSink::process_block`
    // under polyphonic voice stealing, pedal transitions, track strip updates, master dynamics, partitioned FFT
    // convolution reverb, and live asset replacement.
    let config = MixerConfig { max_voices: 16, ..MixerConfig::default() };
    let (bridge, mut sink) = AudioBridge::pair(config);
    let track_a = TrackId::new(1);
    let track_b = TrackId::new(2);

    let ir_one = synthetic_ir(2_048, 5.0);
    let ir_two = synthetic_ir(2_048, 7.0);
    let bank_one = Arc::new(SampleBank {
        name: text!("concert-grand"),
        region_count: 88,
        velocity_layers: 8,
        memory_bytes: 2_097_152,
    });
    let bank_two = Arc::new(SampleBank {
        name: text!("felt-piano"),
        region_count: 88,
        velocity_layers: 4,
        memory_bytes: 1_048_576,
    });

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
