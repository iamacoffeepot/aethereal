# ADR-0073: Real-time audio, studio mixing, and multi-sample instruments

- **Status:** Accepted
- **Date:** 2026-12-23

## Context

Aethereal has host-fronted capabilities for rendering (`Renderer`, ADR-0021), windows (`Windows`, ADR-0024), files (`Files`, ADR-0032), networking (`aethereal-tcp`, ADR-0033; `aethereal-http`, ADR-0035), and persistence (`Journal`, ADR-0063), but no audio capability. Interactive applications — in particular music-composition, piano-study, and creative tools built in Bloomery — need studio-grade sound output, real-time polyphonic playback, mixing, and interactive scrubbing while preserving Aethereal's core invariants:

- **Audio hardware cannot run on the actor tick loop.** Display cycles run around 60 Hz (~16.6 ms) and actor turns may allocate, read blobs, or run WASM. Audio DAC callbacks run at 44.1 or 48 kHz in blocks of 64–512 sample frames (1.3–10.6 ms). Any heap allocation, mutex contention, disk read, or WASM call on the audio thread risks priority inversion and audible clicks or dropouts.
- **WASM guests must stay small, deterministic, and portable** (ADR-0001, ADR-0015). A guest actor cannot touch OS audio APIs (`CoreAudio`, `PipeWire`, `WASAPI`, `AudioWorklet`) and should not link DSP or decoder code into its `.wasm` module merely to send musical events.
- **Real acoustic instruments are large, multi-layered assets.** Toy synthesis (bare sine/FM oscillators) cannot sound like a miked studio piano. Acoustic realism requires velocity-layered multi-samples (soft felt *pp* through bright hammer *ff*), key-release and damper-pedal samples, sympathetic string resonance, stereo mic perspective, and a real acoustic room via convolution reverb. A single open studio grand library (such as the CC0 *Salamander Grand Piano*, 16 velocity layers with release noises) is 150–400 MB — far too large for actor state, mail payloads (ADR-0012), or `.bloom` project bundles.
- **Testing and offline export must be bit-deterministic without audio hardware.** CI runners and `Headless` tests have no sound card. The exact same DSP engine that feeds a live speaker must render deterministic stereo frames offline for automated verification (silence, peak/RMS bounds, zero NaNs, pedal release, reverb tail) and WAV stem export.
- **Musical study requires scrubbing, not just linear playback.** Hovering over a chord or dragging a playhead across a score to audition individual voicings and harmonic slices in isolation must be first-class transport operations, not awkward workarounds built from ad-hoc `NoteOn` timers.

This ADR defines `aethereal-audio`: its guest/host boundary, real-time safety invariants, deterministic mixing and convolution DSP engine, multi-sample instrument pipeline, transport/scrubbing primitives, and host integrations.

## Decision

### 1. One capability root (`Audio`) split into `#![no_std]` vocabulary and host DSP engine

Following ADR-0019 (`Resource`), ADR-0021 (`Renderer`), and ADR-0034 (`Service<S>`), a new crate `crates/aethereal-audio` owns the audio capability with two feature tiers:

- **Default / guest tier (`#![no_std]` + `alloc`, `#![forbid(unsafe_code)]`):** Pure `Plain` vocabulary types (ADR-0004), message kinds, typed handles (`TrackId`, `InstrumentId`, `ReverbId`, `ScoreId`), mixer strip parameters, transport/scrubbing commands, and telemetry snapshots. WASM guests depend on this tier alone with zero audio-driver or DSP bloat.
- **Host / DSP tier (`engine` feature):** The `Audio` root actor, the deterministic pure-Rust `MixerEngine`, lock-free ring bridge (`AudioBridge`), SFZ/SF2 multi-sample decoder and voice engine, partitioned FFT convolution reverb, and offline WAV renderer.

Nothing is added to `aethereal-actor` or `aethereal-substrate`: `Audio` plugs in via `Bootstrap<H>` (ADR-0029), boot-handed resources (`Given<AudioBridge>`, ADR-0010), and host services (`Service<dyn AudioAssetStore>`, ADR-0034).

### 2. Real-time boundary: lock-free command ring, telemetry snapshot, and off-thread `Arc` retirement

