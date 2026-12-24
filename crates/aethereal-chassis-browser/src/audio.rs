//! Web Audio `AudioWorklet` backend for `aethereal-audio` (ADR-0073 §6).
//!
//! [`WorkletFeeder`] runs identically on native and `wasm32` hosts so ring-fill pacing, chunk sizing, and stereo
//! de-interleaving are 100% unit-testable without a browser. On `wasm32`, [`BrowserAudio`] lazily creates an
//! `AudioContext`, loads [`AUDIO_WORKLET_PROCESSOR_JS`] from a revoked `Blob` URL, unlocks browser autoplay policy on
//! pointer/keyboard gestures, and streams zero-copy transferable planar stereo `Float32Array` chunks into the
//! preallocated, zero-allocation `AudioWorkletProcessor` ring buffer on each animation frame.

use aethereal_audio::{AudioSink, DEFAULT_MAX_BLOCK_FRAMES};
#[cfg(target_arch = "wasm32")]
use core::cell::RefCell;
#[cfg(target_arch = "wasm32")]
use core::mem;
#[cfg(target_arch = "wasm32")]
use js_sys::{Array, Float32Array, Reflect};
#[cfg(target_arch = "wasm32")]
use std::rc::{Rc, Weak};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::closure::Closure;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::{JsCast, JsValue};
#[cfg(target_arch = "wasm32")]
use web_sys::{
    AudioContext, AudioContextOptions, AudioContextState, AudioWorkletNode, AudioWorkletNodeOptions, Blob,
    BlobPropertyBag, MessageEvent, MessagePort, Url, console,
};

/// Registered processor name inside [`AUDIO_WORKLET_PROCESSOR_JS`].
pub const AUDIO_WORKLET_PROCESSOR_NAME: &str = "aethereal-audio-processor";

/// Number of sample frames processed per Web Audio `AudioWorkletProcessor.process` render quantum.
pub const WORKLET_QUANTUM_FRAMES: usize = 128;

/// Default target ring fill in sample frames (~21.3 ms at 48 kHz — smooth across 60 Hz animation frames).
pub const DEFAULT_TARGET_BUFFER_FRAMES: usize = 1_024;

/// Capacity of each stereo channel ring buffer inside the JS `AudioWorkletProcessor`, in sample frames.
pub const WORKLET_RING_CAPACITY_FRAMES: usize = 4_096;

/// Default planar chunk size transferred per `MessagePort` post, in sample frames (2 Web Audio quanta).
pub const DEFAULT_CHUNK_FRAMES: usize = WORKLET_QUANTUM_FRAMES * 2;

/// Number of interleaved stereo `f32` samples preallocated for [`WorkletFeeder`]'s render scratch buffer.
const INTERLEAVED_SCRATCH_SAMPLES: usize = DEFAULT_MAX_BLOCK_FRAMES * 2;

