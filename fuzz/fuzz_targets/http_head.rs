#![no_main]

use libfuzzer_sys::fuzz_target;

const MOST_HEAD_BYTES: u32 = 16 * 1024;

fuzz_target!(|data: &[u8]| {
    aethereal_http::fuzz::parse_heads(data, MOST_HEAD_BYTES);
});
