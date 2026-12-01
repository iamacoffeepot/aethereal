//! Host-side storage buffer validation and indirect-argument sizing (ADR-0021).

#[cfg(test)]
mod tests;

use crate::storage::StorageRefused;

/// Checks storage of `size` bytes before it is made: that they are whole words, and as many as the GPU binds as one
/// storage buffer, the `most`. Answers its size.
///
/// # Errors
///
/// Why it would not be made as asked.
pub fn check(size: u64, most: u64) -> Result<u64, StorageRefused> {
    let bound = size > 0 && size.is_multiple_of(4) && size <= most;
    if !bound {
        return Err(StorageRefused::Size { bytes: size, most });
    }

    Ok(size)
}

/// The bytes a draw reads its counts from, five words: its index count, instance count, first index, base vertex,
/// and first instance (ADR-0026).
pub const DRAW_ARGUMENTS: u64 = 20;

/// The bytes a dispatch reads its counts from, three words: its workgroups along each dimension (ADR-0026).
pub const DISPATCH_ARGUMENTS: u64 = 12;

/// Whether `bytes` from the byte `first` lie inside storage of `size` bytes, on whole words, as the GPU writes a
/// buffer and reads a draw's or a dispatch's arguments from one.
pub fn fits(size: u64, first: u64, bytes: u64) -> bool {
    let inside = first.checked_add(bytes).is_some_and(|end| end <= size);
    let aligned = first.is_multiple_of(4) && bytes.is_multiple_of(4);

    inside && aligned
}
