//! Plain bytes written in a constant, where nothing allocates: what a build writes a custom section of its module from
//! (ADR-0002, ADR-0054, ADR-0064).
//!
//! Each writer puts its value at `at` in `out` as far as `out` has room, and answers with where what follows it goes,
//! so a section is written twice: into an empty slice, to learn its length, then into an array of that length.

pub mod schema;
#[cfg(test)]
mod tests;

/// Writes `bytes` at `at`, when `out` has room, and answers with where what follows them goes.
#[must_use]
pub const fn put(out: &mut [u8], at: usize, bytes: &[u8]) -> usize {
    let fits = out.len() >= at + bytes.len();
    if fits {
        let mut index = 0;
        while index < bytes.len() {
            out[at + index] = bytes[index];
            index += 1;
        }
    }

    at + bytes.len()
}

/// Writes a count or a selector: an unsigned 32-bit number, little-endian (ADR-0002).
///
/// # Panics
///
/// Panics, stopping the build, when `count` is more than a `u32` holds.
#[must_use]
pub const fn count(out: &mut [u8], at: usize, count: usize) -> usize {
    assert!(count <= u32::MAX as usize, "a section counts less than u32::MAX of anything");
    #[allow(clippy::cast_possible_truncation, reason = "the count was checked to fit")]
    put(out, at, &(count as u32).to_le_bytes())
}

/// Writes an unsigned 32-bit number, little-endian (ADR-0002).
#[must_use]
pub const fn number(out: &mut [u8], at: usize, number: u32) -> usize {
    put(out, at, &number.to_le_bytes())
}

/// Writes text: a count, then that many bytes of UTF-8 (ADR-0002).
#[must_use]
pub const fn text(out: &mut [u8], at: usize, text: &str) -> usize {
    let bytes = text.as_bytes();
    let at = count(out, at, bytes.len());

    put(out, at, bytes)
}

/// Whether `one` and `other` are the same text, compared where a constant is made: a declaration checked as its
/// program is built.
#[must_use]
pub const fn same_text(one: &str, other: &str) -> bool {
    let (one, other) = (one.as_bytes(), other.as_bytes());
    if one.len() != other.len() {
        return false;
    }
    let mut index = 0;
    while index < one.len() {
        if one[index] != other[index] {
            return false;
        }
        index += 1;
    }

    true
}
