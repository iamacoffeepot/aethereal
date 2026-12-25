//! Safe, `no_std`-compatible little-endian GPU byte packing for uniforms, storage buffers, vertices, instances, and
//! textures.
//!
//! Every helper writes bytes through explicit `.to_le_bytes()` conversions with zero `unsafe` code, eliminating manual
//! byte-casting loops while preserving exact WebGPU alignment and packed vertex format encodings.

use aethereal_math::{Mat4, Quat, Rect2, Vec2, Vec3, Vec4};

/// A safe little-endian byte writer for GPU buffers (uniforms, storage, vertices, instances, and textures).
///
/// Write values sequentially with [`put`](Self::put), [`put_slice`](Self::put_slice), or packed attribute helpers such
/// as [`put_snorm16x2`](Self::put_snorm16x2), [`put_unorm8x4`](Self::put_unorm8x4), and [`put_f16x2`](Self::put_f16x2),
/// and satisfy WGSL uniform struct alignment rules with [`pad_bytes`](Self::pad_bytes) and
/// [`align_to`](Self::align_to).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct GpuWriter {
    bytes: Vec<u8>,
}

impl GpuWriter {
    /// Creates an empty writer.
    #[must_use]
    pub const fn new() -> Self {
        Self { bytes: Vec::new() }
    }

    /// Creates an empty writer with space reserved for at least `capacity_bytes` bytes.
    #[must_use]
    pub fn with_capacity(capacity_bytes: usize) -> Self {
        Self { bytes: Vec::with_capacity(capacity_bytes) }
    }

    /// Number of bytes written so far.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.bytes.len()
    }

    /// Whether zero bytes have been written so far.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// The bytes written so far.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Consumes the writer and returns the packed GPU bytes.
    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    /// Appends `value`'s little-endian GPU representation.
    pub fn put<T: ToGpuBytes + ?Sized>(&mut self, value: &T) -> &mut Self {
        value.write_gpu_bytes(self);
        self
    }

    /// Appends each element of `values` in order.
    pub fn put_slice<T: ToGpuBytes>(&mut self, values: &[T]) -> &mut Self {
        for value in values {
            value.write_gpu_bytes(self);
        }
        self
    }

    /// Appends raw `bytes` verbatim.
    pub fn put_bytes(&mut self, bytes: &[u8]) -> &mut Self {
        self.bytes.extend_from_slice(bytes);
        self
    }

    /// Appends `count_bytes` zero bytes of explicit padding.
    pub fn pad_bytes(&mut self, count_bytes: usize) -> &mut Self {
        self.bytes.resize(self.bytes.len().saturating_add(count_bytes), 0);
        self
    }

    /// Appends zero bytes until [`len`](Self::len) is a multiple of `alignment_bytes`.
    ///
    /// Does nothing when `alignment_bytes <= 1` or the current length is already aligned.
    pub fn align_to(&mut self, alignment_bytes: usize) -> &mut Self {
        if alignment_bytes <= 1 {
            return self;
        }
        let remainder = self.bytes.len() % alignment_bytes;
        if remainder != 0 {
            self.pad_bytes(alignment_bytes - remainder);
        }
        self
    }

    /// Appends four floats normalised to `[0.0, 1.0]` as `Unorm8x4` (`4` bytes).
    pub fn put_unorm8x4(&mut self, values: [f32; 4]) -> &mut Self {
        for value in values {
            self.bytes.push(encode_unorm8(value));
        }
        self
    }

    /// Appends four floats normalised to `[-1.0, 1.0]` as `Snorm8x4` (`4` bytes).
    pub fn put_snorm8x4(&mut self, values: [f32; 4]) -> &mut Self {
        for value in values {
            self.bytes.extend_from_slice(&encode_snorm8(value).to_le_bytes());
        }
        self
    }

    /// Appends two floats normalised to `[0.0, 1.0]` as `Unorm16x2` (`4` bytes).
    pub fn put_unorm16x2(&mut self, values: [f32; 2]) -> &mut Self {
        for value in values {
            self.bytes.extend_from_slice(&encode_unorm16(value).to_le_bytes());
        }
        self
    }

    /// Appends two floats normalised to `[-1.0, 1.0]` as `Snorm16x2` (`4` bytes), suitable for oct-encoded normals.
    pub fn put_snorm16x2(&mut self, values: [f32; 2]) -> &mut Self {
        for value in values {
            self.bytes.extend_from_slice(&encode_snorm16(value).to_le_bytes());
        }
        self
    }

    /// Appends one `f32` encoded as an IEEE 754 binary16 float (`2` bytes).
    pub fn put_f16(&mut self, value: f32) -> &mut Self {
        self.bytes.extend_from_slice(&f32_to_f16_bits(value).to_le_bytes());
        self
    }

    /// Appends two `f32` values encoded as `Float16x2` (`4` bytes).
    pub fn put_f16x2(&mut self, values: [f32; 2]) -> &mut Self {
        for value in values {
            self.put_f16(value);
        }
        self
    }

    /// Appends four `f32` values encoded as `Float16x4` (`8` bytes).
    pub fn put_f16x4(&mut self, values: [f32; 4]) -> &mut Self {
        for value in values {
            self.put_f16(value);
        }
        self
    }
}

