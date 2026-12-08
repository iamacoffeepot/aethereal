//! Reading checked text from plain bytes.

use aethereal_data::{Boundary, BoundedStr, Decode, DecodeError, Reader, Str};

/// Reads text of at most `N` bytes for the type `name`, refusing a longer count with `too_long` before any byte is
/// taken, so overlong text is refused as the type's own rule whatever it holds.
pub fn read_bounded<B: Boundary, const N: usize>(
    input: &mut Reader<'_, B>,
    name: &'static str,
    too_long: &'static str,
) -> Result<BoundedStr<N>, DecodeError> {
    let count = input.input().first_chunk::<4>().map_or(0, |count| u32::from_le_bytes(*count));
    if count as usize > N {
        return Err(DecodeError::Refused { name, rule: too_long });
    }

    BoundedStr::<N>::decode(input)
}

/// `text`, already checked to fit `N` bytes, held as a `BoundedStr<N>`.
///
/// `BoundedStr` offers no way to narrow or widen a bound without checking the length again, so the check that cannot
/// fail is made here, once.
pub fn fitted<const N: usize>(text: Str) -> BoundedStr<N> {
    BoundedStr::new(text)
        .unwrap_or_else(|refused| unreachable!("text of {} bytes was checked to fit {N} bytes", refused.length()))
}
