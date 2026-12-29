//! Numbers written a column at a time, so that like stands beside like and a file of them packs small.

/// Writes `values` as `BYTES` bytes each: how far each is from the one before it, folded so that a little less is as
/// small as a little more, all of their lowest bytes first and their highest last.
pub fn write<const BYTES: usize>(values: impl Iterator<Item = u32>, out: &mut Vec<u8>) {
    let mut last = 0;
    let steps: Vec<u32> = values
        .map(|value| {
            let step = fold::<BYTES>(value.wrapping_sub(last));
            last = value;
            step
        })
        .collect();
    for place in 0..BYTES {
        out.extend(steps.iter().map(|step| step.to_le_bytes()[place]));
    }
}

/// Reads the next `count` numbers that [`write()`] wrote from the front of `bytes`, or nothing where there are not as
/// many.
pub fn read<const BYTES: usize>(bytes: &mut &[u8], count: usize) -> Option<Vec<u32>> {
    let (column, rest) = bytes.split_at_checked(count.checked_mul(BYTES)?)?;
    *bytes = rest;

    let mut last = 0_u32;
    let values = (0..count).map(|row| {
        let mut step = [0; 4];
        for (place, byte) in step.iter_mut().take(BYTES).enumerate() {
            *byte = column[place * count + row];
        }
        last = last.wrapping_add(unfold(u32::from_le_bytes(step))) & (u32::MAX >> spare::<BYTES>());
        last
    });
    Some(values.collect())
}

/// The bits of a `u32` that a number of `BYTES` bytes has no use for.
const fn spare<const BYTES: usize>() -> usize {
    32 - 8 * BYTES
}

fn fold<const BYTES: usize>(step: u32) -> u32 {
    let step = (step << spare::<BYTES>()).cast_signed();
    ((step << 1) ^ (step >> 31)).cast_unsigned() >> spare::<BYTES>()
}

const fn unfold(folded: u32) -> u32 {
    (folded >> 1) ^ (folded & 1).wrapping_neg()
}