/// Safe conversion from a Rust value into little-endian GPU bytes.
///
/// Note that [`Vec3`] packs as 12 tightly packed bytes (matching `VertexFormat::Float32x3`). When packing WGSL uniform
/// or storage structs where `vec3<f32>` carries 16-byte alignment, follow it with [`GpuWriter::pad_bytes`] or
/// [`GpuWriter::align_to`].
pub trait ToGpuBytes {
    /// Writes this value's little-endian GPU byte representation into `writer`.
    fn write_gpu_bytes(&self, writer: &mut GpuWriter);
}

/// Packs one value implementing [`ToGpuBytes`] into a new little-endian byte buffer.
#[must_use]
pub fn pack_gpu_bytes<T: ToGpuBytes + ?Sized>(value: &T) -> Vec<u8> {
    let mut writer = GpuWriter::new();
    value.write_gpu_bytes(&mut writer);

    writer.into_bytes()
}

/// Packs a slice of values implementing [`ToGpuBytes`] tightly into a new little-endian byte buffer.
#[must_use]
pub fn pack_gpu_slice<T: ToGpuBytes>(values: &[T]) -> Vec<u8> {
    let mut writer = GpuWriter::new();
    writer.put_slice(values);

    writer.into_bytes()
}

impl<T: ToGpuBytes + ?Sized> ToGpuBytes for &T {
    fn write_gpu_bytes(&self, writer: &mut GpuWriter) {
        (**self).write_gpu_bytes(writer);
    }
}

impl ToGpuBytes for u8 {
    fn write_gpu_bytes(&self, writer: &mut GpuWriter) {
        writer.put_bytes(&[*self]);
    }
}

impl ToGpuBytes for i8 {
    fn write_gpu_bytes(&self, writer: &mut GpuWriter) {
        writer.put_bytes(&self.to_le_bytes());
    }
}

impl ToGpuBytes for u16 {
    fn write_gpu_bytes(&self, writer: &mut GpuWriter) {
        writer.put_bytes(&self.to_le_bytes());
    }
}

impl ToGpuBytes for i16 {
    fn write_gpu_bytes(&self, writer: &mut GpuWriter) {
        writer.put_bytes(&self.to_le_bytes());
    }
}

impl ToGpuBytes for u32 {
    fn write_gpu_bytes(&self, writer: &mut GpuWriter) {
        writer.put_bytes(&self.to_le_bytes());
    }
}

impl ToGpuBytes for i32 {
    fn write_gpu_bytes(&self, writer: &mut GpuWriter) {
        writer.put_bytes(&self.to_le_bytes());
    }
}

impl ToGpuBytes for f32 {
    fn write_gpu_bytes(&self, writer: &mut GpuWriter) {
        writer.put_bytes(&self.to_le_bytes());
    }
}

