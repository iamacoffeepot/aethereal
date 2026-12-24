//! Tests for `Str`: where its text is kept, what shares it, and its bytes.

use super::{INLINE, Repr, Str};
use crate::{Budget, DecodeError, FixedStr, from_bytes, to_bytes};
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::hash::BuildHasher;
use std::collections::HashMap;
use std::hash::RandomState;

/// Where `text` is kept, named.
fn storage(text: &Str) -> &'static str {
    match text.0 {
        Repr::Static(_) => "static",
        Repr::Inline(_) => "inline",
        Repr::Shared(_) => "shared",
        Repr::Sliced { .. } => "sliced",
    }
}

/// Whether `part`'s text lies in the bytes of `whole`'s.
fn points_into(part: &Str, whole: &Str) -> bool {
    let start = whole.as_ptr() as usize;
    let at = part.as_ptr() as usize;
    at >= start && at + part.len() <= start + whole.len()
}

/// The same text kept each way a `Str` keeps it.
fn every_storage(text: &'static str) -> [Str; 4] {
    let padded = Str::from_owned(alloc::format!("{text}{}", "-".repeat(INLINE + 1)));
    let sliced = padded.slice(0..text.len());
    let shared = Str(Repr::Shared(text.into()));
    let inline = Str(Repr::Inline(FixedStr::from_static(text)));
    [Str::from_static(text), inline, shared, sliced]
}

#[test]
fn a_str_is_four_words() {
    // Tripwire: a variant grown past three words and a tag, so every retained run and text node grows with it.
    #[cfg(target_pointer_width = "64")]
    assert_eq!(size_of::<Str>(), 32);
    assert_eq!(size_of::<Option<Str>>(), size_of::<Str>());
}

#[test]
fn constructors_keep_short_text_inline_and_long_text_shared() {
    // Catches an inline limit off by one, and a short owned or copied string kept on the heap.
    let longest = "a".repeat(INLINE);
    let too_long = "a".repeat(INLINE + 1);
    assert_eq!(storage(&Str::copy_str(&longest)), "inline");
    assert_eq!(storage(&Str::copy_str(&too_long)), "shared");
    assert_eq!(storage(&Str::from_owned(longest.clone())), "inline");
    assert_eq!(storage(&Str::from_owned(too_long.clone())), "shared");
    assert_eq!(storage(&Str::from_fixed(FixedStr::<64>::try_from_str(&longest).unwrap_or_default())), "inline");
    assert_eq!(Str::from_fixed(FixedStr::<64>::try_from_str(&too_long).unwrap_or_default()), too_long);
    assert_eq!(Str::default(), "");
}

#[test]
fn formatted_text_is_inline_until_it_outgrows_the_room() {
    // Catches a spill that drops what was written inline before it, or a part that only just fits refused.
    let gold = 42;
    let readout = Str::from_args(format_args!("Gold: {gold}"));
    assert_eq!((readout.as_str(), storage(&readout)), ("Gold: 42", "inline"));

    let literal = Str::from_args(format_args!("Hide chat"));
    assert_eq!((literal.as_str(), storage(&literal)), ("Hide chat", "static"));

    let fill = "x".repeat(INLINE - 2);
    let exact = Str::from_args(format_args!("{fill}{gold}"));
    assert_eq!((exact.len(), storage(&exact)), (INLINE, "inline"));

    let over = Str::from_args(format_args!("{fill}{gold}{gold}"));
    assert_eq!((over.to_string(), storage(&over)), (alloc::format!("{fill}4242"), "shared"));
}

#[test]
fn slices_share_the_buffer_they_are_cut_from() {
    // Catches a slice that copies its bytes, an offset added twice when a slice is sliced again, and a slice off a
    // character boundary that is not refused.
    let code = Str::from_owned("fn main() { println!(\"héllo\"); } // a comment".to_string());
    let call = code.slice(12..30);
    assert_eq!(call, "println!(\"héllo\")");
    assert!(points_into(&call, &code));
    assert_eq!(storage(&call), "sliced");

    let name = call.slice(0..7);
    assert_eq!(name, "println");
    assert!(points_into(&name, &code));
    assert_eq!(name.as_ptr(), code[12..].as_ptr());

    assert_eq!(storage(&code.slice(0..code.len())), "shared");
    assert!(code.try_slice(23..24).is_none(), "inside `é`");
    assert!(code.try_slice(0..code.len() + 1).is_none());
    assert_eq!(Str::from_static("static").slice(1..4), "tat");
    assert_eq!(Str::copy_str("inline").slice(1..4), "nli");
}