```text
  Guest / UI Actor
        │  Mail (NoteOn, Pedal, SetMixerStrip, ScrubSlice, SetTransport, LoadInstrument)
        ▼
  Audio Root Actor (engine thread)
        ├─── Heavy I/O & decode ──▶ Jobs (ADR-0018, ADR-0034: AudioAssetStore)
        │                           decodes SFZ/SF2/WAV/FLAC + FFT IR partitions off-thread
        │                           into immutable Arc<SampleBank> / Arc<ConvolverIr>
        │
        ├─── Lock-free SPSC Command Ring ──▶ Real-Time Audio Thread (cpal / AudioWorklet)
        │                                    MixerEngine::render_block(&mut [f32])
        │                                    ZERO alloc, ZERO locks, ZERO syscalls, ZERO Drop
        │
        ◀─── Lock-free Retire Ring ───────── Replaced Arc<SampleBank> / Arc<ConvolverIr>
        │    (Audio root drops retired Arcs safely off the audio thread)
        │
        ◀─── Lock-free Telemetry Slot ────── 60 Hz AudioTelemetry (playhead, peak/RMS, active notes)
```

- **Hard real-time invariants on the audio callback:**
  1. **Zero heap allocations** (`Vec`, `Box`, `String`, `Arc::new` are forbidden inside `MixerEngine::render_block`). All voice slots, delay lines, FFT scratch buffers, and event queues are preallocated at engine creation.
  2. **Zero blocking locks** (`Mutex`, `RwLock`, condvars are forbidden). Commands travel through a bounded lock-free single-producer/single-consumer ring buffer; telemetry publishes to a lock-free atomic/triple-buffered slot.
  3. **Zero `Drop` of large assets on the audio thread.** When an instrument bank or impulse response is replaced or unloaded, the audio thread moves the old `Arc` into a lock-free **retire ring** drained by the `Audio` root actor during its next turn or `Tick`. Dropping the last reference (and calling `free`) always happens off the audio thread.
  4. **De-clicked parameter smoothing.** Gain, pan, EQ, and send changes ramp linearly/exponentially over ~5–10 ms (`ramp_samples`) so live mixer adjustments and scrubbing never produce zipper noise or DC clicks.
  5. **NaN/denormal guard & safety ceiling.** Output passes through a soft true-peak limiter and finite-value clamp so malformed parameters or extreme polyphony can never blast speakers or propagate NaNs into reverb feedback lines.

### 3. Vocabulary and musical primitives (`aethereal-audio`)

All identifiers spell out units (`sample_rate_hertz`, `gain_decibels`, `cutoff_hertz`, `duration_beats`, `latency_millis`, `offset_frames`).

- **Tracks & Instruments:**
  - `CreateTrack { name: Str, instrument: Option<InstrumentId> } -> TrackCreated { track: TrackId }`
  - `RemoveTrack { track: TrackId }`
  - `LoadInstrument { asset: AssetKey } -> InstrumentLoaded { instrument: InstrumentId, summary: InstrumentSummary } | AudioRefused`
  - `UnloadInstrument { instrument: InstrumentId }`
  - `LoadReverbIr { asset: AssetKey } -> ReverbLoaded { reverb: ReverbId, duration_millis: u32 } | AudioRefused`
- **Live performance & sample-accurate scheduling:**
  - `NoteOn { track: TrackId, pitch_midi: u8, velocity: f32, offset_frames: u32 }`
  - `NoteOff { track: TrackId, pitch_midi: u8, release_velocity: f32, offset_frames: u32 }`
  - `Pedal { track: TrackId, kind: PedalKind, amount: f32, offset_frames: u32 }` where `PedalKind` is `Sustain | Sostenuto | Soft` (`amount` in `0.0..=1.0`, supporting half-pedaling).
  - `AllNotesOff { track: Option<TrackId> }`
- **First-class musical timeline & scrubbing:**
  - `LoadScore { score: Bytes }` (structured `Plain` score blob containing tempo map, tracks, timed note/pedal events, and section markers — ADR-0014 `Bytes`).
  - `SetTransport { state: TransportCommand }` (`Play`, `Pause`, `Stop`, `SeekBeat { beat_micros: u64 }`, `SetLoop { start_beat_micros: u64, end_beat_micros: u64, enabled: bool }`, `SetTempoScale { ratio: f32 }`).
  - `ScrubSlice { beat_micros: u64, mode: ScrubMode, solo_track: Option<TrackId> }`:
    - `ScrubMode::Crossed` — triggers notes whose onset is crossed since the last scrub position, with short natural release as the cursor moves past.
    - `ScrubMode::FreezeChord` — auditions every note sounding *at* `beat_micros` as a sustained harmonic slice (holding the chord until released or moved) so a user hovering a chord or beat can hear the exact harmony being inspected.
    - `ScrubMode::Release` — releases active scrub voices cleanly.
