//! Pure-Rust `#![forbid(unsafe_code)]` iterative radix-2 Cooley-Tukey FFT/IFFT with precomputed tables.
//!
//! All lookup tables are allocated once inside [`FftPlan::new`]; [`FftPlan::forward`] and [`FftPlan::inverse`]
//! operate strictly in place with zero heap allocations and zero trigonometric calls on the audio thread.

use alloc::vec::Vec;
use core::f32::consts::TAU;

/// Single-precision complex number used by FFT convolution.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Complex {
    /// Real component.
    pub re: f32,
    /// Imaginary component.
    pub im: f32,
}

impl Complex {
    /// Additive identity (`0 + 0i`).
    pub const ZERO: Self = Self { re: 0.0, im: 0.0 };

    /// Creates a complex number `re + im*i`.
    #[must_use]
    pub const fn new(re: f32, im: f32) -> Self {
        Self { re, im }
    }

    /// Complex addition.
    #[inline]
    #[must_use]
    pub fn add(self, other: Self) -> Self {
        Self { re: self.re + other.re, im: self.im + other.im }
    }

    /// Complex subtraction.
    #[inline]
    #[must_use]
    pub fn sub(self, other: Self) -> Self {
        Self { re: self.re - other.re, im: self.im - other.im }
    }

    /// Complex multiplication.
    #[inline]
    #[must_use]
    pub fn mul(self, other: Self) -> Self {
        Self { re: self.re * other.re - self.im * other.im, im: self.re * other.im + self.im * other.re }
    }
}

/// Precomputed radix-2 FFT plan for one power-of-two transform length.
#[derive(Debug, Clone)]
pub struct FftPlan {
    size: usize,
    bit_reverse: Vec<usize>,
    forward_twiddles: Vec<Complex>,
    inverse_twiddles: Vec<Complex>,
    inv_size: f32,
}

impl FftPlan {
    /// Builds a plan for power-of-two length `size` (`>= 2`).
    ///
    /// Returns `None` if `size < 2` or `size` is not a power of two.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn new(size: usize) -> Option<Self> {
        if size < 2 || !size.is_power_of_two() {
            return None;
        }

        let bits = size.trailing_zeros();
        let mut bit_reverse = Vec::with_capacity(size);
        for index in 0..size {
            bit_reverse.push(index.reverse_bits() >> (usize::BITS - bits));
        }

        let mut forward_twiddles = Vec::with_capacity(size);
        let mut inverse_twiddles = Vec::with_capacity(size);
        let mut stage_len = 2_usize;
        while stage_len <= size {
            let half = stage_len / 2;
            let angle_step = TAU / stage_len as f32;
            for bin in 0..half {
                let angle = angle_step * bin as f32;
                let cos = angle.cos();
                let sin = angle.sin();
                forward_twiddles.push(Complex::new(cos, -sin));
                inverse_twiddles.push(Complex::new(cos, sin));
            }
            stage_len *= 2;
        }

        Some(Self { size, bit_reverse, forward_twiddles, inverse_twiddles, inv_size: 1.0 / size as f32 })
    }

    /// Computes the in-place forward DFT of `buffer` with zero heap allocations.
    pub fn forward(&self, buffer: &mut [Complex]) {
        self.transform(buffer, &self.forward_twiddles);
    }

    /// Computes the in-place normalized (`1 / N`) inverse DFT of `buffer` with zero heap allocations.
    pub fn inverse(&self, buffer: &mut [Complex]) {
        self.transform(buffer, &self.inverse_twiddles);
        for bin in buffer.iter_mut() {
            bin.re *= self.inv_size;
            bin.im *= self.inv_size;
        }
    }

    fn transform(&self, buffer: &mut [Complex], twiddles: &[Complex]) {
        if buffer.len() != self.size {
            return;
        }

        for index in 0..self.size {
            let reversed = self.bit_reverse[index];
            if index < reversed {
                buffer.swap(index, reversed);
            }
        }

        let mut twiddle_offset = 0_usize;
        let mut stage_len = 2_usize;
        while stage_len <= self.size {
            let half = stage_len / 2;
            let stage_twiddles = &twiddles[twiddle_offset..twiddle_offset + half];
            let mut block_start = 0_usize;
            while block_start < self.size {
                for (bin, &twiddle) in stage_twiddles.iter().enumerate() {
                    let upper_index = block_start + bin;
                    let lower_index = upper_index + half;
                    let upper = buffer[upper_index];
                    let weighted = buffer[lower_index].mul(twiddle);
                    buffer[upper_index] = upper.add(weighted);
                    buffer[lower_index] = upper.sub(weighted);
                }
                block_start += stage_len;
            }
            twiddle_offset += half;
            stage_len *= 2;
        }
    }
}
