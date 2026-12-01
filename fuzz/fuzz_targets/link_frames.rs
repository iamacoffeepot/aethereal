#![no_main]

use aethereal_link::{Down, Up, read_frame};
use libfuzzer_sys::fuzz_target;

const MOST_FRAME_BYTES: u32 = 16 * 1024;

fuzz_target!(|data: &[u8]| {
    if data.len() > usize::try_from(MOST_FRAME_BYTES).unwrap_or(usize::MAX) {
        return;
    }

    let _ = read_frame::<Up>(data, MOST_FRAME_BYTES);
    let _ = read_frame::<Down>(data, MOST_FRAME_BYTES);
});
