//! Uniform partitioned FFT overlap-add stereo convolution reverb and predelay line (ADR-0073 §4).
//!
//! Impulse responses are transformed into frequency-domain partitions off the audio thread inside
//! [`ConvolverIr::from_stereo_ir`] and shared via `Arc<ConvolverIr>`. On the audio thread,
//! [`PartitionedConvolver`] executes strictly in preallocated scratch and frequency-domain delay-line
//! buffers with zero heap allocations and returns replaced `Arc<ConvolverIr>` handles to the caller for
//! off-thread retirement.

use crate::engine::fft::{Complex, FftPlan};
use crate::engine::smoother::millis_to_frames;
use crate::engine::wav::{MAX_WAV_SAMPLE_RATE_HERTZ, WavDecodeError, decode_wav, resample_stereo};
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;

/// Default convolution partition block size in frames (FFT size is `2 * partition_frames = 256`).
pub const DEFAULT_REVERB_PARTITION_FRAMES: usize = 128;

/// Default maximum number of IR partitions kept in the preallocated frequency-domain delay line.
pub const DEFAULT_MAX_REVERB_PARTITIONS: usize = 512;

/// Maximum reverb predelay supported in milliseconds.
const MAX_PREDELAY_MILLIS: f32 = 250.0;

/// Minimum stereo channel L2 energy required before scaling a decoded WAV impulse response to unit energy.
const MIN_NORMALIZATION_ENERGY: f64 = 1e-9;

/// Pre-partitioned, immutable stereo impulse response ready for lock-free real-time convolution.
#[derive(Debug)]
pub struct ConvolverIr {
    sample_rate_hertz: u32,
    partition_frames: usize,
    partition_count: usize,
    duration_millis: u32,
    left_partitions: Vec<Complex>,
    right_partitions: Vec<Complex>,
}

impl ConvolverIr {
    /// Pre-transforms a raw stereo time-domain impulse response into frequency-domain partitions off the audio thread.
    ///
    /// Impulse samples keep their exact input gain without energy normalization. `partition_frames` must be a power of
    /// two (`>= 16`). If `left` and `right` differ in length, the shorter channel is zero-padded to match the longer
    /// channel. Returns `None` if `partition_frames` is invalid or both slices are empty.
    #[must_use]
    #[allow(clippy::cast_possible_truncation)]
    pub fn from_stereo_ir(
        left: &[f32],
        right: &[f32],
        sample_rate_hertz: u32,
        partition_frames: usize,
    ) -> Option<Self> {
        let ir_frames = left.len().max(right.len());
        if ir_frames == 0 || sample_rate_hertz == 0 || partition_frames < 16 || !partition_frames.is_power_of_two() {
            return None;
        }

        let fft_size = partition_frames.checked_mul(2)?;
        let plan = FftPlan::new(fft_size)?;
        let partition_count = ir_frames.div_ceil(partition_frames);
        let mut left_partitions = vec![Complex::ZERO; partition_count * fft_size];
        let mut right_partitions = vec![Complex::ZERO; partition_count * fft_size];
        let mut scratch = vec![Complex::ZERO; fft_size];

        for partition in 0..partition_count {
            let start = partition * partition_frames;
            let dest_offset = partition * fft_size;

            fill_and_transform(&plan, left, start, partition_frames, &mut scratch);
            left_partitions[dest_offset..dest_offset + fft_size].copy_from_slice(&scratch);

            fill_and_transform(&plan, right, start, partition_frames, &mut scratch);
            right_partitions[dest_offset..dest_offset + fft_size].copy_from_slice(&scratch);
        }

        let duration_millis = ((ir_frames as u64).saturating_mul(1_000) / u64::from(sample_rate_hertz)) as u32;

        Some(Self {
            sample_rate_hertz,
            partition_frames,
            partition_count,
            duration_millis,
            left_partitions,
            right_partitions,
        })
    }

