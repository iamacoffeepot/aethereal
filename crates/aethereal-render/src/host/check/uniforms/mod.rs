//! Host-side uniform buffer validation (ADR-0021).

#[cfg(test)]
mod tests;

use crate::uniforms::UniformsRefused;

/// Checks uniforms before they are made: that their bytes are whole words, and as many as the GPU binds in one block,
/// the `most`. Answers their size.
///
/// # Errors
///
/// Why they would not be made as asked.
pub fn check(bytes: &[u8], most: u64) -> Result<u32, UniformsRefused> {
    let size = bytes.len() as u64;
    let bound = size > 0 && size.is_multiple_of(4) && size <= most;
    let (true, Ok(sized)) = (bound, u32::try_from(size)) else {
        return Err(UniformsRefused::Size { bytes: size, most });
    };

    Ok(sized)
}

/// Whether `bytes` written from the byte `first` lie inside uniforms of `size` bytes, on whole words, as the GPU
/// writes a buffer.
pub fn writes(size: u32, first: u32, bytes: u64) -> bool {
    let end = u64::from(first) + bytes;
    let inside = end <= u64::from(size);
    let aligned = first.is_multiple_of(4) && bytes.is_multiple_of(4);

    inside && aligned
}
