//! Pure-Rust `#![forbid(unsafe_code)]` RIFF/WAVE PCM & IEEE-float decoder and 4-point cubic Hermite stereo resampler
//! (ADR-0073 §4).

use alloc::vec::Vec;
use core::error::Error;
use core::fmt::{self, Display, Formatter};

/// Maximum supported WAV sample rate in hertz (384 kHz studio DXD ceiling).
pub const MAX_WAV_SAMPLE_RATE_HERTZ: u32 = 384_000;

/// RIFF/WAVE format tag for uncompressed integer PCM.
const FORMAT_TAG_PCM: u16 = 1;

/// RIFF/WAVE format tag for 32-bit IEEE floating-point PCM.
const FORMAT_TAG_IEEE_FLOAT: u16 = 3;

/// RIFF/WAVE format tag for `WAVE_FORMAT_EXTENSIBLE`.
const FORMAT_TAG_EXTENSIBLE: u16 = 0xFFFE;

/// Minimum byte size of a standard RIFF/WAVE file header (`RIFF` + size + `WAVE`).
const RIFF_HEADER_BYTES: usize = 12;

/// Byte size of one RIFF sub-chunk header (`id` + `size`).
const CHUNK_HEADER_BYTES: usize = 8;

/// Minimum byte size of a standard `fmt ` chunk body.
const MIN_FMT_CHUNK_BYTES: usize = 16;

/// Minimum byte size of a `WAVE_FORMAT_EXTENSIBLE` `fmt ` chunk body including the 16-byte subformat GUID.
const MIN_EXTENSIBLE_FMT_BYTES: usize = 40;

/// Byte offset of the 16-byte subformat GUID inside a `WAVE_FORMAT_EXTENSIBLE` `fmt ` chunk body.
const EXTENSIBLE_SUBFORMAT_OFFSET: usize = 24;

/// Decoded stereo `f32` PCM audio at a single sample rate.
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedAudio {
    /// Sample rate in hertz.
    pub sample_rate_hertz: u32,
    /// Left channel samples in approximately `-1.0..=1.0`.
    pub left: Vec<f32>,
    /// Right channel samples in approximately `-1.0..=1.0`.
    pub right: Vec<f32>,
}

impl DecodedAudio {
    /// Number of stereo sample frames available across both channels.
    #[must_use]
    pub fn frame_count(&self) -> usize {
        self.left.len().min(self.right.len())
    }
}

/// Errors returned when decoding RIFF/WAVE audio bytes or building a WAV-backed convolution impulse response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WavDecodeError {
    /// Input does not begin with a valid 12-byte `RIFF`/`WAVE` header.
    InvalidHeader,
    /// A chunk header or payload extends beyond the input slice.
    TruncatedChunk,
    /// No `fmt ` chunk was found in the RIFF stream.
    MissingFormatChunk,
    /// No `data` chunk was found in the RIFF stream.
    MissingDataChunk,
    /// Audio format tag (or extensible subformat tag) is not PCM (`1`) or IEEE float (`3`).
    UnsupportedFormatTag(u16),
    /// Bit depth is unsupported for the declared format tag.
    UnsupportedBitDepth {
        /// Effective RIFF format tag (`1` for PCM, `3` for IEEE float).
        format_tag: u16,
        /// Declared bits per sample.
        bits_per_sample: u16,
    },
    /// Channel count is zero.
    InvalidChannelCount(u16),
    /// Sample rate is zero or exceeds [`MAX_WAV_SAMPLE_RATE_HERTZ`].
    InvalidSampleRate(u32),
    /// Declared `block_align` is smaller than `channels * (bits_per_sample / 8)`.
    InvalidBlockAlign {
        /// Declared frame alignment in bytes.
        block_align: u16,
        /// Minimum valid frame size in bytes.
        expected_min_bytes: u16,
    },
    /// The `data` chunk contained zero complete audio frames.
    EmptyAudio,
    /// Convolution partition size or maximum partition count is invalid.
    InvalidPartitionConfig,
}

