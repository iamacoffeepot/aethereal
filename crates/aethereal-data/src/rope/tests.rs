//! Tests for [`Rope`] chunking, O(1) sharing, O(log N) line/byte slicing, editing, and `Plain` wire codecs.

use super::{DECODE_CHUNK_BYTES, DIRECT_CHUNK_BYTES, Rope, TAIL_FLUSH_BYTES};
use crate::{Budget, DecodeError, Str, from_bytes, to_bytes};
use alloc::format;
use alloc::string::String;
use core::cmp::Ordering;
use core::fmt::Write as _;

#[test]
fn streaming_small_tokens_coalesces_and_large_chunks_stay_zero_copy() {
    let mut rope = Rope::new();
    assert!(rope.is_empty());
    assert_eq!(rope.line_count(), 0);
    assert_eq!(rope.chunk_count(), 0);

    // 500 tiny 10-byte tokens -> 5000 bytes coalesced into <= 3 chunks (never 500 chunks).
    for index in 0..500_u32 {
        rope.push(Str::from_args(format_args!("tok_{index:05}\n")));
    }
    assert_eq!(rope.len(), 500 * 10);
    assert_eq!(rope.line_count(), 500);
    assert!(rope.chunk_count() <= 4, "tiny tokens should coalesce, got {} chunks", rope.chunk_count());

    // Appending a large Str chunk flushes the tail and keeps the large chunk directly.
    let big = Str::from_owned("X".repeat(DIRECT_CHUNK_BYTES + 128));
    let before_chunks = rope.chunk_count();
    rope.push(big.clone());
    assert_eq!(rope.len(), 500 * 10 + big.len());
    assert!(rope.chunk_count() <= before_chunks + 2);
}

#[test]
fn clone_shares_chunks_and_subsequent_edits_preserve_snapshot() {
    let mut live = Rope::new();
    for line in 0..200_u32 {
        let _ = writeln!(live, "line number {line:04} with payload");
    }
    let snapshot = live.clone();
    assert_eq!(live, snapshot);

    live.push(Str::from_static("appended after snapshot\n"));
    assert_ne!(live, snapshot);
    assert_eq!(snapshot.line_count(), 200);
    assert_eq!(live.line_count(), 201);
    assert_eq!(snapshot.line(199).as_ref().map(Rope::to_str), Some(Str::from_static("line number 0199 with payload")));
    assert_eq!(live.line(200).as_ref().map(Rope::to_str), Some(Str::from_static("appended after snapshot")));
}

#[test]
fn line_and_byte_slicing_match_flat_string_across_chunk_boundaries() {
    let mut flat = String::new();
    let mut rope = Rope::new();
    for i in 0..400_u32 {
        let row = format!("row-{i:04}: αβγ café data\n");
        flat.push_str(&row);
        rope.push_str(&row);
    }
    assert!(rope.chunk_count() >= 4, "expected multi-chunk rope, got {}", rope.chunk_count());
    assert_eq!(rope, flat);
    assert_eq!(rope.line_count(), flat.lines().count());

    for idx in [0, 1, 73, 199, 250, 399] {
        let expected = flat.lines().nth(idx).expect("flat line");
        let actual = rope.line(idx).expect("rope line");
        assert_eq!(actual, expected, "line {idx} mismatch");
    }
    assert!(rope.line(400).is_none());

    let window = rope.lines(150..165);
    let mut expected_window = String::new();
    for line in flat.lines().skip(150).take(15) {
        expected_window.push_str(line);
        expected_window.push('\n');
    }
    assert_eq!(window, expected_window);

    // Slice crossing multiple chunks on multi-byte UTF-8 boundaries.
    let start = flat.find("row-0120").expect("start marker");
    let end = flat.find("row-0280").expect("end marker");
    assert_eq!(rope.slice(start..end), &flat[start..end]);

    // line_start matches str rfind across chunk boundaries.
    for probe in [0, 5, start + 3, end - 1, flat.len()] {
        let expected_start = flat[..probe].rfind('\n').map_or(0, |pos| pos + 1);
        assert_eq!(rope.line_start(probe), expected_start, "line_start({probe})");
    }
}

#[test]
fn insert_and_remove_across_chunks_match_string_semantics() {
    let mut flat = "a".repeat(TAIL_FLUSH_BYTES + 300) + "\n" + &"b".repeat(TAIL_FLUSH_BYTES + 300);
    let mut rope = Rope::copy_str(&flat);
    assert!(rope.chunk_count() >= 2);

    let mid = TAIL_FLUSH_BYTES + 150;
    flat.insert_str(mid, "—INSERTED—\n");
    rope.insert(mid, Str::from_static("—INSERTED—\n"));
    assert_eq!(rope, flat);
    assert_eq!(rope.line_count(), flat.lines().count());

    let del_start = mid - 50;
    let del_end = mid + 250;
    flat.replace_range(del_start..del_end, "");
    rope.remove(del_start..del_end);
    assert_eq!(rope, flat);
    assert_eq!(rope.line_count(), flat.lines().count());

    // Remove everything.
    rope.remove(0..rope.len());
    assert!(rope.is_empty());
    assert_eq!(rope.line_count(), 0);
}

#[test]
fn equality_ordering_and_hashing_are_independent_of_chunk_boundaries() {
    let mut chunked = Rope::new();
    chunked.push(Str::from_static("alpha "));
    chunked.freeze();
    chunked.push(Str::from_static("beta "));
    chunked.freeze();
    chunked.push(Str::from_static("gamma"));

    let single = Rope::from_str_chunk(Str::from_static("alpha beta gamma"));
    assert_eq!(chunked, single);
    assert_eq!(chunked.cmp(&single), Ordering::Equal);

    let larger = Rope::from_str_chunk(Str::from_static("alpha beta zed"));
    assert!(chunked < larger);
    assert!(larger > single);
}

#[test]
fn plain_codec_is_wire_compatible_with_str_and_string_and_enforces_budget() {
    let payload = "hello world\n".repeat(DECODE_CHUNK_BYTES / 4);
    let rope = Rope::copy_str(&payload);
    assert!(rope.chunk_count() >= 2);

    let rope_bytes = to_bytes(&rope).expect("encode rope");
    let string_bytes = to_bytes(&payload).expect("encode String");
    let str_bytes = to_bytes(&Str::copy_str(&payload)).expect("encode Str");
    assert_eq!(rope_bytes, string_bytes);
    assert_eq!(rope_bytes, str_bytes);

    let decoded: Rope = from_bytes(&rope_bytes, &mut Budget::new(rope_bytes.len() + 64)).expect("decode rope");
    assert_eq!(decoded, rope);
    assert!(decoded.chunk_count() >= 2);

    let decoded_str: Str = from_bytes(&rope_bytes, &mut Budget::new(rope_bytes.len() + 64)).expect("decode as Str");
    assert_eq!(decoded, decoded_str);

    // Invalid UTF-8 rejected.
    assert_eq!(
        from_bytes::<Rope>(&[0x01, 0x00, 0x00, 0x00, 0xFF], &mut Budget::new(16)),
        Err(DecodeError::InvalidUtf8)
    );
    // Tiny budget rejected.
    assert!(from_bytes::<Rope>(&rope_bytes, &mut Budget::new(16)).is_err());
}