- **Studio mixer strip & master bus:**
  - `SetTrackStrip { track: TrackId, strip: TrackStrip }`
    - `gain_decibels: f32`, `pan_ratio: f32` (`-1.0..=1.0`), `stereo_width: f32`, `muted: bool`, `solo: bool`
    - `eq: ThreeBandEq` (low shelf `cutoff_hertz`/`gain_decibels`, mid peak `cutoff_hertz`/`gain_decibels`/`q_factor`, high shelf `cutoff_hertz`/`gain_decibels`)
    - `reverb_send_decibels: f32`
  - `SetMasterBus { bus: MasterBus }`
    - `gain_decibels: f32`, `reverb: Option<ReverbId>`, `reverb_return_decibels: f32`, `reverb_predelay_millis: f32`
    - `compressor: BusCompressor` (`threshold_decibels`, `ratio`, `attack_millis`, `release_millis`, `makeup_decibels`, `enabled`)
    - `limiter_ceiling_decibels: f32` (default `-1.0 dBTP`)
- **Telemetry & offline bounce:**
  - `SubscribeTelemetry` -> pushes `AudioTelemetry` at UI frame rate (~60 Hz, driven on `Tick`): `transport_playing: bool`, `playhead_beat_micros: u64`, `playhead_frames: u64`, `active_voices: u16`, `master_peak_decibels: [f32; 2]`, `master_rms_decibels: [f32; 2]`, `sounding_notes: Vec<SoundingNote>` (so virtual keyboards and score highlights stay synchronized with actual audio output).
  - `BounceWav { start_beat_micros: u64, end_beat_micros: u64, sample_rate_hertz: u32, tail_millis: u32 } -> BouncedWav { wav: Bytes, peak_decibels: f32, duration_millis: u64 } | AudioRefused` (runs as a `Job`, ADR-0018, using a cloned deterministic `MixerEngine` snapshot).
  - `BounceAudio { start_beat_micros: u64, end_beat_micros: u64, sample_rate_hertz: u32, tail_millis: u32, format: AudioExportFormat, tracks: Vec<TrackId> } -> BouncedAudio { bytes: Bytes, format: AudioExportFormat, peak_decibels: f32, duration_millis: u64 } | AudioRefused` (runs as a compute `Job`, ADR-0018, using a cloned deterministic `MixerEngine` snapshot): supports `AudioExportFormat::WavPcm16`, `AudioExportFormat::WavFloat32`, and pure-Rust constant-bitrate MPEG-1 Layer III `AudioExportFormat::Mp3 { bitrate: Mp3Bitrate }` (`Kilobits128 | Kilobits192 | Kilobits256 | Kilobits320`, backed by `audio2mp3-core` behind the `engine` feature only at `32_000`, `44_100`, or `48_000` hertz), and optional stem filtering via `tracks` (empty renders the full mix; non-empty renders only the listed tracks through their strips, SFZ banks, reverb send, and master bus).
  - A bounce plays the events playback does, those of one `CompiledScore`, in its one order: on the same beat a note's end goes before a pedal, and a pedal before a note's beginning, and a note of no length is not played. Two things are a bounce's own: a note still held at its last beat is let go there, for the tail to ring out, and a note shorter than a frame lasts one.

### 4. Studio piano engine: SFZ / SF2 multi-sample playback + partitioned convolution reverb

To achieve genuine studio-piano fidelity out of the box without requiring an external DAW:

- **Voice engine (`MixerEngine`):**
  - Preallocated polyphonic voice pool (default 128 voices, configurable up to 256) with oldest-quietest voice stealing and 5 ms micro-fade on steal so dense sustain-pedal passages never click.
  - Full piano pedal state machine: damper sustain (holding released notes and enabling pedal-down resonance), sostenuto (capturing only keys held when pressed), and una corda / soft pedal (attenuating brightness via low-pass filter and velocity offset).
  - High-quality Hermite/cubic (or windowed-sinc) resampling for pitch-shifted regions, per-voice ADSR + release-trigger playback (hammer/damper felt release samples on `NoteOff`), and subtle stereo key-position spread (low notes left -> high notes right).