    /// Decodes a RIFF/WAVE impulse response from `wav_bytes`, resamples it to `target_sample_rate_hertz`, truncates it
    /// to at most `max_partitions` partitions, normalizes non-silent impulse responses to unit stereo L2 energy
    /// (`max(sqrt(sum(left^2)), sqrt(sum(right^2))) == 1.0`, preserving left/right balance), and pre-transforms it into
    /// frequency-domain partitions off the audio thread.
    pub fn from_wav_bytes(
        wav_bytes: &[u8],
        target_sample_rate_hertz: u32,
        partition_frames: usize,
        max_partitions: usize,
    ) -> Result<Self, WavDecodeError> {
        let rate_invalid = target_sample_rate_hertz == 0 || target_sample_rate_hertz > MAX_WAV_SAMPLE_RATE_HERTZ;
        if rate_invalid {
            return Err(WavDecodeError::InvalidSampleRate(target_sample_rate_hertz));
        }

        let partition_invalid = partition_frames < 16 || !partition_frames.is_power_of_two() || max_partitions == 0;
        if partition_invalid {
            return Err(WavDecodeError::InvalidPartitionConfig);
        }

        let decoded = decode_wav(wav_bytes)?;
        let mut resampled = resample_stereo(&decoded, target_sample_rate_hertz);
        let max_frames = max_partitions.saturating_mul(partition_frames);
        let left_len = resampled.left.len().min(max_frames);
        let right_len = resampled.right.len().min(max_frames);
        normalize_stereo_ir_unit_energy(&mut resampled.left[..left_len], &mut resampled.right[..right_len]);

        Self::from_stereo_ir(
            &resampled.left[..left_len],
            &resampled.right[..right_len],
            target_sample_rate_hertz,
            partition_frames,
        )
        .ok_or(WavDecodeError::InvalidPartitionConfig)
    }

    /// Output sample rate this impulse response was prepared for.
    #[must_use]
    pub const fn sample_rate_hertz(&self) -> u32 {
        self.sample_rate_hertz
    }

    /// Partition size in frames.
    #[must_use]
    pub const fn partition_frames(&self) -> usize {
        self.partition_frames
    }

    /// Number of frequency-domain partitions in this impulse response.
    #[must_use]
    pub const fn partition_count(&self) -> usize {
        self.partition_count
    }

    /// Impulse response length in milliseconds.
    #[must_use]
    pub const fn duration_millis(&self) -> u32 {
        self.duration_millis
    }
}

#[allow(clippy::cast_possible_truncation)]
fn normalize_stereo_ir_unit_energy(left: &mut [f32], right: &mut [f32]) {
    let max_energy = channel_energy(left).max(channel_energy(right));
    if !max_energy.is_finite() || max_energy <= MIN_NORMALIZATION_ENERGY {
        left.fill(0.0);
        right.fill(0.0);
        return;
    }

    let scale = (1.0 / max_energy) as f32;
    scale_finite_samples(left, scale);
    scale_finite_samples(right, scale);
}

fn channel_energy(samples: &[f32]) -> f64 {
    let mut sum_squares = 0.0_f64;
    for &sample in samples {
        if sample.is_finite() {
            let value = f64::from(sample);
            sum_squares += value * value;
        }
    }

    sum_squares.sqrt()
}

fn scale_finite_samples(samples: &mut [f32], scale: f32) {
    for sample in samples {
        *sample = if sample.is_finite() {
            *sample * scale
        } else {
            0.0
        };
    }
}

fn fill_and_transform(plan: &FftPlan, ir: &[f32], start: usize, partition_frames: usize, scratch: &mut [Complex]) {
    for bin in scratch.iter_mut() {
        *bin = Complex::ZERO;
    }

    for (frame, slot) in scratch.iter_mut().enumerate().take(partition_frames) {
        if let Some(&sample) = ir.get(start + frame) {
            let safe = if sample.is_finite() {
                sample
            } else {
                0.0
            };
            *slot = Complex::new(safe, 0.0);
        }
    }

    plan.forward(scratch);
}

/// Real-time stereo uniform partitioned overlap-add convolver with predelay.
pub struct PartitionedConvolver {
    sample_rate_hertz: u32,
    partition_frames: usize,
    fft_size: usize,
    max_partitions: usize,
    plan: FftPlan,
    ir: Option<Arc<ConvolverIr>>,
    fdl_left: Vec<Complex>,
    fdl_right: Vec<Complex>,
    fdl_head: usize,
    overlap_left: Vec<f32>,
    overlap_right: Vec<f32>,
    input_left: Vec<f32>,
    input_right: Vec<f32>,
    output_left: Vec<f32>,
    output_right: Vec<f32>,
    stream_cursor: usize,
    fft_scratch: Vec<Complex>,
    accum_scratch: Vec<Complex>,
    predelay_left: Vec<f32>,
    predelay_right: Vec<f32>,
    predelay_write_index: usize,
}

