//! Lock-free real-time bridge between the [`Audio`](crate::Audio) root actor and [`MixerEngine`] (ADR-0073 §2).
//!
//! Commands flow actor -> audio through a bounded lock-free `ArrayQueue`. Replaced `Arc<ConvolverIr>`,
//! `Arc<SampleBank>`, and [`CompiledScore`] assets flow audio -> actor through a bounded lock-free retire
//! `ArrayQueue` so the real-time callback never drops large assets. Telemetry snapshots publish audio -> actor through
//! a bounded lock-free slot.

use crate::engine::mixer_engine::{MixerConfig, MixerEngine, RetiredAsset, TelemetrySnapshot};
use crate::engine::reverb::ConvolverIr;
use crate::engine::sfz::SampleBank;
use crate::engine::timeline::CompiledScore;
use crate::ids::{InstrumentId, TrackId};
use crate::mail::{AudioTelemetry, PedalKind};
use crate::mixer::{MasterBus, TrackStrip};
use crate::score::TransportCommand;
use aethereal_actor::Resource;
use alloc::sync::Arc;
use crossbeam_queue::ArrayQueue;

/// Capacity of the actor -> audio lock-free command ring.
const COMMAND_RING_CAPACITY: usize = 2_048;

/// Capacity of the audio -> actor lock-free asset retirement ring.
const RETIRE_RING_CAPACITY: usize = 1_024;

/// Capacity of the audio -> actor lock-free telemetry snapshot queue.
const TELEMETRY_SLOT_CAPACITY: usize = 4;

/// Real-time command sent from [`AudioBridge`] to [`AudioSink`].
#[derive(Debug)]
pub enum AudioCommand {
    /// Activates a mixer track slot.
    CreateTrack {
        /// New track handle.
        track: TrackId,
        /// Optional assigned instrument.
        instrument: Option<InstrumentId>,
    },
    /// Removes a mixer track and silences its voices.
    RemoveTrack {
        /// Track handle to remove.
        track: TrackId,
    },
    /// Installs or clears a multi-sample instrument bank on `track`.
    SetTrackSampleBank {
        /// Target track handle.
        track: TrackId,
        /// Immutable bank to install, or `None` for built-in fallback piano.
        bank: Option<Arc<SampleBank>>,
    },
    /// Triggers a note with sample-accurate block offset.
    NoteOn {
        /// Target track.
        track: TrackId,
        /// MIDI pitch (`0..=127`).
        pitch_midi: u8,
        /// Velocity in `0.0..=1.0`.
        velocity: f32,
        /// Sample-accurate offset in frames.
        offset_frames: u32,
    },
    /// Releases a note with sample-accurate block offset.
    NoteOff {
        /// Target track.
        track: TrackId,
        /// MIDI pitch (`0..=127`).
        pitch_midi: u8,
        /// Sample-accurate offset in frames.
        offset_frames: u32,
    },
    /// Updates a piano pedal on a track.
    Pedal {
        /// Target track.
        track: TrackId,
        /// Which pedal changed.
        kind: PedalKind,
        /// Continuous depth in `0.0..=1.0`.
        amount: f32,
        /// Sample-accurate offset in frames.
        offset_frames: u32,
    },
    /// Releases all active notes on one track or all tracks.
    AllNotesOff {
        /// Track filter, or `None` for all tracks.
        track: Option<TrackId>,
    },
    /// Updates a track's channel strip parameters.
    SetTrackStrip {
        /// Target track.
        track: TrackId,
        /// New strip settings.
        strip: TrackStrip,
    },
    /// Updates the master bus parameters.
    SetMasterBus {
        /// New master bus settings.
        bus: MasterBus,
    },
    /// Installs or clears the active master convolution reverb impulse response.
    SetReverbIr {
        /// Pre-partitioned impulse response, or `None` to disable convolution.
        ir: Option<Arc<ConvolverIr>>,
    },
    /// Installs or clears the compiled musical score for live transport playback.
    SetScore {
        /// Compiled score moved into [`MixerEngine`] by value ([`CompiledScore::default`] clears live score playback).
        score: CompiledScore,
    },
    /// Updates transport state.
    SetTransport {
        /// Transport command.
        command: TransportCommand,
    },
}

/// Shared lock-free queues crossing the engine-thread / audio-callback boundary.
///
/// The real-time DAC callback (or browser `AudioWorklet`) executes asynchronously from actor turns, so one-mail-at-a-time
/// actor serialization cannot guard this boundary; bounded lock-free `ArrayQueue` rings keep the audio callback
/// wait-free and allocation-free (ADR-0073 §2).
struct SharedChannels {
    commands: ArrayQueue<AudioCommand>,
    retired: ArrayQueue<RetiredAsset>,
    telemetry: ArrayQueue<TelemetrySnapshot>,
}

/// Producer end of the real-time audio bridge, held as a [`Resource`] by [`Audio`](crate::Audio).
pub struct AudioBridge {
    sample_rate_hertz: u32,
    channels: Arc<SharedChannels>,
    latest_telemetry: TelemetrySnapshot,
}

/// Consumer end of the real-time audio bridge, driven by a native DAC callback, browser `AudioWorklet`, or headless
/// test harness.
pub struct AudioSink {
    engine: MixerEngine,
    channels: Arc<SharedChannels>,
}

impl Resource for AudioBridge {}

