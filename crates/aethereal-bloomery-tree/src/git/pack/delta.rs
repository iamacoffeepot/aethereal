//! Git's deltas: how an `OFS_DELTA` names its base, and the copy and insert instructions that rebuild an object from
//! its base (ADR-0068).

use super::DeltaError;
use alloc::vec::Vec;

/// The bit of a byte that says another follows, or that an instruction copies.
const HIGH_BIT: u8 = 0x80;
/// The bytes a copy whose size bits are all clear copies.
const DEFAULT_COPY_BYTES: usize = 0x1_0000;

/// The distance back from an `OFS_DELTA` entry to its base, read from the start of `bytes`, and the bytes it takes:
/// none when the bytes end inside it or it overflows.
///
/// Git writes it big-endian in 7-bit groups, adding one to the value before each further group, so no distance has
/// two spellings.
pub(super) fn read_base_distance(bytes: &[u8]) -> Option<(usize, usize)> {
    let mut byte = *bytes.first()?;
    let mut distance = usize::from(byte & !HIGH_BIT);
    let mut read = 1;
    while byte & HIGH_BIT != 0 {
        byte = *bytes.get(read)?;
        read += 1;
        distance = distance.checked_add(1)?.checked_mul(1 << 7)? | usize::from(byte & !HIGH_BIT);
    }
    Some((distance, read))
}

/// The object `delta` builds from `base`: refused when it builds more than `max_target_bytes`.
///
/// A delta is the base's size and the target's, each little-endian in 7-bit groups, then instructions: a byte with
/// its top bit set copies a range of the base, its low 4 bits saying which offset bytes follow and the next 3 which
/// size bytes (a size of zero copying 65536 bytes); a byte from 1 to 127 inserts that many bytes that follow it.
pub(super) fn apply_delta(base: &[u8], delta: &[u8], max_target_bytes: usize) -> Result<Vec<u8>, DeltaError> {
    let mut reader = Reader { bytes: delta, at: 0 };
    let declared_base_bytes = reader.size()?;

    if declared_base_bytes != base.len() {
        return Err(DeltaError::BaseSize { declared_bytes: declared_base_bytes, actual_bytes: base.len() });
    }

    let target_bytes = reader.size()?;

    if target_bytes > max_target_bytes {
        return Err(DeltaError::TargetTooLarge { target_bytes, max_bytes: max_target_bytes });
    }

    let mut target = Vec::with_capacity(target_bytes);
    while let Some(instruction) = reader.next_byte() {
        let piece = match instruction {
            0 => return Err(DeltaError::ZeroInstruction),
            1..=0x7F => reader.take(usize::from(instruction))?,
            _ => copied_range(base, &mut reader, instruction)?,
        };

        // A piece that would pass the declared size is refused before it is written, so no delta grows the target
        // past its bound.
        if piece.len() > target_bytes - target.len() {
            return Err(DeltaError::TargetSize { declared_bytes: target_bytes });
        }

        target.extend_from_slice(piece);
    }

    if target.len() != target_bytes {
        return Err(DeltaError::TargetSize { declared_bytes: target_bytes });
    }

    Ok(target)
}

/// The range of `base` the copy `instruction` names, its offset and size bytes read from `reader`.
fn copied_range<'a>(base: &'a [u8], reader: &mut Reader<'_>, instruction: u8) -> Result<&'a [u8], DeltaError> {
    let start = reader.flagged_bytes(instruction, 4)?;
    let size_bytes = match reader.flagged_bytes(instruction >> 4, 3)? {
        0 => DEFAULT_COPY_BYTES,
        size_bytes => size_bytes,
    };
    start
        .checked_add(size_bytes)
        .and_then(|end| base.get(start..end))
        .ok_or(DeltaError::CopyOutOfBounds { start, size_bytes })
}

