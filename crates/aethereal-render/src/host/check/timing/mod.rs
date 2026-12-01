//! Host-side GPU timestamp conversion (ADR-0021).

#[cfg(test)]
mod tests;

/// The nanoseconds of each pass, from `stamps`, the timestamps the GPU resolved: a pass's beginning and its end after
/// each other, each eight bytes in the GPU's order of bytes, little-endian, and each tick `period` nanoseconds. A pass
/// whose end reads before its beginning, as a GPU's counter may when it is reset between them, took none.
pub fn passes(stamps: &[u8], period: f32) -> Vec<u64> {
    let ticks: Vec<u64> = stamps
        .chunks_exact(8)
        .map(|stamp| stamp.iter().rev().fold(0, |ticks, byte| (ticks << 8) | u64::from(*byte)))
        .collect();

    ticks.chunks_exact(2).map(|pass| nanos(pass[1].saturating_sub(pass[0]), period)).collect()
}

/// The nanoseconds of `ticked` ticks of `period` nanoseconds each.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a pass's ticks are far within a float's whole numbers, and nanoseconds past a u64 saturate"
)]
fn nanos(ticked: u64, period: f32) -> u64 {
    (ticked as f64 * f64::from(period)) as u64
}