impl Display for WavDecodeError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidHeader => write!(formatter, "invalid RIFF/WAVE header"),
            Self::TruncatedChunk => write!(formatter, "truncated RIFF/WAVE chunk"),
            Self::MissingFormatChunk => write!(formatter, "missing WAV fmt chunk"),
            Self::MissingDataChunk => write!(formatter, "missing WAV data chunk"),
            Self::UnsupportedFormatTag(tag) => write!(formatter, "unsupported WAV format tag {tag:#06x}"),
            Self::UnsupportedBitDepth { format_tag, bits_per_sample } => {
                write!(formatter, "unsupported WAV bit depth {bits_per_sample} for format tag {format_tag}")
            }
            Self::InvalidChannelCount(channels) => write!(formatter, "invalid WAV channel count {channels}"),
            Self::InvalidSampleRate(rate) => write!(formatter, "invalid WAV sample rate {rate} Hz"),
            Self::InvalidBlockAlign { block_align, expected_min_bytes } => {
                write!(formatter, "invalid WAV block_align {block_align} (expected at least {expected_min_bytes})")
            }
            Self::EmptyAudio => write!(formatter, "WAV data chunk contains zero frames"),
            Self::InvalidPartitionConfig => write!(formatter, "invalid convolution IR partition configuration"),
        }
    }
}

impl Error for WavDecodeError {}

#[derive(Debug, Clone, Copy)]
enum SampleEncoding {
    Pcm8,
    Pcm16,
    Pcm24,
    Pcm32,
    Float32,
}