/// A cursor over a delta's bytes.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    /// The next byte: none at the end.
    fn next_byte(&mut self) -> Option<u8> {
        let byte = *self.bytes.get(self.at)?;
        self.at += 1;
        Some(byte)
    }

    /// The next `count` bytes.
    fn take(&mut self, count: usize) -> Result<&'a [u8], DeltaError> {
        let piece = self.bytes.get(self.at..self.at + count).ok_or(DeltaError::Truncated)?;
        self.at += count;
        Ok(piece)
    }

    /// A size, little-endian in 7-bit groups, each byte but the last with its top bit set.
    fn size(&mut self) -> Result<usize, DeltaError> {
        let mut size: usize = 0;
        let mut shift = 0;
        loop {
            let byte = self.next_byte().ok_or(DeltaError::Truncated)?;
            let bits = usize::from(byte & !HIGH_BIT);

            // A group shifted past the width of a `usize`, or with bits that fall off the top, is a size none holds.
            let fits = shift < usize::BITS && (bits << shift) >> shift == bits;
            if !fits {
                return Err(DeltaError::SizeOverflow);
            }

            size |= bits << shift;
            shift += 7;

            if byte & HIGH_BIT == 0 {
                return Ok(size);
            }
        }
    }

    /// A little-endian value of up to `count` bytes, byte `k` present only when bit `k` of `flags` is set and zero
    /// otherwise.
    fn flagged_bytes(&mut self, flags: u8, count: u32) -> Result<usize, DeltaError> {
        let mut value = 0;
        for index in 0..count {
            if flags & (1 << index) != 0 {
                let byte = self.next_byte().ok_or(DeltaError::Truncated)?;
                value |= usize::from(byte) << (8 * index);
            }
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    /// A size as a delta writes it.
    fn size(mut value: usize) -> Vec<u8> {
        let mut bytes = Vec::new();
        loop {
            // The low 7 bits always fit a byte.
            let low = u8::try_from(value & 0x7F).unwrap_or_default();
            value >>= 7;

            if value == 0 {
                bytes.push(low);
                return bytes;
            }

            bytes.push(low | HIGH_BIT);
        }
    }

    /// A delta from a base of `base_bytes` to a target of `target_bytes`, with `instructions`.
    fn delta(base_bytes: usize, target_bytes: usize, instructions: &[u8]) -> Vec<u8> {
        [size(base_bytes), size(target_bytes), instructions.to_vec()].concat()
    }

    #[test]
    fn copies_read_every_offset_and_size_byte_their_flags_name() {
        // Catches offset or size bytes read big-endian, a flag mapped to the wrong byte, and an absent byte taken from
        // the stream instead of read as zero.
        let base: Vec<u8> = (0..=255).cycle().take(0x2_0300).collect();
        let instruction = 0x80 | 0x0F | 0x70;
        // Every flag set: offset 0x0101_0203, past the base, is refused naming all four of its bytes.
        let all = delta(base.len(), 4, &[instruction, 0x03, 0x02, 0x01, 0x01, 0x04, 0x00, 0x00]);
        assert_eq!(
            apply_delta(&base, &all, usize::MAX),
            Err(DeltaError::CopyOutOfBounds { start: 0x0101_0203, size_bytes: 4 })
        );

        // Offset bytes 1 and 2 present (0x0102_00 = 0x10200), size byte 0 (3), byte 2 of the size absent.
        let sparse = delta(base.len(), 3, &[0x80 | 0x06 | 0x10, 0x02, 0x01, 0x03]);
        assert_eq!(apply_delta(&base, &sparse, usize::MAX), Ok(base[0x1_0200..0x1_0203].to_vec()));

        // Offset byte 3 alone and size byte 1 alone: offset 0, size 0x0100.
        let high = delta(base.len(), 0x100, &[0x80 | 0x08 | 0x20, 0x00, 0x01]);
        assert_eq!(apply_delta(&base, &high, usize::MAX), Ok(base[..0x100].to_vec()));

        // Size byte 2 alone: 0x01_0000 bytes from offset 0x10.
        let wide = delta(base.len(), 0x1_0000, &[0x80 | 0x01 | 0x40, 0x10, 0x01]);
        assert_eq!(apply_delta(&base, &wide, usize::MAX), Ok(base[0x10..0x1_0010].to_vec()));
    }

    #[test]
    fn a_copy_with_no_size_bytes_copies_65536_bytes() {
        // Catches a size of zero read as an empty copy, which Git never writes, rather than as 0x10000.
        let base: Vec<u8> = (0..=255).cycle().take(0x1_0001).collect();
        let copy = delta(base.len(), 0x1_0000, &[0x80 | 0x01, 0x01]);
        assert_eq!(apply_delta(&base, &copy, usize::MAX), Ok(base[1..].to_vec()));
        let past = delta(base.len(), 0x1_0000, &[0x80 | 0x01, 0x02]);
        assert_eq!(
            apply_delta(&base, &past, usize::MAX),
            Err(DeltaError::CopyOutOfBounds { start: 2, size_bytes: 0x1_0000 })
        );
    }

    #[test]
    fn inserts_and_copies_interleave() {
        // Catches an insert that takes its count byte as data or one byte too few, and a copy after an insert read
        // from the wrong place in the stream.
        let base = b"hello world";
        let edit = delta(base.len(), 13, &[3, b'S', b'a', b'y', 0x80 | 0x01 | 0x10, 5, 6, 4, b'!', b'!', b'!', b'\n']);
        assert_eq!(apply_delta(base, &edit, usize::MAX), Ok(b"Say world!!!\n".to_vec()));
    }

    #[test]
    fn deltas_that_lie_about_sizes_or_hold_reserved_bytes_are_refused() {
        // Catches a delta applied to a base of another size, a target built past or short of its declared size, the
        // reserved instruction 0 read as an empty insert, a cut stream, and a target allowed past its bound.
        let base = b"abc";
        assert_eq!(
            apply_delta(base, &delta(4, 1, &[1, b'x']), usize::MAX),
            Err(DeltaError::BaseSize { declared_bytes: 4, actual_bytes: 3 })
        );
        assert_eq!(
            apply_delta(base, &delta(3, 1, &[2, b'x', b'y']), usize::MAX),
            Err(DeltaError::TargetSize { declared_bytes: 1 })
        );
        assert_eq!(
            apply_delta(base, &delta(3, 3, &[1, b'x']), usize::MAX),
            Err(DeltaError::TargetSize { declared_bytes: 3 })
        );
        assert_eq!(apply_delta(base, &delta(3, 1, &[0]), usize::MAX), Err(DeltaError::ZeroInstruction));
        assert_eq!(apply_delta(base, &delta(3, 2, &[2, b'x']), usize::MAX), Err(DeltaError::Truncated));
        assert_eq!(apply_delta(base, &delta(3, 2, &[0x80 | 0x01]), usize::MAX), Err(DeltaError::Truncated));
        assert_eq!(apply_delta(base, &[0x83], usize::MAX), Err(DeltaError::Truncated));
        assert_eq!(
            apply_delta(base, &delta(3, 1 << 30, &[]), 1 << 20),
            Err(DeltaError::TargetTooLarge { target_bytes: 1 << 30, max_bytes: 1 << 20 })
        );
        let overflowing = vec![0xFF; 11];
        assert_eq!(apply_delta(base, &overflowing, usize::MAX), Err(DeltaError::SizeOverflow));
    }

    #[test]
    fn base_distances_add_one_before_each_further_group() {
        // Tripwire: Git's encoding of distances 127, 128, and 16511. Catches the groups read as plain base-128, which
        // reads 128 as `0x80 0x00` and misplaces every delta's base.
        assert_eq!(read_base_distance(&[0x7F]), Some((127, 1)));
        assert_eq!(read_base_distance(&[0x80, 0x00]), Some((128, 2)));
        assert_eq!(read_base_distance(&[0xFF, 0x7F]), Some((16_511, 2)));
        assert_eq!(read_base_distance(&[0x81, 0x00, 0xAA]), Some((256, 2)));
        assert_eq!(read_base_distance(&[0x80]), None);
        assert_eq!(read_base_distance(&[0xFF; 12]), None);
    }
}