/// Embedded JavaScript `AudioWorkletProcessor` module (`aethereal-audio-processor`).
///
/// Preallocates stereo `Float32Array(4096)` ring buffers in the constructor so `process` performs zero heap
/// allocations on the audio rendering thread, outputs silence cleanly on underrun, handles mono and multi-channel
/// outputs gracefully, and reports `{ consumedFrames }` back over `this.port` every 256 frames (or when the ring
/// drains) so [`WorkletFeeder`] stays paced accurately.
pub const AUDIO_WORKLET_PROCESSOR_JS: &str = r#"class AetherealAudioProcessor extends AudioWorkletProcessor {
  constructor() {
    super();
    this.capacity = 4096;
    this.mask = 4095;
    this.leftRing = new Float32Array(this.capacity);
    this.rightRing = new Float32Array(this.capacity);
    this.readIndex = 0;
    this.writeIndex = 0;
    this.available = 0;
    this.reportedConsumed = 0;
    this.reportInterval = 256;
    this.port.onmessage = (event) => {
      const data = event.data;
      if (!Array.isArray(data) || data.length < 2) {
        return;
      }
      const left = data[0];
      const right = data[1];
      if (!(left instanceof Float32Array) || !(right instanceof Float32Array)) {
        return;
      }
      const count = Math.min(left.length, right.length);
      const free = this.capacity - this.available;
      const toWrite = count < free ? count : free;
      let writeIdx = this.writeIndex;
      const mask = this.mask;
      const leftRing = this.leftRing;
      const rightRing = this.rightRing;
      for (let i = 0; i < toWrite; i += 1) {
        leftRing[writeIdx] = left[i];
        rightRing[writeIdx] = right[i];
        writeIdx = (writeIdx + 1) & mask;
      }
      this.writeIndex = writeIdx;
      this.available += toWrite;
      const dropped = count - toWrite;
      if (dropped > 0) {
        this.port.postMessage({ consumedFrames: dropped });
      }
    };
  }

  process(_inputs, outputs) {
    const output = outputs[0];
    if (!output || output.length === 0) {
      return true;
    }
    const outLeft = output[0];
    const outRight = output.length > 1 ? output[1] : null;
    const frames = outLeft.length;
    const toRead = this.available < frames ? this.available : frames;
    let readIdx = this.readIndex;
    const mask = this.mask;
    const leftRing = this.leftRing;
    const rightRing = this.rightRing;
    if (outRight) {
      for (let i = 0; i < toRead; i += 1) {
        outLeft[i] = leftRing[readIdx];
        outRight[i] = rightRing[readIdx];
        readIdx = (readIdx + 1) & mask;
      }
      for (let i = toRead; i < frames; i += 1) {
        outLeft[i] = 0.0;
        outRight[i] = 0.0;
      }
      for (let ch = 2; ch < output.length; ch += 1) {
        output[ch].fill(0.0);
      }
    } else {
      for (let i = 0; i < toRead; i += 1) {
        outLeft[i] = 0.5 * (leftRing[readIdx] + rightRing[readIdx]);
        readIdx = (readIdx + 1) & mask;
      }
      for (let i = toRead; i < frames; i += 1) {
        outLeft[i] = 0.0;
      }
    }
    this.readIndex = readIdx;
    this.available -= toRead;
    this.reportedConsumed += toRead;
    if (this.reportedConsumed >= this.reportInterval || (this.reportedConsumed > 0 && this.available === 0)) {
      const consumedFrames = this.reportedConsumed;
      this.reportedConsumed = 0;
      this.port.postMessage({ consumedFrames });
    }
    return true;
  }
}

registerProcessor("aethereal-audio-processor", AetherealAudioProcessor);
"#;

/// Hardware-independent feeder driving an [`AudioSink`] into planar stereo chunks paced for an `AudioWorklet` ring.
///
/// Preallocates its interleaved render scratch buffer and planar chunk buffers so steady-state pumping performs zero
/// heap allocations.
pub struct WorkletFeeder {
    sink: AudioSink,
    scratch: Vec<f32>,
    planar_left: Vec<f32>,
    planar_right: Vec<f32>,
    target_buffer_frames: usize,
    chunk_frames: usize,
    queued_frames_estimate: usize,
}

impl WorkletFeeder {
    /// Creates a feeder with [`DEFAULT_TARGET_BUFFER_FRAMES`] target fill and [`DEFAULT_CHUNK_FRAMES`] chunks.
    #[must_use]
    pub fn new(sink: AudioSink) -> Self {
        Self::with_buffering(sink, DEFAULT_TARGET_BUFFER_FRAMES, DEFAULT_CHUNK_FRAMES)
    }

    /// Creates a feeder with custom target ring fill and transfer chunk sizes, clamped and aligned to
    /// [`WORKLET_QUANTUM_FRAMES`] multiples within [`WORKLET_RING_CAPACITY_FRAMES`].
    #[must_use]
    pub fn with_buffering(sink: AudioSink, target_buffer_frames: usize, chunk_frames: usize) -> Self {
        let clamped_target =
            align_down_quantum(target_buffer_frames.min(WORKLET_RING_CAPACITY_FRAMES)).max(WORKLET_QUANTUM_FRAMES);
        let clamped_chunk = align_down_quantum(chunk_frames.min(clamped_target)).max(WORKLET_QUANTUM_FRAMES);

        Self {
            sink,
            scratch: vec![0.0_f32; INTERLEAVED_SCRATCH_SAMPLES],
            planar_left: vec![0.0_f32; clamped_chunk],
            planar_right: vec![0.0_f32; clamped_chunk],
            target_buffer_frames: clamped_target,
            chunk_frames: clamped_chunk,
            queued_frames_estimate: 0,
        }
    }

    /// Sample rate in hertz configured on the underlying mixer engine.
    #[must_use]
    pub const fn sample_rate_hertz(&self) -> u32 {
        self.sink.engine().sample_rate_hertz()
    }