impl<T: ToGpuBytes, const N: usize> ToGpuBytes for [T; N] {
    fn write_gpu_bytes(&self, writer: &mut GpuWriter) {
        writer.put_slice(self.as_slice());
    }
}

impl<T: ToGpuBytes> ToGpuBytes for [T] {
    fn write_gpu_bytes(&self, writer: &mut GpuWriter) {
        writer.put_slice(self);
    }
}

impl<T: ToGpuBytes> ToGpuBytes for Vec<T> {
    fn write_gpu_bytes(&self, writer: &mut GpuWriter) {
        writer.put_slice(self.as_slice());
    }
}

impl<A: ToGpuBytes> ToGpuBytes for (A,) {
    fn write_gpu_bytes(&self, writer: &mut GpuWriter) {
        self.0.write_gpu_bytes(writer);
    }
}

impl<A: ToGpuBytes, B: ToGpuBytes> ToGpuBytes for (A, B) {
    fn write_gpu_bytes(&self, writer: &mut GpuWriter) {
        self.0.write_gpu_bytes(writer);
        self.1.write_gpu_bytes(writer);
    }
}

impl<A: ToGpuBytes, B: ToGpuBytes, C: ToGpuBytes> ToGpuBytes for (A, B, C) {
    fn write_gpu_bytes(&self, writer: &mut GpuWriter) {
        self.0.write_gpu_bytes(writer);
        self.1.write_gpu_bytes(writer);
        self.2.write_gpu_bytes(writer);
    }
}

impl<A: ToGpuBytes, B: ToGpuBytes, C: ToGpuBytes, D: ToGpuBytes> ToGpuBytes for (A, B, C, D) {
    fn write_gpu_bytes(&self, writer: &mut GpuWriter) {
        self.0.write_gpu_bytes(writer);
        self.1.write_gpu_bytes(writer);
        self.2.write_gpu_bytes(writer);
        self.3.write_gpu_bytes(writer);
    }
}

impl ToGpuBytes for Vec2 {
    fn write_gpu_bytes(&self, writer: &mut GpuWriter) {
        writer.put(&[self.x, self.y]);
    }
}

impl ToGpuBytes for Vec3 {
    fn write_gpu_bytes(&self, writer: &mut GpuWriter) {
        writer.put(&[self.x, self.y, self.z]);
    }
}

impl ToGpuBytes for Vec4 {
    fn write_gpu_bytes(&self, writer: &mut GpuWriter) {
        writer.put(&[self.x, self.y, self.z, self.w]);
    }
}

impl ToGpuBytes for Quat {
    fn write_gpu_bytes(&self, writer: &mut GpuWriter) {
        writer.put(&[self.x, self.y, self.z, self.w]);
    }
}

impl ToGpuBytes for Mat4 {
    fn write_gpu_bytes(&self, writer: &mut GpuWriter) {
        writer.put(&self.to_columns_array());
    }
}

impl ToGpuBytes for Rect2 {
    fn write_gpu_bytes(&self, writer: &mut GpuWriter) {
        writer.put(&[self.min.x, self.min.y, self.max.x, self.max.y]);
    }
}

/// Encodes `value` into IEEE 754 binary16 bits using round-to-nearest-even, with zero `unsafe`.
#[must_use]
#[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap, clippy::cast_sign_loss)]
pub fn f32_to_f16_bits(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xff) as i32;
    let mantissa = bits & 0x007f_ffff;

    if exponent == 0xff {
        if mantissa == 0 {
            return sign | 0x7c00;
        }
        let payload = (mantissa >> 13) as u16;
        return sign | 0x7e00 | payload;
    }

    let unbiased = exponent - 127;
    if unbiased > 15 {
        return sign | 0x7c00;
    }
    if unbiased >= -14 {
        let half_exponent = ((unbiased + 15) as u32) << 10;
        let round_bit = mantissa & 0x1000;
        let sticky_bits = mantissa & 0x0fff;
        let lsb = (mantissa >> 13) & 1;
        let round_up = round_bit != 0 && (sticky_bits != 0 || lsb != 0);
        let rounded = (mantissa >> 13) + u32::from(round_up);

        return sign | ((half_exponent + rounded) as u16);
    }
    if unbiased >= -25 {
        let significand = mantissa | 0x0080_0000;
        let shift = (-14 - unbiased) as u32 + 13;
        let quotient = significand >> shift;
        let remainder = significand & ((1_u32 << shift) - 1);
        let halfway = 1_u32 << (shift - 1);
        let round_up = remainder > halfway || (remainder == halfway && (quotient & 1) != 0);
        let rounded = quotient + u32::from(round_up);

        return sign | (rounded as u16);
    }

    sign
}