#[test]
fn trims_and_splits_cut_without_copying() {
    // Catches a trim that drops the wrong side or miscounts a multi-byte space, and a split that keeps the delimiter.
    for text in every_storage("\u{3000} key = value \n") {
        assert_eq!(text.trim(), "key = value");
        assert_eq!(text.trim_start(), "key = value \n");
        assert_eq!(text.trim_end(), "\u{3000} key = value");
        let Some((key, value)) = text.trim().split_once(" = ") else {
            panic!("the text {text:?} holds ` = `");
        };
        assert_eq!((key.as_str(), value.as_str()), ("key", "value"));
        assert!(text.split_once("=>").is_none());
    }
    assert_eq!(Str::from_static("   ").trim(), "");

    let long = Str::from_owned(alloc::format!("  {}  ", "word ".repeat(10)));
    let trimmed = long.trim();
    assert!(points_into(&trimmed, &long));
}

#[test]
fn case_changes_copy_only_a_long_shared_buffer() {
    // Catches a case change that writes through a buffer a clone still reads, and one that copies when it need not.
    let long = "Mixed Case Text That Is Longer Than Thirty Bytes".to_string();

    let unchanged = Str::from_owned(long.to_ascii_lowercase());
    let before = unchanged.as_ptr();
    assert_eq!(unchanged.to_ascii_lowercase().as_ptr(), before);

    let alone = Str::from_owned(long.clone());
    let before = alone.as_ptr();
    let lowered = alone.to_ascii_lowercase();
    assert_eq!((lowered.as_str(), lowered.as_ptr()), (long.to_ascii_lowercase().as_str(), before));

    let shared = Str::from_owned(long.clone());
    let clone = shared.clone();
    let upper = shared.to_ascii_uppercase();
    assert_eq!(clone, long);
    assert_eq!(upper, long.to_ascii_uppercase());
    assert!(!points_into(&upper, &clone));

    let whole = Str::from_owned(alloc::format!("{long} and Its Tail"));
    let start = whole.slice(0..long.len());
    drop(whole);
    let before = start.as_ptr();
    let lowered = start.to_ascii_lowercase();
    assert_eq!((lowered.as_str(), lowered.as_ptr()), (long.to_ascii_lowercase().as_str(), before));

    let short = Str::from_static("RUST").to_ascii_lowercase();
    assert_eq!((short.as_str(), storage(&short)), ("rust", "inline"));
    let tail = Str::from_owned(alloc::format!("{long} TAIL")).slice(long.len() + 1..long.len() + 5);
    assert_eq!(tail.to_ascii_lowercase(), "tail");
}

#[test]
fn every_storage_compares_and_hashes_as_its_text() {
    // Catches comparisons or a hash that read the storage instead of the text, so a map lookup by `&str` misses.
    let state = RandomState::new();
    let ways = every_storage("same text");
    for (index, text) in ways.iter().enumerate() {
        assert_eq!(text, &ways[0], "storage {index}");
        assert_eq!(state.hash_one(text), state.hash_one("same text"), "storage {index}");
    }

    let mut counts: HashMap<Str, u32> = HashMap::new();
    counts.insert(ways[2].clone(), 1);
    assert_eq!(counts.get("same text"), Some(&1));

    let mut sorted: Vec<Str> = alloc::vec![Str::copy_str("b"), Str::from_static("a"), ways[3].clone()];
    sorted.sort();
    assert_eq!(sorted.iter().map(Str::as_str).collect::<Vec<_>>(), ["a", "b", "same text"]);
}

