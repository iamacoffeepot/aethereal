//! Strict host-side image validation for `read_artifact_image` (Bloomery ADR-0006 Phase 3).
//!
//! Ensures blind `VisualGate` evaluators can only ever inspect real PNG, JPEG, or WebP images fetched by content
//! `Digest` from the project `Journal` — rejecting source files, prose, corrupted headers, and oversized blobs.

use aethereal_bloomery_llm::MediaType;
use aethereal_data::{Str, text};
use aethereal_ui::pixels::Pixels;

/// Hard upper bound on a single visual artifact blob served by `read_artifact_image` (8 MiB).
pub const MAX_ARTIFACT_IMAGE_BYTES: usize = 8 << 20;

/// Maximum single image edge dimension accepted by `read_artifact_image` in pixels.
pub const MAX_ARTIFACT_IMAGE_DIMENSION_PIXELS: u32 = 16_384;

const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";
const JPEG_MAGIC: &[u8] = &[0xff, 0xd8, 0xff];
const RIFF_MAGIC: &[u8] = b"RIFF";
const WEBP_MAGIC: &[u8] = b"WEBP";

/// Validated image header metadata extracted from a `Journal` [`Blob`](aethereal_bloomery_journal::Blob).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ValidatedImage {
    /// Detected MIME media type (`ImagePng`, `ImageJpeg`, or `ImageWebp`).
    pub media_type: MediaType,
    /// Decoded image width in pixels.
    pub width_pixels: u32,
    /// Decoded image height in pixels.
    pub height_pixels: u32,
}

/// Validates that `bytes` is a real, bounded PNG, JPEG, or WebP image and returns its media type and dimensions.
pub fn validate_artifact_image(bytes: &[u8]) -> Result<ValidatedImage, Str> {
    if bytes.is_empty() {
        return Err(Str::from_static("artifact image blob is empty"));
    }
    if bytes.len() > MAX_ARTIFACT_IMAGE_BYTES {
        return Err(text!(
            "artifact image blob exceeds maximum cap of {} bytes (got {} bytes)",
            MAX_ARTIFACT_IMAGE_BYTES,
            bytes.len()
        ));
    }

    if bytes.starts_with(PNG_MAGIC) {
        let decoded = Pixels::decode(bytes).map_err(|error| text!("invalid PNG artifact image: {error:?}"))?;
        let (width_pixels, height_pixels) = decoded.size();
        check_dimensions(width_pixels, height_pixels)?;
        return Ok(ValidatedImage { media_type: MediaType::ImagePng, width_pixels, height_pixels });
    }

    if bytes.starts_with(JPEG_MAGIC) {
        let decoded = Pixels::decode(bytes).map_err(|error| text!("invalid JPEG artifact image: {error:?}"))?;
        let (width_pixels, height_pixels) = decoded.size();
        check_dimensions(width_pixels, height_pixels)?;
        return Ok(ValidatedImage { media_type: MediaType::ImageJpeg, width_pixels, height_pixels });
    }

    if bytes.len() >= 12 && &bytes[0..4] == RIFF_MAGIC && &bytes[8..12] == WEBP_MAGIC {
        let (width_pixels, height_pixels) = parse_webp_dimensions(bytes)?;
        check_dimensions(width_pixels, height_pixels)?;
        return Ok(ValidatedImage { media_type: MediaType::ImageWebp, width_pixels, height_pixels });
    }

    Err(Str::from_static("artifact blob is not a supported PNG, JPEG, or WebP image"))
}

fn check_dimensions(width_pixels: u32, height_pixels: u32) -> Result<(), Str> {
    let valid_width = (1..=MAX_ARTIFACT_IMAGE_DIMENSION_PIXELS).contains(&width_pixels);
    let valid_height = (1..=MAX_ARTIFACT_IMAGE_DIMENSION_PIXELS).contains(&height_pixels);
    if !valid_width || !valid_height {
        return Err(text!(
            "artifact image dimensions {}x{} exceed allowed bounds (1..={})",
            width_pixels,
            height_pixels,
            MAX_ARTIFACT_IMAGE_DIMENSION_PIXELS
        ));
    }
    Ok(())
}

/// Parses `(width_pixels, height_pixels)` from a RIFF/WEBP container (`VP8 `, `VP8L`, or `VP8X` bitstream).
fn parse_webp_dimensions(bytes: &[u8]) -> Result<(u32, u32), Str> {
    if bytes.len() < 20 {
        return Err(Str::from_static("truncated WebP artifact header"));
    }
    let declared_riff_bytes = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    let declared_total_bytes = usize::try_from(declared_riff_bytes).unwrap_or(usize::MAX).saturating_add(8);
    if declared_total_bytes > bytes.len() {
        return Err(Str::from_static("truncated WebP RIFF container"));
    }

    let chunk = &bytes[12..16];
    let chunk_size = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let chunk_end = 20usize.saturating_add(usize::try_from(chunk_size).unwrap_or(usize::MAX));
    if chunk_end > bytes.len() {
        return Err(Str::from_static("truncated WebP image chunk"));
    }

    match chunk {
        b"VP8 " => {
            if bytes.len() < 30 {
                return Err(Str::from_static("truncated VP8 WebP keyframe header"));
            }
            let is_keyframe = (bytes[20] & 0x01) == 0;
            let sync_ok = bytes[23] == 0x9d && bytes[24] == 0x01 && bytes[25] == 0x2a;
            if !is_keyframe || !sync_ok {
                return Err(Str::from_static("invalid VP8 WebP keyframe sync code"));
            }
            let width = u32::from(u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3fff);
            let height = u32::from(u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3fff);
            Ok((width, height))
        }
        b"VP8L" => {
            if bytes.len() < 25 || bytes[20] != 0x2f {
                return Err(Str::from_static("invalid VP8L WebP lossless signature"));
            }
            let bits = u32::from_le_bytes([bytes[21], bytes[22], bytes[23], bytes[24]]);
            let width = (bits & 0x3fff).saturating_add(1);
            let height = ((bits >> 14) & 0x3fff).saturating_add(1);
            Ok((width, height))
        }
        b"VP8X" => {
            if bytes.len() < 30 {
                return Err(Str::from_static("truncated VP8X WebP extended header"));
            }
            let width =
                (u32::from(bytes[24]) | (u32::from(bytes[25]) << 8) | (u32::from(bytes[26]) << 16)).saturating_add(1);
            let height =
                (u32::from(bytes[27]) | (u32::from(bytes[28]) << 8) | (u32::from(bytes[29]) << 16)).saturating_add(1);
            Ok((width, height))
        }
        _ => Err(Str::from_static("unsupported WebP chunk format")),
    }
}