    /// Target ring fill level in sample frames.
    #[must_use]
    pub const fn target_buffer_frames(&self) -> usize {
        self.target_buffer_frames
    }

    /// Chunk size emitted per planar transfer, in sample frames.
    #[must_use]
    pub const fn chunk_frames(&self) -> usize {
        self.chunk_frames
    }

    /// Estimated number of frames currently buffered inside the `AudioWorklet` ring.
    #[must_use]
    pub const fn queued_frames_estimate(&self) -> usize {
        self.queued_frames_estimate
    }

    /// Read-only access to the underlying [`AudioSink`].
    #[must_use]
    pub const fn sink(&self) -> &AudioSink {
        &self.sink
    }

    /// Mutable access to the underlying [`AudioSink`].
    #[must_use]
    pub const fn sink_mut(&mut self) -> &mut AudioSink {
        &mut self.sink
    }

    /// Records `frames` reported as consumed by the `AudioWorkletProcessor` over `MessagePort`.
    pub const fn note_consumed_frames(&mut self, frames: usize) {
        self.queued_frames_estimate = self.queued_frames_estimate.saturating_sub(frames);
    }

    /// Returns how many frames (rounded down to [`WORKLET_QUANTUM_FRAMES`] multiples) should be pushed now to reach
    /// `target_buffer_frames` without overflowing [`WORKLET_RING_CAPACITY_FRAMES`].
    #[must_use]
    pub const fn frames_needed(&self) -> usize {
        let target = if self.target_buffer_frames > WORKLET_RING_CAPACITY_FRAMES {
            WORKLET_RING_CAPACITY_FRAMES
        } else {
            self.target_buffer_frames
        };
        let headroom = WORKLET_RING_CAPACITY_FRAMES.saturating_sub(self.queued_frames_estimate);
        let deficit = target.saturating_sub(self.queued_frames_estimate);
        let raw = if deficit < headroom {
            deficit
        } else {
            headroom
        };

        align_down_quantum(raw)
    }

    /// Drives `sink.process_block` in scratch-sized blocks and de-interleaves up to `frames` stereo samples into
    /// planar `out_left` and `out_right` slices, returning the exact number of frames written.
    pub fn render_planar_chunk(&mut self, frames: usize, out_left: &mut [f32], out_right: &mut [f32]) -> usize {
        render_into_planar(&mut self.sink, &mut self.scratch, frames, out_left, out_right)
    }

    /// Renders and emits planar stereo chunks until `frames_needed()` drops below `chunk_frames`, returning the total
    /// number of sample frames emitted.
    pub fn pump_chunks(&mut self, mut emit: impl FnMut(&[f32], &[f32])) -> usize {
        let mut emitted_frames = 0_usize;
        let chunk_frames = self.chunk_frames;

        while self.frames_needed() >= chunk_frames {
            let written = render_into_planar(
                &mut self.sink,
                &mut self.scratch,
                chunk_frames,
                &mut self.planar_left,
                &mut self.planar_right,
            );
            if written == 0 {
                break;
            }
            emit(&self.planar_left[..written], &self.planar_right[..written]);
            self.queued_frames_estimate = self.queued_frames_estimate.saturating_add(written);
            emitted_frames = emitted_frames.saturating_add(written);
        }

        emitted_frames
    }
}

/// Rounds `frames` down to a multiple of [`WORKLET_QUANTUM_FRAMES`].
const fn align_down_quantum(frames: usize) -> usize {
    (frames / WORKLET_QUANTUM_FRAMES) * WORKLET_QUANTUM_FRAMES
}

/// Replaces non-finite samples with `0.0` so NaNs or infinities never reach Web Audio hardware outputs.
fn sanitize_sample(sample: f32) -> f32 {
    if sample.is_finite() {
        sample
    } else {
        0.0
    }
}

/// Renders up to `frames` stereo frames from `sink` via `scratch` and writes planar `(L, R)` samples into `out_left`
/// and `out_right`.
fn render_into_planar(
    sink: &mut AudioSink,
    scratch: &mut [f32],
    frames: usize,
    out_left: &mut [f32],
    out_right: &mut [f32],
) -> usize {
    let total_frames = frames.min(out_left.len()).min(out_right.len());
    let max_scratch_frames = scratch.len() / 2;
    if total_frames == 0 || max_scratch_frames == 0 {
        return 0;
    }

    let mut written = 0_usize;
    while written < total_frames {
        let block_frames = (total_frames - written).min(max_scratch_frames);
        let interleaved = &mut scratch[..block_frames * 2];
        sink.process_block(interleaved);

        for index in 0..block_frames {
            out_left[written + index] = sanitize_sample(interleaved[index * 2]);
            out_right[written + index] = sanitize_sample(interleaved[index * 2 + 1]);
        }
        written += block_frames;
    }

    written
}