impl SampleEncoding {
    const fn bytes_per_sample(self) -> usize {
        match self {
            Self::Pcm8 => 1,
            Self::Pcm16 => 2,
            Self::Pcm24 => 3,
            Self::Pcm32 | Self::Float32 => 4,
        }
    }

    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    fn decode_sample(self, bytes: &[u8]) -> f32 {
        match self {
            Self::Pcm8 => (f32::from(bytes[0]) - 128.0) / 128.0,
            Self::Pcm16 => f32::from(i16::from_le_bytes([bytes[0], bytes[1]])) / 32_768.0,
            Self::Pcm24 => {
                let signed = i32::from_le_bytes([0, bytes[0], bytes[1], bytes[2]]) >> 8;

                (signed as f32) / 8_388_608.0
            }
            Self::Pcm32 => {
                let signed = i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);

                (f64::from(signed) / 2_147_483_648.0) as f32
            }
            Self::Float32 => {
                let sample = f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                if sample.is_finite() {
                    sample
                } else {
                    0.0
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct WavFormat {
    encoding: SampleEncoding,
    channels: u16,
    sample_rate_hertz: u32,
    block_align: u16,
}

/// Decodes a RIFF/WAVE file from `bytes` into stereo `f32` PCM without panicking on truncated or corrupt input.
///
/// Supports integer PCM (8-, 16-, 24-, and 32-bit little-endian), 32-bit IEEE float, and `WAVE_FORMAT_EXTENSIBLE`
/// carrying either subformat. Mono files are duplicated to both channels; files with more than two channels read the
/// first two channels safely. Unrecognized chunks (`JUNK`, `LIST`, `bext`, `smpl`, `cue `, etc.) are skipped.
pub fn decode_wav(bytes: &[u8]) -> Result<DecodedAudio, WavDecodeError> {
    let header_invalid = bytes.len() < RIFF_HEADER_BYTES || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE";
    if header_invalid {
        return Err(WavDecodeError::InvalidHeader);
    }

    let mut format: Option<WavFormat> = None;
    let mut data_slice: Option<&[u8]> = None;
    let mut cursor = RIFF_HEADER_BYTES;

    while cursor < bytes.len() {
        let remaining = bytes.len() - cursor;
        if remaining < CHUNK_HEADER_BYTES {
            return Err(WavDecodeError::TruncatedChunk);
        }

        let chunk_id = &bytes[cursor..cursor + 4];
        let chunk_size = read_u32_le(bytes, cursor + 4) as usize;
        let payload_start = cursor + CHUNK_HEADER_BYTES;
        let Some(payload_end) = payload_start.checked_add(chunk_size) else {
            return Err(WavDecodeError::TruncatedChunk);
        };
        if payload_end > bytes.len() {
            return Err(WavDecodeError::TruncatedChunk);
        }

        let payload = &bytes[payload_start..payload_end];
        if chunk_id == b"fmt " {
            format = Some(parse_fmt_chunk(payload)?);
        } else if chunk_id == b"data" && data_slice.is_none() {
            data_slice = Some(payload);
        }

        // RIFF aligns odd-length chunks to an even byte boundary with one pad byte.
        let pad_bytes = chunk_size & 1;
        cursor = payload_end.saturating_add(pad_bytes).min(bytes.len());
    }

    let format = format.ok_or(WavDecodeError::MissingFormatChunk)?;
    let data = data_slice.ok_or(WavDecodeError::MissingDataChunk)?;

    decode_frames(format, data)
}

#[allow(clippy::cast_possible_truncation)]
fn parse_fmt_chunk(payload: &[u8]) -> Result<WavFormat, WavDecodeError> {
    if payload.len() < MIN_FMT_CHUNK_BYTES {
        return Err(WavDecodeError::TruncatedChunk);
    }

    let raw_tag = read_u16_le(payload, 0);
    let channels = read_u16_le(payload, 2);
    let sample_rate_hertz = read_u32_le(payload, 4);
    let block_align = read_u16_le(payload, 12);
    let bits_per_sample = read_u16_le(payload, 14);

    if channels == 0 {
        return Err(WavDecodeError::InvalidChannelCount(0));
    }

    let rate_invalid = sample_rate_hertz == 0 || sample_rate_hertz > MAX_WAV_SAMPLE_RATE_HERTZ;
    if rate_invalid {
        return Err(WavDecodeError::InvalidSampleRate(sample_rate_hertz));
    }

    let effective_tag = resolve_format_tag(raw_tag, payload)?;
    let encoding = resolve_encoding(effective_tag, bits_per_sample)?;
    let bytes_per_sample = encoding.bytes_per_sample() as u16;
    let min_block_align = channels.checked_mul(bytes_per_sample);

    let align_invalid = min_block_align.is_none_or(|min_bytes| block_align == 0 || block_align < min_bytes);
    if align_invalid {
        let expected_min_bytes = min_block_align.unwrap_or(u16::MAX);
        return Err(WavDecodeError::InvalidBlockAlign { block_align, expected_min_bytes });
    }

    Ok(WavFormat { encoding, channels, sample_rate_hertz, block_align })
}

fn resolve_format_tag(raw_tag: u16, payload: &[u8]) -> Result<u16, WavDecodeError> {
    match raw_tag {
        FORMAT_TAG_PCM | FORMAT_TAG_IEEE_FLOAT => Ok(raw_tag),
        FORMAT_TAG_EXTENSIBLE => {
            if payload.len() < MIN_EXTENSIBLE_FMT_BYTES {
                return Err(WavDecodeError::TruncatedChunk);
            }

            let subformat_tag = read_u16_le(payload, EXTENSIBLE_SUBFORMAT_OFFSET);
            let supported = subformat_tag == FORMAT_TAG_PCM || subformat_tag == FORMAT_TAG_IEEE_FLOAT;
            if supported {
                Ok(subformat_tag)
            } else {
                Err(WavDecodeError::UnsupportedFormatTag(subformat_tag))
            }
        }
        other => Err(WavDecodeError::UnsupportedFormatTag(other)),
    }
}

const fn resolve_encoding(format_tag: u16, bits_per_sample: u16) -> Result<SampleEncoding, WavDecodeError> {
    match (format_tag, bits_per_sample) {
        (FORMAT_TAG_PCM, 8) => Ok(SampleEncoding::Pcm8),
        (FORMAT_TAG_PCM, 16) => Ok(SampleEncoding::Pcm16),
        (FORMAT_TAG_PCM, 24) => Ok(SampleEncoding::Pcm24),
        (FORMAT_TAG_PCM, 32) => Ok(SampleEncoding::Pcm32),
        (FORMAT_TAG_IEEE_FLOAT, 32) => Ok(SampleEncoding::Float32),
        _ => Err(WavDecodeError::UnsupportedBitDepth { format_tag, bits_per_sample }),
    }
}

fn decode_frames(format: WavFormat, data: &[u8]) -> Result<DecodedAudio, WavDecodeError> {
    let frame_bytes = usize::from(format.block_align);
    let frame_count = data.len() / frame_bytes;
    if frame_count == 0 {
        return Err(WavDecodeError::EmptyAudio);
    }

    let sample_bytes = format.encoding.bytes_per_sample();
    let mut left = Vec::with_capacity(frame_count);
    let mut right = Vec::with_capacity(frame_count);

    for frame_index in 0..frame_count {
        let offset = frame_index * frame_bytes;
        let left_sample = format.encoding.decode_sample(&data[offset..offset + sample_bytes]);
        let right_sample = if format.channels == 1 {
            left_sample
        } else {
            let right_offset = offset + sample_bytes;
            format.encoding.decode_sample(&data[right_offset..right_offset + sample_bytes])
        };
        left.push(left_sample);
        right.push(right_sample);
    }

    Ok(DecodedAudio { sample_rate_hertz: format.sample_rate_hertz, left, right })
}

/// Resamples `audio` to `target_sample_rate_hertz` using 4-point cubic Hermite (Catmull-Rom) interpolation with
/// clamped boundary indexing.
///
/// Clones `audio` unchanged when the sample rate already matches or when the audio is empty.
#[must_use]
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn resample_stereo(audio: &DecodedAudio, target_sample_rate_hertz: u32) -> DecodedAudio {
    let source_frames = audio.frame_count();
    let passthrough = audio.sample_rate_hertz == target_sample_rate_hertz
        || target_sample_rate_hertz == 0
        || audio.sample_rate_hertz == 0
        || source_frames == 0;
    if passthrough {
        return audio.clone();
    }

    let source_rate = f64::from(audio.sample_rate_hertz);
    let target_rate = f64::from(target_sample_rate_hertz);
    let ratio = source_rate / target_rate;
    let target_frames = ((source_frames as f64) * target_rate / source_rate).round().max(1.0) as usize;
    let last_index = source_frames - 1;

    let mut left = Vec::with_capacity(target_frames);
    let mut right = Vec::with_capacity(target_frames);

    for out_index in 0..target_frames {
        let source_position = (out_index as f64) * ratio;
        let floor_pos = source_position.floor();
        let base_index = (floor_pos as usize).min(last_index);
        let frac = (source_position - floor_pos) as f32;

        let i0 = base_index.saturating_sub(1);
        let i1 = base_index;
        let i2 = (base_index + 1).min(last_index);
        let i3 = (base_index + 2).min(last_index);

        left.push(cubic_hermite(audio.left[i0], audio.left[i1], audio.left[i2], audio.left[i3], frac));
        right.push(cubic_hermite(audio.right[i0], audio.right[i1], audio.right[i2], audio.right[i3], frac));
    }

    DecodedAudio { sample_rate_hertz: target_sample_rate_hertz, left, right }
}

/// Evaluates 4-point cubic Hermite (Catmull-Rom) interpolation between `y1` and `y2` at fractional offset `frac`.
#[inline]
#[must_use]
pub fn cubic_hermite(y0: f32, y1: f32, y2: f32, y3: f32, frac: f32) -> f32 {
    let c0 = y1;
    let c1 = 0.5 * (y2 - y0);
    let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
    let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);

    ((c3 * frac + c2) * frac + c1) * frac + c0
}

#[inline]
fn read_u16_le(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

#[inline]
fn read_u32_le(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([bytes[offset], bytes[offset + 1], bytes[offset + 2], bytes[offset + 3]])
}