- **Instrument formats:**
  - **SFZ (primary studio format):** Pure-Rust parser supporting the practical studio-piano opcode set (`<global>`, `<group>`, `<region>`, `sample`, `lokey`/`hikey`/`pitch_keycenter`, `lovel`/`hivel`, `amp_veltrack`, `trigger=release`, `lorand`/`hirand` round-robin, `ampeg_release`, `pan`, `tune`, `volume`, `group`/`off_by`, `locc64`/`hicc64` pedal-state layers) loading WAV and FLAC audio files into pre-decoded `Arc<[f32]>` stereo buffers.
  - **Built-in lightweight fallback:** A tiny embedded multi-harmonic physical/wavetable electric/acoustic fallback (~few KB, zero external files) used in CI tests and when no external library is installed yet, so apps always make clean sound immediately while prompting/allowing high-resolution SFZ packs.
  - **SF2 (optional Phase 2b):** Optional SoundFont 2 loader behind the same `SampleBank` representation if broad General-MIDI/SF2 compatibility is desired.
- **Partitioned FFT convolution reverb:**
  - Uniform or dual-stage partitioned overlap-add convolution over real studio/concert-hall stereo Impulse Response WAVs (decoded, resampled, truncated to the partition cap, normalized off the audio thread to unit stereo L2 energy `max(sqrt(sum(left^2)), sqrt(sum(right^2))) == 1.0` while preserving left/right stereo balance and leaving silent IRs zeroed, and pre-transformed into frequency-domain partitions in `LoadReverbIr`). Normalizing decoded WAV IRs to unit energy prevents peak-normalized real-world hall recordings from injecting +20–28 dB of unintended wet gain and calibrates quiet and full-scale IR assets to a consistent `0 dB` wet return, while direct `ConvolverIr::from_stereo_ir` preserves raw linear gain for exact impulse tests. Runs in O(N log N) per block with zero audio-thread allocations and gives multi-sampled pianos immediate acoustic realism.

### 5. Asset management and `.bloom` portability

- Large sample packs (e.g. Salamander Grand Piano SFZ, studio IRs) are **host-managed assets** discovered through `Service<dyn AudioAssetStore>` (ADR-0034) from a shared user asset directory (e.g. `<data_dir>/audio/instruments/` and `<data_dir>/audio/reverbs/`), keyed by stable `AssetKey` (`Str`, e.g. `"piano/salamander-grand"`).
- `.bloom` bundles reference instruments by `AssetKey` (plus an optional fallback descriptor) rather than embedding hundreds of megabytes of PCM. When an instrument asset is not yet installed locally, `LoadInstrument` returns a structured refusal (`AudioRefused::AssetMissing { asset }`) so the app can fall back cleanly or guide installation.

### 6. Host backends

- **Headless (`aethereal-chassis-headless`):** Runs `MixerEngine` on demand (no hardware audio thread) for deterministic CI testing and offline `BounceWav`.
- **Native desktop (`aethereal-chassis-desktop`):** Opens a managed `cpal` output stream (CoreAudio on macOS, PipeWire/ALSA on Linux, WASAPI on Windows) targeting the selected output device (`SystemDefault` or a named device, falling back to `SystemDefault` if a chosen device disappears), reconfiguring `AudioSink` sample rate off the real-time thread when hardware rate changes, automatically recovering on OS route-change / stream-invalidation errors with bounded backoff, coalescing and rate-limiting transient `Xrun` underrun/overrun error logs, applying lock-free `MasterOutputControl` gain/mute inside `AudioSink`, and exposing `Service<dyn AudioOutputHost>` directly behind the `Audio` root actor (`SubscribeAudioOutput`, `UnsubscribeAudioOutput`, `AudioOutputCommand`, and reactive `AudioSettingsSnapshot` pushes over a boot-handed `Source<AudioSettingsSnapshot>`, falling back cleanly to `AudioSettingsSnapshot::default()` on hosts without `Service<dyn AudioOutputHost>`) so UI actors address `path::<Audio>(())` directly with zero intermediate host bridge actor.
- **Browser (`aethereal-chassis-browser`):** Compiles the exact same `MixerEngine` into the single browser-host `wasm32` module and streams zero-copy transferable planar stereo `Float32Array` chunks from a deterministic `WorkletFeeder` into a preallocated, zero-allocation `AudioWorkletProcessor` ring buffer over `MessagePort` (requiring no COOP/COEP headers or second WASM module, while keeping a clean seam for a dedicated worklet-side WASM/`SharedArrayBuffer` mode later).