/// Parses a non-negative finite `consumedFrames` count from a JS `f64` value.
#[cfg(any(target_arch = "wasm32", test))]
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped finite non-negative frame count")]
fn parse_consumed_frames_f64(value: f64) -> Option<usize> {
    if !value.is_finite() || value <= 0.0 {
        return None;
    }
    const { assert!(WORKLET_RING_CAPACITY_FRAMES == 4_096) };
    let clamped = value.min(4_096.0);

    Some(clamped as usize)
}

/// Web Audio `AudioWorklet` driver owned by the browser chassis while a program runs (ADR-0073 §6).
///
/// Dropping a live `BrowserAudio` closes its `AudioContext`, disconnects its `AudioWorkletNode`, and clears its
/// `MessagePort` callback cleanly.
#[cfg(target_arch = "wasm32")]
pub struct BrowserAudio {
    state: BrowserAudioState,
}

#[cfg(target_arch = "wasm32")]
enum BrowserAudioState {
    Inactive,
    Active(Rc<RefCell<BrowserAudioInner>>),
}

/// Weak handle shared with page gesture listeners (`pointerdown`, `keydown`) to unlock browser autoplay policy
/// without creating reference cycles.
#[cfg(target_arch = "wasm32")]
#[derive(Clone)]
pub struct AudioGestureHandle {
    inner: Weak<RefCell<BrowserAudioInner>>,
}

#[cfg(target_arch = "wasm32")]
impl AudioGestureHandle {
    /// Unlocks a suspended `AudioContext` (or lazily initializes one) during a user pointer or key gesture.
    pub fn resume_on_gesture(&self) {
        let Some(cell) = self.inner.upgrade() else {
            return;
        };
        if let Ok(mut guard) = cell.try_borrow_mut() {
            guard.resume_on_gesture(&self.inner);
        }
    }
}

#[cfg(target_arch = "wasm32")]
struct BrowserAudioInner {
    feeder: WorkletFeeder,
    driver: DriverState,
}

#[cfg(target_arch = "wasm32")]
enum DriverState {
    Unstarted,
    Loading {
        context: AudioContext,
    },
    Ready {
        context: AudioContext,
        node: AudioWorkletNode,
        port: MessagePort,
        _on_message: Closure<dyn FnMut(MessageEvent)>,
    },
    Unavailable,
    Closed,
}

#[cfg(target_arch = "wasm32")]
impl BrowserAudio {
    /// An inactive audio handle when the browser program did not register the `Audio` root actor.
    #[must_use]
    pub const fn inactive() -> Self {
        Self { state: BrowserAudioState::Inactive }
    }

    /// Creates a live browser audio driver wrapping `sink`; `AudioContext` initialization runs lazily on the first
    /// gesture or animation frame.
    #[must_use]
    pub fn new(sink: AudioSink) -> Self {
        let inner = Rc::new(RefCell::new(BrowserAudioInner {
            feeder: WorkletFeeder::new(sink),
            driver: DriverState::Unstarted,
        }));

        Self { state: BrowserAudioState::Active(inner) }
    }

    /// Returns a weak gesture handle for wiring `pointerdown` and `keydown` listeners, or `None` when inactive.
    #[must_use]
    pub fn gesture_handle(&self) -> Option<AudioGestureHandle> {
        match &self.state {
            BrowserAudioState::Inactive => None,
            BrowserAudioState::Active(inner) => Some(AudioGestureHandle { inner: Rc::downgrade(inner) }),
        }
    }

    /// Unlocks browser autoplay policy from a user gesture (`pointerdown` or `keydown`), lazily starting the
    /// `AudioContext` and `AudioWorklet` if not yet initialized.
    pub fn resume_on_gesture(&mut self) {
        let BrowserAudioState::Active(inner) = &self.state else {
            return;
        };
        let weak = Rc::downgrade(inner);
        if let Ok(mut guard) = inner.try_borrow_mut() {
            guard.resume_on_gesture(&weak);
        }
    }