impl PartitionedConvolver {
    /// Preallocates all buffers required for zero-allocation real-time convolution.
    #[must_use]
    pub fn new(sample_rate_hertz: u32, partition_frames: usize, max_partitions: usize) -> Self {
        let safe_partition = if partition_frames >= 16 && partition_frames.is_power_of_two() {
            partition_frames
        } else {
            DEFAULT_REVERB_PARTITION_FRAMES
        };
        let safe_max_partitions = max_partitions.max(1);
        let fft_size = safe_partition * 2;
        let plan = FftPlan::new(fft_size).unwrap_or_else(|| unreachable!("2 * power-of-two is a valid FFT size"));
        let predelay_capacity = (millis_to_frames(MAX_PREDELAY_MILLIS, sample_rate_hertz) as usize).max(1) + 1;

        Self {
            sample_rate_hertz,
            partition_frames: safe_partition,
            fft_size,
            max_partitions: safe_max_partitions,
            plan,
            ir: None,
            fdl_left: vec![Complex::ZERO; safe_max_partitions * fft_size],
            fdl_right: vec![Complex::ZERO; safe_max_partitions * fft_size],
            fdl_head: 0,
            overlap_left: vec![0.0; safe_partition],
            overlap_right: vec![0.0; safe_partition],
            input_left: vec![0.0; safe_partition],
            input_right: vec![0.0; safe_partition],
            output_left: vec![0.0; safe_partition],
            output_right: vec![0.0; safe_partition],
            stream_cursor: 0,
            fft_scratch: vec![Complex::ZERO; fft_size],
            accum_scratch: vec![Complex::ZERO; fft_size],
            predelay_left: vec![0.0; predelay_capacity],
            predelay_right: vec![0.0; predelay_capacity],
            predelay_write_index: 0,
        }
    }

    /// Updates the convolver sample rate in hertz off the real-time audio thread and resizes predelay buffers if needed.
    pub fn set_sample_rate_hertz(&mut self, sample_rate_hertz: u32) {
        let safe_rate = sample_rate_hertz.max(8_000);
        self.sample_rate_hertz = safe_rate;
        let predelay_capacity = (millis_to_frames(MAX_PREDELAY_MILLIS, safe_rate) as usize).max(1) + 1;
        if self.predelay_left.len() != predelay_capacity {
            self.predelay_left.resize(predelay_capacity, 0.0);
            self.predelay_right.resize(predelay_capacity, 0.0);
        }
        self.predelay_left.fill(0.0);
        self.predelay_right.fill(0.0);
        self.predelay_write_index = 0;
    }

    /// Installs `next` and returns the previously installed `Arc<ConvolverIr>` so the caller can retire it off the
    /// audio thread without dropping it inside the real-time callback.
    pub fn swap_ir(&mut self, next: Option<Arc<ConvolverIr>>) -> Option<Arc<ConvolverIr>> {
        let accepted = match next {
            Some(candidate) if candidate.partition_frames == self.partition_frames => Some(candidate),
            Some(rejected) => return Some(rejected),
            None => None,
        };

        let previous = self.ir.take();
        self.ir = accepted;
        self.reset_state();

        previous
    }

    /// Clears all delay lines and overlap buffers without releasing preallocated memory.
    pub fn reset_state(&mut self) {
        self.fdl_left.fill(Complex::ZERO);
        self.fdl_right.fill(Complex::ZERO);
        self.fdl_head = 0;
        self.overlap_left.fill(0.0);
        self.overlap_right.fill(0.0);
        self.input_left.fill(0.0);
        self.input_right.fill(0.0);
        self.output_left.fill(0.0);
        self.output_right.fill(0.0);
        self.stream_cursor = 0;
        self.predelay_left.fill(0.0);
        self.predelay_right.fill(0.0);
        self.predelay_write_index = 0;
    }