/// Clamps `value` to `[0.0, 1.0]` (mapping NaN to `0.0`) and quantises to `u8`.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn encode_unorm8(value: f32) -> u8 {
    let clamped = if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, 1.0)
    };

    (clamped * 255.0 + 0.5) as u8
}

/// Clamps `value` to `[-1.0, 1.0]` (mapping NaN to `0.0`) and quantises to `i8` (`[-127, 127]`).
#[allow(clippy::cast_possible_truncation)]
fn encode_snorm8(value: f32) -> i8 {
    let clamped = if value.is_nan() {
        0.0
    } else {
        value.clamp(-1.0, 1.0)
    };
    let scaled = clamped * 127.0;
    let rounded = if scaled >= 0.0 {
        scaled + 0.5
    } else {
        scaled - 0.5
    };

    rounded as i8
}

/// Clamps `value` to `[0.0, 1.0]` (mapping NaN to `0.0`) and quantises to `u16`.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn encode_unorm16(value: f32) -> u16 {
    let clamped = if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, 1.0)
    };

    (clamped * 65_535.0 + 0.5) as u16
}

/// Clamps `value` to `[-1.0, 1.0]` (mapping NaN to `0.0`) and quantises to `i16` (`[-32767, 32767]`).
#[allow(clippy::cast_possible_truncation)]
fn encode_snorm16(value: f32) -> i16 {
    let clamped = if value.is_nan() {
        0.0
    } else {
        value.clamp(-1.0, 1.0)
    };
    let scaled = clamped * 32_767.0;
    let rounded = if scaled >= 0.0 {
        scaled + 0.5
    } else {
        scaled - 0.5
    };

    rounded as i16
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Decodes IEEE 754 binary16 bits to `f32` as a test oracle for exhaustive round-trip verification.
    fn f16_bits_to_f32(bits: u16) -> f32 {
        let sign = u32::from(bits & 0x8000) << 16;
        let exponent = u32::from((bits >> 10) & 0x1f);
        let mantissa = u32::from(bits & 0x03ff);
        let raw = match (exponent, mantissa) {
            (0, 0) => sign,
            (0, mut sub) => {
                let mut exp = 127_u32 - 14;
                while sub & 0x0400 == 0 {
                    sub <<= 1;
                    exp -= 1;
                }
                sign | (exp << 23) | ((sub & 0x03ff) << 13)
            }
            (31, 0) => sign | (0xff << 23),
            (31, payload) => sign | (0xff << 23) | 0x0040_0000 | (payload << 13),
            (exp, frac) => sign | ((exp + (127 - 15)) << 23) | (frac << 13),
        };

        f32::from_bits(raw)
    }

    #[test]
    fn gpu_writer_packs_math_primitives_padding_and_alignment() {
        // Catches endianness, Mat4 column-major layout, or alignment padding bugs that silently corrupt WGSL uniform
        // and vertex buffer reads.
        let mut writer = GpuWriter::with_capacity(96);
        writer
            .put(&Vec3::new(1.0, 2.0, 3.0))
            .pad_bytes(4)
            .put(&Vec4::new(4.0, 5.0, 6.0, 7.0))
            .put(&Mat4::IDENTITY)
            .put(&42_u32)
            .align_to(16);

        let bytes = writer.into_bytes();
        // Tripwire: 12 (Vec3) + 4 (pad) + 16 (Vec4) + 64 (Mat4) + 4 (u32) + 12 (align to 16) = 112 bytes.
        assert_eq!(bytes.len(), 112);
        assert_eq!(&bytes[0..12], pack_gpu_slice(&[1.0_f32, 2.0, 3.0]).as_slice());
        assert_eq!(&bytes[12..16], &[0, 0, 0, 0]);
        assert_eq!(&bytes[16..32], pack_gpu_bytes(&[4.0_f32, 5.0, 6.0, 7.0]).as_slice());
        assert_eq!(&bytes[32..96], pack_gpu_bytes(&Mat4::IDENTITY.to_columns_array()).as_slice());
        assert_eq!(&bytes[96..100], &42_u32.to_le_bytes());
        assert_eq!(&bytes[100..112], &[0; 12]);
    }

    #[test]
    fn packed_vertex_encoders_quantise_and_clamp_endpoints_accurately() {
        // Catches off-by-one scaling, sign inversion, or NaN/out-of-range overflow in packed vertex attribute helpers.
        let mut writer = GpuWriter::new();
        writer
            .put_unorm8x4([-0.5, 0.0, 0.5, 1.5])
            .put_snorm8x4([-1.5, -0.5, 0.5, 1.5])
            .put_unorm16x2([0.0, 1.0])
            .put_snorm16x2([-1.0, 1.0])
            .put_f16x2([1.0, 0.5])
            .put_f16x4([0.25, -2.0, 0.0, f32::NAN]);

        let bytes = writer.into_bytes();
        // Tripwire: 4 + 4 + 4 + 4 + 4 + 8 = 28 bytes.
        assert_eq!(bytes.len(), 28);
        assert_eq!(&bytes[0..4], &[0, 0, 128, 255]);
        assert_eq!(&bytes[4..8], &[(-127_i8).to_le_bytes()[0], (-64_i8).to_le_bytes()[0], 64, 127]);
        assert_eq!(&bytes[8..12], &[0, 0, 0xff, 0xff]);
        let neg_max = (-32_767_i16).to_le_bytes();
        let pos_max = 32_767_i16.to_le_bytes();
        assert_eq!(&bytes[12..16], &[neg_max[0], neg_max[1], pos_max[0], pos_max[1]]);
        assert_eq!(&bytes[16..20], &[0x00, 0x3c, 0x00, 0x38]);
        assert_eq!(&bytes[20..26], &[0x00, 0x34, 0x00, 0xc0, 0x00, 0x00]);
        let nan_bits = u16::from_le_bytes([bytes[26], bytes[27]]);
        assert!(f16_bits_to_f32(nan_bits).is_nan());
    }

    #[test]
    fn f32_to_f16_bits_round_trips_every_non_nan_binary16_bit_pattern() {
        // Catches exponent bias, subnormal shift, or sign-bit errors across all 65,536 binary16 bit patterns, plus
        // round-to-nearest-even ties and overflow to infinity.
        for bits in 0..=u16::MAX {
            let exponent = (bits >> 10) & 0x1f;
            let mantissa = bits & 0x03ff;
            if exponent == 31 && mantissa != 0 {
                continue;
            }
            let decoded = f16_bits_to_f32(bits);
            assert_eq!(f32_to_f16_bits(decoded), bits, "failed round-trip for binary16 {bits:#06x}");
        }

        // Overflow past max finite f16 (65504) saturates to +Inf; subnormal tie at 2^-25 rounds to even (0).
        assert_eq!(f32_to_f16_bits(65_520.0), 0x7c00);
        assert_eq!(f32_to_f16_bits(-65_520.0), 0xfc00);
        assert_eq!(f32_to_f16_bits(f32::from_bits(0x3300_0000)), 0x0000);
        assert_eq!(f32_to_f16_bits(f32::from_bits(0x3300_0001)), 0x0001);
    }
}