    /// Pumps rendered planar stereo chunks to the `AudioWorkletProcessor` on each animation frame once the worklet
    /// node is ready and the `AudioContext` is running, returning how many frames were pushed.
    pub fn pump(&mut self) -> usize {
        let BrowserAudioState::Active(inner) = &self.state else {
            return 0;
        };
        let weak = Rc::downgrade(inner);
        if let Ok(mut guard) = inner.try_borrow_mut() {
            return guard.pump(&weak);
        }

        0
    }
}

#[cfg(target_arch = "wasm32")]
impl Drop for BrowserAudio {
    fn drop(&mut self) {
        if let BrowserAudioState::Active(inner) = &self.state {
            if let Ok(mut guard) = inner.try_borrow_mut() {
                guard.teardown();
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
impl BrowserAudioInner {
    fn resume_on_gesture(&mut self, weak: &Weak<RefCell<Self>>) {
        self.ensure_started(weak);
        let context = match &self.driver {
            DriverState::Loading { context } | DriverState::Ready { context, .. } => context,
            DriverState::Unstarted | DriverState::Unavailable | DriverState::Closed => return,
        };
        if context.state() == AudioContextState::Suspended {
            let _ = context.resume();
        }
    }

    fn pump(&mut self, weak: &Weak<RefCell<Self>>) -> usize {
        self.ensure_started(weak);
        let DriverState::Ready { context, port, .. } = &self.driver else {
            return 0;
        };
        if context.state() != AudioContextState::Running {
            return 0;
        }

        self.feeder.pump_chunks(|left, right| {
            let left_js = Float32Array::from(left);
            let right_js = Float32Array::from(right);
            let payload = Array::of2(&left_js, &right_js);
            let transfer = Array::of2(&left_js.buffer(), &right_js.buffer());
            let _ = port.post_message_with_transferable(&payload, &transfer);
        })
    }

    fn ensure_started(&mut self, weak: &Weak<RefCell<Self>>) {
        if !matches!(self.driver, DriverState::Unstarted) {
            return;
        }

        let Some(context) = create_audio_context(self.feeder.sample_rate_hertz()) else {
            self.driver = DriverState::Unavailable;
            return;
        };
        let worklet = match context.audio_worklet() {
            Ok(worklet) if !worklet.is_undefined() && !worklet.is_null() => worklet,
            Ok(_) => {
                warn_audio("AudioWorklet is unavailable in this context (requires HTTPS or localhost)", None);
                let _ = context.close();
                self.driver = DriverState::Unavailable;
                return;
            }
            Err(error) => {
                warn_audio("AudioWorklet could not be accessed", Some(&error));
                let _ = context.close();
                self.driver = DriverState::Unavailable;
                return;
            }
        };

        let Some(module_url) = create_worklet_blob_url() else {
            let _ = context.close();
            self.driver = DriverState::Unavailable;
            return;
        };
        let promise = match worklet.add_module(&module_url) {
            Ok(promise) => promise,
            Err(error) => {
                let _ = Url::revoke_object_url(&module_url);
                warn_audio("AudioWorklet.addModule failed to start", Some(&error));
                let _ = context.close();
                self.driver = DriverState::Unavailable;
                return;
            }
        };

        self.driver = DriverState::Loading { context };
        let weak_handle = weak.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let loaded = wasm_bindgen_futures::JsFuture::from(promise).await;
            let _ = Url::revoke_object_url(&module_url);
            let Some(cell) = weak_handle.upgrade() else {
                return;
            };
            let Ok(mut guard) = cell.try_borrow_mut() else {
                return;
            };
            match loaded {
                Ok(_) => guard.finish_worklet_setup(&weak_handle),
                Err(error) => {
                    warn_audio("AudioWorklet.addModule rejected", Some(&error));
                    guard.mark_unavailable();
                }
            }
        });
    }

    fn finish_worklet_setup(&mut self, weak: &Weak<RefCell<Self>>) {
        let context = match mem::replace(&mut self.driver, DriverState::Unavailable) {
            DriverState::Loading { context } => context,
            other => {
                self.driver = other;
                return;
            }
        };

        let options = AudioWorkletNodeOptions::new();
        options.set_number_of_inputs(0);
        options.set_number_of_outputs(1);
        let output_channels = Array::of1(&JsValue::from(2_u32));
        options.set_output_channel_count(&output_channels);

        let node = match AudioWorkletNode::new_with_options(&context, AUDIO_WORKLET_PROCESSOR_NAME, &options) {
            Ok(node) => node,
            Err(error) => {
                warn_audio("AudioWorkletNode instantiation failed", Some(&error));
                let _ = context.close();
                self.driver = DriverState::Unavailable;
                return;
            }
        };
        if let Err(error) = node.connect_with_audio_node(&context.destination()) {
            warn_audio("AudioWorkletNode connection to destination failed", Some(&error));
            let _ = context.close();
            self.driver = DriverState::Unavailable;
            return;
        }
        let port = match node.port() {
            Ok(port) => port,
            Err(error) => {
                warn_audio("AudioWorkletNode.port is unavailable", Some(&error));
                let _ = node.disconnect();
                let _ = context.close();
                self.driver = DriverState::Unavailable;
                return;
            }
        };

        let weak_msg = weak.clone();
        let on_message = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
            let Ok(consumed) = Reflect::get(&event.data(), &JsValue::from_str("consumedFrames")) else {
                return;
            };
            let Some(frames) = consumed.as_f64().and_then(parse_consumed_frames_f64) else {
                return;
            };
            let Some(cell) = weak_msg.upgrade() else {
                return;
            };
            if let Ok(mut guard) = cell.try_borrow_mut() {
                guard.feeder.note_consumed_frames(frames);
            }
        });
        port.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
        port.start();

        #[expect(clippy::cast_precision_loss, reason = "audio sample rates fit well within f32 mantissa precision")]
        let target_rate = self.feeder.sample_rate_hertz() as f32;
        let actual_rate = context.sample_rate();
        if (actual_rate - target_rate).abs() > 1.0 {
            let warning = format!(
                "AudioContext opened at {actual_rate} Hz instead of requested {target_rate} Hz; continuing playback"
            );
            warn_audio(&warning, None);
        }

        self.driver = DriverState::Ready { context, node, port, _on_message: on_message };
    }