#[test]
fn is_written_and_read_as_a_string() {
    // Catches a storage written differently from `String`, a decoder that keeps short text on the heap, and a
    // charge for text that allocates nothing.
    for text in every_storage("wire text") {
        assert_eq!(to_bytes(&text), to_bytes(&String::from("wire text")));
    }

    let short = to_bytes(&String::from("rust")).unwrap_or_default();
    let read = from_bytes::<Str>(&short, &mut Budget::new(0));
    assert_eq!(read.as_ref().map(storage), Ok("inline"));
    assert_eq!(read, Ok(Str::from_static("rust")));

    let long_text = "b".repeat(INLINE + 1);
    let long = to_bytes(&long_text).unwrap_or_default();
    let refused = from_bytes::<Str>(&long, &mut Budget::new(INLINE));
    assert!(matches!(refused, Err(DecodeError::BudgetExceeded { .. })));
    let read = from_bytes::<Str>(&long, &mut Budget::new(INLINE + 1));
    assert_eq!(read.as_ref().map(storage), Ok("shared"));
    assert_eq!(read.map(|text| text.to_string()), Ok(long_text.clone()));

    let as_string = to_bytes(&Str::copy_str(&long_text)).unwrap_or_default();
    assert_eq!(from_bytes::<String>(&as_string, &mut Budget::new(64)), Ok(long_text));
    let as_fixed = to_bytes(&Str::from_static("tag")).unwrap_or_default();
    assert_eq!(from_bytes::<FixedStr<8>>(&as_fixed, &mut Budget::new(0)), Ok(FixedStr::from_static("tag")));

    assert_eq!(from_bytes::<Str>(&[0x01, 0x00, 0x00, 0x00, 0xFF], &mut Budget::new(0)), Err(DecodeError::InvalidUtf8));
}

#[cfg(feature = "json")]
#[test]
fn json_text_is_that_of_a_string() {
    // Catches a shape other than `String`'s, which the JSON walk would write as something other than text.
    use crate::{Schema, SchemaNodes, from_json, to_json};

    let schema = SchemaNodes::of(&<Str as Schema>::SHAPE);
    for text in every_storage("say \"hi\"") {
        let bytes = to_bytes(&text).unwrap_or_default();
        let json = to_json(&schema, &bytes, &mut Budget::new(1024)).unwrap_or_default();
        assert_eq!(json, r#""say \"hi\"""#);

        let back = from_json(&schema, &json, &mut Budget::new(1024)).unwrap_or_default();
        assert_eq!(from_bytes::<Str>(&back, &mut Budget::new(0)), Ok(text));
    }
}

#[test]
fn inline_text_read_as_bytes_trims_slices_and_orders_as_str_does() {
    // Catches a byte-level trim that misses the line tabulation `str::trim` trims or cuts into a multi-byte space, a
    // slice that accepts a range inside a character or past the end, and a byte order that differs from `str`'s.
    let texts = ["", "  ", " \u{0B}a\u{0C} ", "\u{A0}é\u{A0}", " \u{85}x\u{2003} ", "\té ", " Größe\r\n", "日本"];
    for text in texts {
        let inline = Str::copy_str(text);
        assert_eq!(storage(&inline), "inline");
        let trimmed = [inline.trim(), inline.trim_start(), inline.trim_end()];
        assert_eq!(trimmed.each_ref().map(Str::as_str), [text.trim(), text.trim_start(), text.trim_end()], "{text:?}");
        for start in 0..=text.len() + 1 {
            for end in 0..=text.len() + 1 {
                let sliced = inline.try_slice(start..end);
                assert_eq!(sliced.as_ref().map(Str::as_str), text.get(start..end), "{text:?}[{start}..{end}]");
            }
        }
    }

    let mut sorted: Vec<Str> = texts.iter().map(|text| Str::copy_str(text)).collect();
    sorted.sort();
    let mut expected = texts.to_vec();
    expected.sort_unstable();
    assert_eq!(sorted.iter().map(Str::as_str).collect::<Vec<_>>(), expected);
}

#[test]
fn text_borrows_a_bare_literal_and_formats_the_rest_inline() {
    // Catches `text!` formatting a literal it could borrow, or borrowing one whose braces it should have unescaped.
    let millis = 16;
    assert_eq!(storage(&crate::text!("Equip")), "static");
    assert_eq!(storage(&crate::text!("{millis}ms")), "inline");
    assert_eq!(storage(&crate::text!("{}ms", millis)), "inline");
    assert_eq!(crate::text!("{{}}"), "{}");
}

#[test]
fn join_non_empty_skips_blanks_and_keeps_short_results_inline() {
    let empty = Str::join_non_empty(["", ""], " · ");
    assert_eq!(empty, "");
    assert_eq!(storage(&empty), "static");

    let single = Str::join_non_empty(["", "High", ""], " · ");
    assert_eq!(single, "High");
    assert_eq!(storage(&single), "inline");

    let short = Str::join_non_empty(["agy", "", "High"], " · ");
    assert_eq!(short, "agy · High");
    assert_eq!(storage(&short), "inline");

    let long = Str::join_non_empty(["claude-sonnet-4-6", "agy", "High"], " · ");
    assert_eq!(long, "claude-sonnet-4-6 · agy · High");
    assert_eq!(storage(&long), "shared");
}