### 7. Delivery phases

1. **Phase 1 (`aethereal-audio` core + mixer + offline bounce):** Crate scaffolding, `#![no_std]` vocabulary, `Audio` root actor, lock-free `AudioBridge`, deterministic `MixerEngine` (128-voice pool, pedal state machine, 3-band EQ, partitioned convolution reverb, bus compressor, true-peak limiter), built-in fallback tone, and deterministic headless tests + WAV export.
2. **Phase 2 (SFZ multi-sample studio piano engine):** Pure-Rust SFZ parser + WAV/FLAC loader `Job`, velocity layers, release triggers, pedal-state layers, stereo spread, and `AudioAssetStore` service on `Headless`/`Desktop` tested with a real multi-sample fixture.
3. **Phase 3 (Live transport, scrubbing & `Desktop`/`Browser` hosts):** `ScoreTimeline`, `ScrubSlice` (`Crossed` & `FreezeChord`), 60 Hz `AudioTelemetry`, `cpal` output backend in `aethereal-chassis-desktop`, and `AudioWorklet` backend in `aethereal-chassis-browser`.
4. **Phase 4 (Pro escape hatches — separate follow-on ADR if needed):** Physical MIDI I/O (`midir`) and native CLAP plugin hosting behind the same `Instrument` backend trait.

## Consequences

- **Positive:**
  - Guests and Bloomery apps gain studio-grade polyphonic piano playback, real convolution reverb, mixing, and interactive harmonic scrubbing with zero hardware or DSP dependencies in guest WASM.
  - Zero changes to `aethereal-actor` or `aethereal-substrate`; follows ADR-0019, ADR-0021, ADR-0029, and ADR-0034 verbatim.
  - Every DSP stage, pedal rule, voice-stealing policy, and scrubbing transition is unit-tested bit-deterministically in CI without audio hardware.
  - Clean path to both native desktop (`cpal` on macOS/Linux/Windows) and browser (`AudioWorklet`) from one pure-Rust `MixerEngine`.
- **Negative / Costs:**
  - Introduces new native-host dependencies in later phases (`cpal` in `aethereal-chassis-desktop`; `rustfft` + `hound`/`claxon` or `symphonia` in `aethereal-audio`'s `engine` feature — all subject to `cargo deny` license/advisory audit).
  - Users wanting the full 16-velocity-layer studio grand must download/place an SFZ pack into the host's instrument directory (mitigated by the built-in fallback instrument and clear `AssetMissing` UX).
  - Running Bloomery on a remote headless Linux host without local speakers requires either running locally on desktop or driving audio through the browser `AudioWorklet` host.
- **Follow-on work:**
  - Implement Phases 1–3 as focused PRs.
  - Build the Bloomery music-composition & harmony-inspector project on top of `aethereal-audio` once Phase 1–3 land.
  - Potentially separate Bloomery-specific ADRs from core engine ADRs in a future ADR-renumbering pass.

## Alternatives considered

- **Running audio synthesis directly inside a guest actor on `Tick`:** Rejected — 60 Hz actor ticks cannot meet 2–5 ms DAC deadlines without glitches, and compiling DSP + sample decoders into every guest blows past WASM size budgets.
- **Pure synthesis (FM / additive / waveguide) instead of multi-sampled SFZ:** Rejected as the primary piano engine — physical modeling of acoustic grands at studio quality (Pianoteq-class) is a multi-year research project, whereas SFZ multi-sampling + convolution reverb reaches authentic miked-grand fidelity immediately with open CC0 libraries.
- **Hosting VST3 plugins first:** Rejected — VST3 carries Steinberg SDK licensing friction and heavy C++ ABI complexity; native SFZ + convolution reverb works everywhere (including WASM/browser) with zero third-party installs, and open-source CLAP is a cleaner Phase 4 pro escape hatch.
- **Embedding full sample libraries in `.bloom` bundles or `Engine` blobs:** Rejected — 200+ MB PCM libraries would bloat bundles, journal snapshots, and blob storage; host-managed `AudioAssetStore` handles keep scores and `.bloom` files kilobytes in size.