    fn mark_unavailable(&mut self) {
        if !matches!(self.driver, DriverState::Closed) {
            self.close_driver(DriverState::Unavailable);
        }
    }

    fn teardown(&mut self) {
        self.close_driver(DriverState::Closed);
    }

    fn close_driver(&mut self, next: DriverState) {
        match mem::replace(&mut self.driver, next) {
            DriverState::Loading { context } => {
                let _ = context.close();
            }
            DriverState::Ready { context, node, port, _on_message } => {
                port.set_onmessage(None);
                let _ = node.disconnect();
                let _ = context.close();
            }
            DriverState::Unstarted | DriverState::Unavailable | DriverState::Closed => {}
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn create_audio_context(sample_rate_hertz: u32) -> Option<AudioContext> {
    let options = AudioContextOptions::new();
    #[expect(clippy::cast_precision_loss, reason = "audio sample rates fit well within f32 mantissa precision")]
    options.set_sample_rate(sample_rate_hertz as f32);
    if let Ok(context) = AudioContext::new_with_context_options(&options) {
        return Some(context);
    }

    match AudioContext::new() {
        Ok(context) => Some(context),
        Err(error) => {
            warn_audio("Web Audio AudioContext is unavailable", Some(&error));
            None
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn create_worklet_blob_url() -> Option<String> {
    let parts = Array::of1(&JsValue::from_str(AUDIO_WORKLET_PROCESSOR_JS));
    let bag = BlobPropertyBag::new();
    bag.set_type("application/javascript");
    let blob = match Blob::new_with_str_sequence_and_options(&parts, &bag) {
        Ok(blob) => blob,
        Err(error) => {
            warn_audio("could not create AudioWorklet processor Blob", Some(&error));
            return None;
        }
    };

    match Url::create_object_url_with_blob(&blob) {
        Ok(url) => Some(url),
        Err(error) => {
            warn_audio("could not create AudioWorklet object URL", Some(&error));
            None
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn warn_audio(message: &str, detail: Option<&JsValue>) {
    let prefix = format!("aethereal-chassis-browser audio: {message}");
    match detail {
        Some(error) => console::warn_2(&JsValue::from_str(&prefix), error),
        None => console::warn_1(&JsValue::from_str(&prefix)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_audio::{AudioBridge, AudioCommand, MixerConfig, TrackId};

    fn pair_with_active_note() -> (AudioBridge, AudioSink) {
        let (bridge, sink) = AudioBridge::pair(MixerConfig::default());
        let track = TrackId::new(1);
        assert!(bridge.send(AudioCommand::CreateTrack { track, instrument: None }).is_ok());
        assert!(bridge.send(AudioCommand::NoteOn { track, pitch_midi: 60, velocity: 0.85, offset_frames: 0 }).is_ok());

        (bridge, sink)
    }

    #[test]
    fn worklet_feeder_deinterleaves_active_note_matching_audio_sink() {
        // Catches swapped left/right channels, dropped samples, or drift between WorkletFeeder and AudioSink.
        let (_bridge_ref, mut reference_sink) = pair_with_active_note();
        let (_bridge_feeder, feeder_sink) = pair_with_active_note();
        let mut feeder = WorkletFeeder::new(feeder_sink);

        let frames = 512_usize;
        let mut expected_interleaved = vec![0.0_f32; frames * 2];
        reference_sink.process_block(&mut expected_interleaved);

        let mut left = vec![0.0_f32; frames];
        let mut right = vec![0.0_f32; frames];
        let written = feeder.render_planar_chunk(frames, &mut left, &mut right);

        assert_eq!(written, frames);
        let mut peak = 0.0_f32;
        for index in 0..frames {
            assert_eq!(left[index], expected_interleaved[index * 2]);
            assert_eq!(right[index], expected_interleaved[index * 2 + 1]);
            assert!(left[index].is_finite() && right[index].is_finite());
            peak = peak.max(left[index].abs()).max(right[index].abs());
        }
        assert!(peak > 0.01, "active note must produce audible non-silent planar audio, peak={peak}");
    }

    #[test]
    fn worklet_feeder_frames_needed_tops_up_pauses_and_resumes_after_consumed() {
        // Catches runaway pushing without consumption backpressure or stuck feeder after ring consumption reports.
        let (_bridge, sink) = pair_with_active_note();
        let mut feeder = WorkletFeeder::new(sink);

        assert_eq!(feeder.target_buffer_frames(), DEFAULT_TARGET_BUFFER_FRAMES);
        assert_eq!(feeder.chunk_frames(), DEFAULT_CHUNK_FRAMES);
        assert_eq!(feeder.queued_frames_estimate(), 0);
        assert_eq!(feeder.frames_needed(), DEFAULT_TARGET_BUFFER_FRAMES);

        let mut chunk_lengths = Vec::new();
        let pushed_initial = feeder.pump_chunks(|left, right| {
            assert_eq!(left.len(), right.len());
            chunk_lengths.push(left.len());
        });
        assert_eq!(pushed_initial, DEFAULT_TARGET_BUFFER_FRAMES);
        assert_eq!(chunk_lengths, vec![DEFAULT_CHUNK_FRAMES; DEFAULT_TARGET_BUFFER_FRAMES / DEFAULT_CHUNK_FRAMES]);
        assert_eq!(feeder.queued_frames_estimate(), DEFAULT_TARGET_BUFFER_FRAMES);
        assert_eq!(feeder.frames_needed(), 0);

        let pushed_when_full = feeder.pump_chunks(|_, _| panic!("must not emit while topped up"));
        assert_eq!(pushed_when_full, 0);

        // Partial quantum below chunk size does not emit prematurely.
        feeder.note_consumed_frames(WORKLET_QUANTUM_FRAMES);
        assert_eq!(feeder.frames_needed(), WORKLET_QUANTUM_FRAMES);
        assert_eq!(feeder.pump_chunks(|_, _| panic!("must wait until a full chunk is needed")), 0);

        // Once another quantum is consumed, one full chunk is emitted to top back up.
        feeder.note_consumed_frames(WORKLET_QUANTUM_FRAMES);
        assert_eq!(feeder.frames_needed(), DEFAULT_CHUNK_FRAMES);
        let mut resumed_chunks = 0_usize;
        let pushed_resumed = feeder.pump_chunks(|left, right| {
            assert_eq!(left.len(), DEFAULT_CHUNK_FRAMES);
            assert_eq!(right.len(), DEFAULT_CHUNK_FRAMES);
            resumed_chunks += 1;
        });
        assert_eq!(resumed_chunks, 1);
        assert_eq!(pushed_resumed, DEFAULT_CHUNK_FRAMES);
        assert_eq!(feeder.queued_frames_estimate(), DEFAULT_TARGET_BUFFER_FRAMES);

        // Over-reported consumption saturates at zero without underflowing.
        feeder.note_consumed_frames(WORKLET_RING_CAPACITY_FRAMES * 4);
        assert_eq!(feeder.queued_frames_estimate(), 0);
        assert_eq!(feeder.frames_needed(), DEFAULT_TARGET_BUFFER_FRAMES);
    }

    #[test]
    fn worklet_feeder_handles_oversized_zero_and_capacity_bounds() {
        // Catches slice panics on short/zero outputs, broken chunking above DEFAULT_MAX_BLOCK_FRAMES, or ring overflow.
        let (_bridge, sink) = pair_with_active_note();
        let mut feeder = WorkletFeeder::with_buffering(sink, WORKLET_RING_CAPACITY_FRAMES * 2, 10_000);

        assert_eq!(feeder.target_buffer_frames(), WORKLET_RING_CAPACITY_FRAMES);
        assert_eq!(feeder.chunk_frames(), WORKLET_RING_CAPACITY_FRAMES);

        let oversized_frames = DEFAULT_MAX_BLOCK_FRAMES + 300;
        let mut left = vec![0.0_f32; oversized_frames];
        let mut right = vec![0.0_f32; oversized_frames];
        assert_eq!(feeder.render_planar_chunk(oversized_frames, &mut left, &mut right), oversized_frames);
        assert!(left.iter().chain(right.iter()).all(|sample| sample.is_finite()));

        // Short/mismatched slices clamp safely to shortest length; zero frames writes nothing.
        let mut short_left = vec![1.0_f32; 5];
        let mut short_right = vec![1.0_f32; 3];
        assert_eq!(feeder.render_planar_chunk(16, &mut short_left, &mut short_right), 3);
        assert_eq!(feeder.render_planar_chunk(0, &mut short_left, &mut short_right), 0);
        assert_eq!(feeder.render_planar_chunk(16, &mut [], &mut short_right), 0);

        // Pumping fills exactly up to ring capacity and never overflows it.
        let pumped = feeder.pump_chunks(|l, r| {
            assert_eq!(l.len(), WORKLET_RING_CAPACITY_FRAMES);
            assert_eq!(r.len(), WORKLET_RING_CAPACITY_FRAMES);
        });
        assert_eq!(pumped, WORKLET_RING_CAPACITY_FRAMES);
        assert_eq!(feeder.queued_frames_estimate(), WORKLET_RING_CAPACITY_FRAMES);
        assert_eq!(feeder.frames_needed(), 0);

        // Tiny buffering arguments clamp cleanly up to one quantum.
        let (_bridge_tiny, tiny_sink) = AudioBridge::pair(MixerConfig::default());
        let tiny_feeder = WorkletFeeder::with_buffering(tiny_sink, 17, 3);
        assert_eq!(tiny_feeder.target_buffer_frames(), WORKLET_QUANTUM_FRAMES);
        assert_eq!(tiny_feeder.chunk_frames(), WORKLET_QUANTUM_FRAMES);
    }

    #[test]
    fn embedded_worklet_processor_registers_expected_processor_name() {
        // Catches typo or mismatch between the JS registerProcessor call and AUDIO_WORKLET_PROCESSOR_NAME.
        assert!(AUDIO_WORKLET_PROCESSOR_JS.contains("extends AudioWorkletProcessor"));
        assert!(AUDIO_WORKLET_PROCESSOR_JS.contains("registerProcessor(\"aethereal-audio-processor\""));
        assert!(AUDIO_WORKLET_PROCESSOR_JS.contains(AUDIO_WORKLET_PROCESSOR_NAME));
        assert!(AUDIO_WORKLET_PROCESSOR_JS.contains("consumedFrames"));
        assert!(AUDIO_WORKLET_PROCESSOR_JS.contains("4096"));
    }

    #[test]
    fn parse_consumed_frames_rejects_invalid_and_clamps_large_values() {
        // Catches NaN, negative, or hostile large JS numbers corrupting WorkletFeeder pacing.
        assert_eq!(parse_consumed_frames_f64(f64::NAN), None);
        assert_eq!(parse_consumed_frames_f64(f64::INFINITY), None);
        assert_eq!(parse_consumed_frames_f64(-128.0), None);
        assert_eq!(parse_consumed_frames_f64(0.0), None);
        assert_eq!(parse_consumed_frames_f64(256.0), Some(256));
        assert_eq!(parse_consumed_frames_f64(999_999.0), Some(WORKLET_RING_CAPACITY_FRAMES));
    }
}