impl AudioBridge {
    /// Creates a paired `(AudioBridge, AudioSink)` sharing bounded lock-free command, retire, and telemetry queues.
    #[must_use]
    pub fn pair(config: MixerConfig) -> (Self, AudioSink) {
        let engine = MixerEngine::new(config);
        let sample_rate_hertz = engine.sample_rate_hertz();
        let channels = Arc::new(SharedChannels {
            commands: ArrayQueue::new(COMMAND_RING_CAPACITY),
            retired: ArrayQueue::new(RETIRE_RING_CAPACITY),
            telemetry: ArrayQueue::new(TELEMETRY_SLOT_CAPACITY),
        });

        let bridge =
            Self { sample_rate_hertz, channels: Arc::clone(&channels), latest_telemetry: TelemetrySnapshot::default() };
        let sink = AudioSink { engine, channels };

        (bridge, sink)
    }

    /// Output sample rate in hertz of the paired [`MixerEngine`].
    #[must_use]
    pub const fn sample_rate_hertz(&self) -> u32 {
        self.sample_rate_hertz
    }

    /// Pushes one real-time command into the bounded lock-free ring without blocking.
    ///
    /// Returns `Err(command)` if the ring is full.
    pub fn send(&self, command: AudioCommand) -> Result<(), AudioCommand> {
        self.channels.commands.push(command)
    }

    /// Drains and drops all retired `Arc` assets pushed by the audio thread, returning how many were dropped.
    #[must_use]
    pub fn drain_retired(&self) -> usize {
        let mut dropped = 0_usize;
        while let Some(asset) = self.channels.retired.pop() {
            drop(asset);
            dropped += 1;
        }

        dropped
    }

    /// Returns the number of retired assets currently queued awaiting off-thread drop.
    #[must_use]
    pub fn pending_retired_count(&self) -> usize {
        self.channels.retired.len()
    }

    /// Drains the lock-free telemetry slot and returns the latest wire [`AudioTelemetry`] snapshot.
    #[must_use]
    pub fn latest_telemetry(&mut self) -> AudioTelemetry {
        while let Some(snapshot) = self.channels.telemetry.pop() {
            self.latest_telemetry = snapshot;
        }

        self.latest_telemetry.as_wire()
    }
}

impl AudioSink {
    /// Read-only access to the underlying [`MixerEngine`] for deterministic headless inspection.
    #[must_use]
    pub const fn engine(&self) -> &MixerEngine {
        &self.engine
    }

    /// Mutable access to the underlying [`MixerEngine`].
    pub const fn engine_mut(&mut self) -> &mut MixerEngine {
        &mut self.engine
    }

    /// Drains all queued commands, renders one stereo interleaved block with zero allocations or `Arc` drops,
    /// retires displaced or finished voice sample banks off-thread, and publishes the updated telemetry snapshot.
    pub fn process_block(&mut self, interleaved_stereo: &mut [f32]) {
        self.drain_commands();
        self.engine.render_block(interleaved_stereo);
        self.drain_engine_retired();
        let snap = self.engine.telemetry();
        self.publish_telemetry(&snap);
    }

    fn drain_engine_retired(&mut self) {
        let retired_queue = &self.channels.retired;
        let mut retire = |asset: RetiredAsset| {
            // Bounded lock-free retirement: if the ring is saturated, leave drop as last resort rather than blocking.
            let _ = retired_queue.push(asset);
        };
        self.engine.drain_retired(&mut retire);
    }

    fn drain_commands(&mut self) {
        let retired_queue = &self.channels.retired;
        let mut retire = |asset: RetiredAsset| {
            // Bounded lock-free retirement: if the ring is saturated, leave drop as last resort rather than blocking.
            let _ = retired_queue.push(asset);
        };

        while let Some(command) = self.channels.commands.pop() {
            match command {
                AudioCommand::CreateTrack { track, instrument } => {
                    let _ = self.engine.create_track(track, instrument);
                }
                AudioCommand::RemoveTrack { track } => self.engine.remove_track(track, &mut retire),
                AudioCommand::SetTrackSampleBank { track, bank } => {
                    self.engine.set_track_sample_bank(track, bank, &mut retire);
                }
                AudioCommand::NoteOn { track, pitch_midi, velocity, offset_frames } => {
                    self.engine.note_on(track, pitch_midi, velocity, offset_frames);
                }
                AudioCommand::NoteOff { track, pitch_midi, offset_frames } => {
                    self.engine.note_off(track, pitch_midi, offset_frames);
                }
                AudioCommand::Pedal { track, kind, amount, offset_frames } => {
                    self.engine.pedal(track, kind, amount, offset_frames);
                }
                AudioCommand::AllNotesOff { track } => self.engine.all_notes_off(track),
                AudioCommand::SetTrackStrip { track, strip } => self.engine.set_track_strip(track, strip),
                AudioCommand::SetMasterBus { bus } => self.engine.set_master_bus(bus),
                AudioCommand::SetReverbIr { ir } => self.engine.set_reverb_ir(ir, &mut retire),
                AudioCommand::SetScore { score } => self.engine.set_score(score, &mut retire),
                AudioCommand::SetTransport { command } => self.engine.set_transport(command),
            }
        }
    }

    fn publish_telemetry(&self, snapshot: &TelemetrySnapshot) {
        if self.channels.telemetry.push(*snapshot).is_err() {
            let _ = self.channels.telemetry.pop();
            let _ = self.channels.telemetry.push(*snapshot);
        }
    }
}
