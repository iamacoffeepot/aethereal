use super::*;
use aethereal_ui::markdown::Document;
use core::fmt::Write as _;

#[test]
fn threshold_catches_multiline_over_20_lines_and_minified_over_2048_bytes() {
    // Catches both multi-line code dumps (>20 lines) and single-line minified JSON (>2048 bytes) failing to trigger
    // collapse, while keeping <=20-line / <=2048-byte snippets inline.
    let short_20 = (0..20).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n");
    let over_21 = (0..21).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n");
    let minified_2048 = "a".repeat(2_048);
    let minified_2049 = "a".repeat(2_049);

    assert!(!is_oversized_code(&short_20), "20 lines / short bytes must stay inline");
    assert!(is_oversized_code(&over_21), "21 lines must auto-collapse");
    assert!(!is_oversized_code(&minified_2048), "exactly 2048 bytes / 1 line must stay inline");
    assert!(is_oversized_code(&minified_2049), "2049-byte single-line minified JSON must auto-collapse");
}

#[test]
fn language_pill_and_stats_format_cleanly() {
    // Catches blank fence languages leaving an empty pill or pluralization/KB rounding drifting.
    assert_eq!(language_pill_label("json"), Str::from_static("JSON"));
    assert_eq!(language_pill_label("rust"), Str::from_static("RUST"));
    assert_eq!(language_pill_label(""), Str::from_static("CODE"));
    assert_eq!(format_code_stats(1, 2_560), text!("1 line · 2.5 KB"));
    assert_eq!(format_code_stats(412, 18_842), text!("412 lines · 18.4 KB"));
    assert_eq!(format_code_stats(25, 840), text!("25 lines · 840 B"));
}

#[test]
fn minified_json_splits_into_bounded_display_lines_without_losing_bytes() {
    // Catches a 20 KB single-line JSON dump staying as one un-virtualized row or dropping bytes on UTF-8 boundaries.
    let mut payload = String::from("{");
    for i in 0..400 {
        if i > 0 {
            payload.push(',');
        }
        let _ = write!(payload, "\"key_{i}\":\"value_{i}_日本語\"");
    }
    payload.push('}');
    let shared = Str::from_owned(payload.clone());

    let lines = code_display_lines(&shared);
    let rejoined: String = lines.iter().map(|line| line.text.as_str()).collect();

    assert!(lines.len() > 20, "20 KB single-line JSON must split for windowed scrolling: {}", lines.len());
    assert!(lines.iter().all(|line| line.text.len() <= MAX_DISPLAY_LINE_BYTES));
    assert_eq!(rejoined, payload);
}

#[test]
fn document_detection_and_key_roundtrip_match_blocks() {
    // Catches oversized code detection missing a fenced block interleaved with prose or key packing losing indices.
    let mut md = String::from("Intro paragraph.\n\n```json\n");
    for i in 0..25 {
        let _ = writeln!(md, "  \"item_{i}\": {i},");
    }
    md.push_str("```\n\nClosing paragraph.\n");
    let doc = Document::new(&md);

    assert!(has_oversized_code(&doc.blocks()));
    assert_eq!(unpack_code_block_key(pack_code_block_key(42, 7)), (42, 7));
}
