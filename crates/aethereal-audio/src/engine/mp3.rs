//! Pure-Rust constant-bitrate MPEG-1 Layer III (MP3) encoder wrapper for offline bounce (ADR-0073 §3).

use crate::engine::offline::quantize_pcm16;
use crate::mail::Mp3Bitrate;
use alloc::boxed::Box;
use alloc::vec::Vec;
use audio2mp3_core::{Bitrate, EncoderConfig, Error as CodecError, Mp3Encoder};
use core::error::Error;
use core::fmt;

/// Why offline MPEG-1 Layer III encoding failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mp3EncodeError {
    /// Sample rate is outside the MPEG-1 Layer III set (`32_000`, `44_100`, or `48_000` hertz).
    UnsupportedSampleRate {
        /// Rejected sample rate in hertz.
        sample_rate_hertz: u32,
    },
    /// Underlying MP3 encoder rejected the input or buffer layout.
    EncoderFailed(CodecError),
}

impl fmt::Display for Mp3EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedSampleRate { sample_rate_hertz } => {
                write!(f, "MP3 encoding requires 32000, 44100, or 48000 hertz, got {sample_rate_hertz}")
            }
            Self::EncoderFailed(error) => write!(f, "MP3 encoder error: {error}"),
        }
    }
}

impl Error for Mp3EncodeError {}

/// Returns whether `sample_rate_hertz` is valid for MPEG-1 Layer III encoding.
#[must_use]
pub fn is_supported_mp3_sample_rate(sample_rate_hertz: u32) -> bool {
    matches!(sample_rate_hertz, 32_000 | 44_100 | 48_000)
}

#[inline(never)]
fn new_boxed_encoder(config: EncoderConfig) -> Result<Box<Mp3Encoder>, Mp3EncodeError> {
    match Mp3Encoder::new(config) {
        Ok(encoder) => Ok(Box::new(encoder)),
        Err(error) => Err(Mp3EncodeError::EncoderFailed(error)),
    }
}

/// Encodes stereo interleaved `f32` samples (`[-1.0, 1.0]`) into a constant-bitrate MPEG-1 Layer III (MP3) stream with
/// a CBR `Info` header frame for accurate duration and gapless playback metadata.
pub fn encode_mp3(
    interleaved_stereo: &[f32],
    sample_rate_hertz: u32,
    bitrate: Mp3Bitrate,
) -> Result<Vec<u8>, Mp3EncodeError> {
    if !is_supported_mp3_sample_rate(sample_rate_hertz) {
        return Err(Mp3EncodeError::UnsupportedSampleRate { sample_rate_hertz });
    }

    let codec_bitrate = match bitrate {
        Mp3Bitrate::Kilobits128 => Bitrate::Kbps128,
        Mp3Bitrate::Kilobits192 => Bitrate::Kbps192,
        Mp3Bitrate::Kilobits256 => Bitrate::Kbps256,
        Mp3Bitrate::Kilobits320 => Bitrate::Kbps320,
    };
    let config = EncoderConfig { sample_rate: sample_rate_hertz, channels: 2, bitrate: codec_bitrate };
    let mut encoder = new_boxed_encoder(config)?;
    encoder.enable_info_frame().map_err(Mp3EncodeError::EncoderFailed)?;

    let sample_count = interleaved_stereo.len() & !1;
    let mut pcm_i16 = Vec::with_capacity(sample_count);
    for &sample in &interleaved_stereo[..sample_count] {
        pcm_i16.push(quantize_pcm16(sample));
    }

    let mut out = Vec::new();
    encoder.encode(&pcm_i16, &mut out).map_err(Mp3EncodeError::EncoderFailed)?;
    encoder.flush(&mut out).map_err(Mp3EncodeError::EncoderFailed)?;

    let info_size = encoder.info_frame_size();
    if info_size > 0 && out.len() >= info_size {
        encoder.info_frame_into(&mut out[..info_size]).map_err(Mp3EncodeError::EncoderFailed)?;
    }

    Ok(out)
}