    /// Processes an arbitrary-length stereo buffer in place, delayed by one partition whatever the chunk size, with
    /// zero heap allocations.
    pub fn process_stereo(&mut self, left: &mut [f32], right: &mut [f32], predelay_millis: f32) {
        let frames = left.len().min(right.len());
        if self.ir.is_none() {
            left[..frames].fill(0.0);
            right[..frames].fill(0.0);
            return;
        }

        let max_delay = self.predelay_left.len().saturating_sub(1);
        let delay_frames = (millis_to_frames(predelay_millis, self.sample_rate_hertz) as usize).min(max_delay);
        let predelay_len = self.predelay_left.len();

        for frame in 0..frames {
            let in_l = left[frame];
            let in_r = right[frame];
            let delayed_l;
            let delayed_r;

            if delay_frames == 0 {
                delayed_l = in_l;
                delayed_r = in_r;
            } else {
                let write_idx = self.predelay_write_index;
                self.predelay_left[write_idx] = in_l;
                self.predelay_right[write_idx] = in_r;
                let read_idx = (write_idx + predelay_len - delay_frames) % predelay_len;
                delayed_l = self.predelay_left[read_idx];
                delayed_r = self.predelay_right[read_idx];
                self.predelay_write_index = (write_idx + 1) % predelay_len;
            }

            let cursor = self.stream_cursor;
            self.input_left[cursor] = delayed_l;
            self.input_right[cursor] = delayed_r;
            left[frame] = self.output_left[cursor];
            right[frame] = self.output_right[cursor];
            self.stream_cursor = cursor + 1;

            if self.stream_cursor == self.partition_frames {
                self.convolve_buffered_partition();
                self.stream_cursor = 0;
            }
        }
    }

    fn convolve_buffered_partition(&mut self) {
        let Some(ir) = self.ir.as_ref() else {
            return;
        };

        let active_partitions = ir.partition_count.min(self.max_partitions);
        let fft_size = self.fft_size;
        let partition_frames = self.partition_frames;
        let fdl_slot_offset = self.fdl_head * fft_size;

        // Forward FFT left input partition into current FDL slot.
        for bin in &mut self.fft_scratch {
            *bin = Complex::ZERO;
        }
        for frame in 0..partition_frames {
            self.fft_scratch[frame] = Complex::new(self.input_left[frame], 0.0);
        }
        self.plan.forward(&mut self.fft_scratch);
        self.fdl_left[fdl_slot_offset..fdl_slot_offset + fft_size].copy_from_slice(&self.fft_scratch);

        // Forward FFT right input partition into current FDL slot.
        for bin in &mut self.fft_scratch {
            *bin = Complex::ZERO;
        }
        for frame in 0..partition_frames {
            self.fft_scratch[frame] = Complex::new(self.input_right[frame], 0.0);
        }
        self.plan.forward(&mut self.fft_scratch);
        self.fdl_right[fdl_slot_offset..fdl_slot_offset + fft_size].copy_from_slice(&self.fft_scratch);

        // Multiply-accumulate left channel spectrum across partitions and IFFT.
        self.accum_scratch.fill(Complex::ZERO);
        for part in 0..active_partitions {
            let fdl_slot = (self.fdl_head + self.max_partitions - part) % self.max_partitions;
            let fdl_slice = &self.fdl_left[fdl_slot * fft_size..(fdl_slot + 1) * fft_size];
            let ir_slice = &ir.left_partitions[part * fft_size..(part + 1) * fft_size];
            for bin in 0..fft_size {
                let prod = fdl_slice[bin].mul(ir_slice[bin]);
                self.accum_scratch[bin].re += prod.re;
                self.accum_scratch[bin].im += prod.im;
            }
        }
        self.plan.inverse(&mut self.accum_scratch);
        for frame in 0..partition_frames {
            self.output_left[frame] = self.accum_scratch[frame].re + self.overlap_left[frame];
            self.overlap_left[frame] = self.accum_scratch[frame + partition_frames].re;
        }

        // Multiply-accumulate right channel spectrum across partitions and IFFT.
        self.accum_scratch.fill(Complex::ZERO);
        for part in 0..active_partitions {
            let fdl_slot = (self.fdl_head + self.max_partitions - part) % self.max_partitions;
            let fdl_slice = &self.fdl_right[fdl_slot * fft_size..(fdl_slot + 1) * fft_size];
            let ir_slice = &ir.right_partitions[part * fft_size..(part + 1) * fft_size];
            for bin in 0..fft_size {
                let prod = fdl_slice[bin].mul(ir_slice[bin]);
                self.accum_scratch[bin].re += prod.re;
                self.accum_scratch[bin].im += prod.im;
            }
        }
        self.plan.inverse(&mut self.accum_scratch);
        for frame in 0..partition_frames {
            self.output_right[frame] = self.accum_scratch[frame].re + self.overlap_right[frame];
            self.overlap_right[frame] = self.accum_scratch[frame + partition_frames].re;
        }

        self.fdl_head = (self.fdl_head + 1) % self.max_partitions;
    }
}
