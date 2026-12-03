//! What retained text costs as `String` (`before`) beside `Str` and `FixedStr` (`after`), on the workloads of
//! ADR-0062: a static label cloned for layout, measure, and draw; short formatted readouts; a trim, slice, and case
//! chain; one token per run of a highlighted code block; short identifiers copied; and a response head's eight headers,
//! named as `String` beside `FixedStr<64>`, written, read back, and looked up by name.
//!
//! Run with `cargo run --release -p aethereal-data --example strings`. Each line is the best of five runs of
//! `CALLS` calls: heap allocations a call, and nanoseconds a call.

#![allow(clippy::print_stdout)] // A bench prints its table.
#![allow(clippy::cast_precision_loss)] // A rate printed to two places loses nothing it shows.

use aethereal_data::{Budget, FixedStr, Str, from_bytes, to_bytes};
use std::alloc::{GlobalAlloc, Layout, System};
use std::fmt::Write;
use std::hint::black_box;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// Calls in a run.
const CALLS: u32 = 20_000;

/// Calls in a run of the header workload, as many as the round trips the header codec was measured over.
const HEADER_CALLS: u32 = 100_000;

/// The headers of a response head, in the header workload, and their values.
const HEADERS: [(&str, &str); 8] = [
    ("content-type", "text/html; charset=utf-8"),
    ("content-length", "1024"),
    ("cache-control", "no-cache"),
    ("date", "Thu, 03 Dec 2026 12:00:00 GMT"),
    ("etag", "\"33a64df551425fcc\""),
    ("server", "aethereal"),
    ("vary", "accept-encoding"),
    ("connection", "keep-alive"),
];

/// The names the header workload looks up: the first, the last, and one no head holds.
const LOOKUPS: [&str; 3] = ["content-type", "connection", "transfer-encoding"];

/// Identifiers copied in a call of the identifier workload.
const IDENTIFIERS: usize = 1000;

/// Allocations made since the program began. An atomic, since the allocator is called from any of the process's
/// threads, which no mail orders: this is a native program, not an actor.
static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);

/// The system's allocator, counting each allocation.
struct Counting;

// SAFETY: every call is passed to the system's allocator unchanged; the count beside it allocates nothing.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        // SAFETY: the caller's contract for `alloc` is passed on as it came.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: the caller's contract for `dealloc` is passed on as it came.
        unsafe { System.dealloc(pointer, layout) }
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        // SAFETY: the caller's contract for `realloc` is passed on as it came.
        unsafe { System.realloc(pointer, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// The best of five runs of `call` made `CALLS` times: allocations a call, and nanoseconds a call.
fn best(call: impl FnMut()) -> (f64, f64) {
    best_of(CALLS, call)
}

/// The best of five runs of `call` made `calls` times: allocations a call, and nanoseconds a call.
fn best_of(calls: u32, mut call: impl FnMut()) -> (f64, f64) {
    let mut fastest = f64::INFINITY;
    let mut allocations = 0;
    for _ in 0..5 {
        let counted = ALLOCATIONS.load(Ordering::Relaxed);
        #[allow(clippy::disallowed_methods)] // A bench times itself on the native host it runs on.
        let started = Instant::now();
        for _ in 0..calls {
            call();
        }
        let nanos = started.elapsed().as_nanos() as f64 / f64::from(calls);
        allocations = ALLOCATIONS.load(Ordering::Relaxed) - counted;
        fastest = fastest.min(nanos);
    }

    (allocations as f64 / f64::from(calls), fastest)
}

/// One row: the workload, then allocations and nanoseconds a call before and after.
fn row(name: &str, before: (f64, f64), after: (f64, f64)) {
    println!("| {name:<44} | {:>8.2} | {:>8.2} | {:>10.1} | {:>10.1} |", before.0, after.0, before.1, after.1);
}

/// A 50-line Rust function, and the byte ranges of its tokens: each identifier, number, or punctuation mark.
fn code_block() -> (String, Vec<Range<usize>>) {
    let code = (0..50).fold(String::new(), |mut code, line| {
        // Writing to a `String` does not fail.
        let _ = writeln!(code, "    sum += -cost_{line};");
        code
    });
    let mut tokens = Vec::new();
    let mut start = None;
    for (at, character) in code.char_indices() {
        let word = character.is_alphanumeric() || character == '_';
        match (word, start) {
            (true, None) => start = Some(at),
            (false, Some(from)) => {
                tokens.push(from..at);
                start = None;
            }
            _ => {}
        }
        if !word && !character.is_whitespace() {
            tokens.push(at..at + character.len_utf8());
        }
    }

    (code, tokens)
}

/// Workload 1: a static label, cloned for layout, measure, and draw.
fn static_label() {
    let before = best(|| {
        let label = String::from(black_box("Hide chat"));
        black_box((label.clone(), label.clone(), label.clone(), label));
    });
    let after = best(|| {
        let label = Str::from_static(black_box("Hide chat"));
        black_box((label.clone(), label.clone(), label.clone(), label));
    });
    row("1. static label + 3 clones", before, after);
}

/// Workload 2: three short formatted readouts.
fn readouts() {
    let (gold, minutes, millis) = (black_box(42), black_box(2), black_box(6.9));
    let before = best(|| {
        black_box(format!("Gold: {gold}"));
        black_box(format!("{minutes}m ago"));
        black_box(format!("{millis:.1} ms"));
    });
    let after = best(|| {
        black_box(Str::from_args(format_args!("Gold: {gold}")));
        black_box(Str::from_args(format_args!("{minutes}m ago")));
        black_box(Str::from_args(format_args!("{millis:.1} ms")));
    });
    row("2. three short readouts (format_args!)", before, after);
    assert_eq!(Str::from_args(format_args!("{millis:.1} ms")), "6.9 ms");
}

/// Workload 3: a trim, slice, and lowercase chain on short and on 128 bytes of owned text.
fn chains() {
    let short = String::from("  Rust  ");
    let short_str = Str::copy_str(&short);
    let before = best(|| {
        let trimmed = black_box(&short).trim().to_string();
        let sliced = trimmed[0..4].to_string();
        black_box(sliced.to_ascii_lowercase());
    });
    let after = best(|| {
        black_box(black_box(&short_str).trim().slice(0..4).to_ascii_lowercase());
    });
    row("3a. trim -> slice -> lowercase, \"  Rust  \"", before, after);
    assert_eq!(short_str.trim().slice(0..4).to_ascii_lowercase(), "rust");

    let long: String = format!("  {}  ", "Mixed Case Words ".repeat(8)).chars().take(128).collect();
    let long_str = Str::from_owned(long.clone());
    let before = best(|| {
        let trimmed = black_box(&long).trim().to_string();
        let sliced = trimmed[0..100].to_string();
        black_box(sliced.to_ascii_lowercase());
    });
    let after = best(|| {
        black_box(black_box(&long_str).trim().slice(0..100).to_ascii_lowercase());
    });
    row("3b. same chain, 128-byte owned text (shared)", before, after);

    let before = best(|| {
        let trimmed = black_box(&long).trim().to_string();
        black_box(trimmed[0..100].to_string());
    });
    let after = best(|| {
        black_box(black_box(&long_str).trim().slice(0..100));
    });
    row("3c. trim -> slice only, 128-byte owned text", before, after);
}

/// Workload 4: one run per token of a highlighted code block. Returns the tokens counted.
fn highlighted() -> usize {
    let (code, tokens) = code_block();
    let mut runs: Vec<String> = Vec::with_capacity(tokens.len());
    let before = best(|| {
        runs.clear();
        runs.extend(tokens.iter().map(|range| black_box(&code)[range.clone()].to_string()));
        black_box(&runs);
    });
    let mut slices: Vec<Str> = Vec::with_capacity(tokens.len());
    let after = best(|| {
        let block = Str::copy_str(black_box(&code));
        slices.clear();
        slices.extend(tokens.iter().map(|range| block.slice(range.clone())));
        black_box(&slices);
    });
    let name = format!("4. {}-line block, {} tokens, one run each", code.lines().count(), tokens.len());
    row(&name, before, after);

    let after = best(|| {
        slices.clear();
        slices.extend(tokens.iter().map(|range| Str::copy_str(&black_box(&code)[range.clone()])));
        black_box(&slices);
    });
    row("4b. same, each token copied inline instead", before, after);

    let block = Str::copy_str(&code);
    let shared = tokens.iter().all(|range| block.slice(range.clone()).as_ptr() == block[range.start..].as_ptr());
    assert!(shared, "every token points into the block's one buffer");
    tokens.len()
}

/// Workload 5: short identifiers copied.
fn identifiers() {
    let names: Vec<String> = (0..IDENTIFIERS).map(|index| format!("ident_{index}")).collect();
    let fixed: Vec<FixedStr<16>> = names.iter().filter_map(|name| FixedStr::try_from_str(name).ok()).collect();
    let mut strings: Vec<String> = Vec::with_capacity(IDENTIFIERS);
    let before = best(|| {
        strings.clear();
        strings.extend(black_box(&names).iter().cloned());
        black_box(&strings);
    });
    let mut copies: Vec<FixedStr<16>> = Vec::with_capacity(IDENTIFIERS);
    let after = best(|| {
        copies.clear();
        copies.extend(black_box(&fixed).iter().copied());
        black_box(&copies);
    });
    row("5. 1000 short identifiers (FixedStr<16>)", before, after);
}

/// Workload 6: a response head's eight headers written and read back, and its headers looked up by name.
fn headers() {
    let strings: Vec<(String, String)> =
        HEADERS.iter().map(|(name, value)| (String::from(*name), String::from(*value))).collect();
    let fixed: Vec<(FixedStr<64>, String)> = HEADERS
        .iter()
        .filter_map(|(name, value)| Some((FixedStr::try_from_str(name).ok()?, String::from(*value))))
        .collect();
    let before = best_of(HEADER_CALLS, || {
        let bytes = to_bytes(black_box(&strings)).unwrap_or_default();
        black_box(from_bytes::<Vec<(String, String)>>(&bytes, &mut Budget::new(4096)).is_ok());
    });
    let after = best_of(HEADER_CALLS, || {
        let bytes = to_bytes(black_box(&fixed)).unwrap_or_default();
        black_box(from_bytes::<Vec<(FixedStr<64>, String)>>(&bytes, &mut Budget::new(4096)).is_ok());
    });
    row("6a. 8 headers to_bytes + from_bytes", before, after);
    let bytes = to_bytes(&fixed).unwrap_or_default();
    assert_eq!(to_bytes(&strings).unwrap_or_default(), bytes);
    assert_eq!(from_bytes::<Vec<(FixedStr<64>, String)>>(&bytes, &mut Budget::new(4096)).ok(), Some(fixed.clone()));

    let before = best_of(HEADER_CALLS, || {
        for wanted in LOOKUPS {
            black_box(black_box(&strings).iter().position(|(name, _)| name == black_box(wanted)));
        }
    });
    let after = best_of(HEADER_CALLS, || {
        for wanted in LOOKUPS {
            black_box(black_box(&fixed).iter().position(|(name, _)| *name == black_box(wanted)));
        }
    });
    row("6b. 3 lookups by == over 8 header names", before, after);

    let before = best_of(HEADER_CALLS, || {
        for wanted in LOOKUPS {
            black_box(black_box(&strings).iter().position(|(name, _)| name.eq_ignore_ascii_case(black_box(wanted))));
        }
    });
    let after = best_of(HEADER_CALLS, || {
        for wanted in LOOKUPS {
            black_box(black_box(&fixed).iter().position(|(name, _)| name.eq_ignore_ascii_case(black_box(wanted))));
        }
    });
    row("6c. same, by eq_ignore_ascii_case", before, after);
}

fn main() {
    println!("| {:<44} | {:>8} | {:>8} | {:>10} | {:>10} |", "workload (per call)", "allocs", "allocs", "ns", "ns");
    println!("| {:<44} | {:>8} | {:>8} | {:>10} | {:>10} |", "", "before", "after", "before", "after");
    println!("|{}|{}|{}|{}|{}|", "-".repeat(46), "-".repeat(10), "-".repeat(10), "-".repeat(12), "-".repeat(12));
    static_label();
    readouts();
    chains();
    let tokens = highlighted();
    identifiers();
    headers();

    println!();
    println!(
        "size_of: Str={} Option<Str>={} FixedStr<16>={} String={} Arc<str>={}",
        size_of::<Str>(),
        size_of::<Option<Str>>(),
        size_of::<FixedStr<16>>(),
        size_of::<String>(),
        size_of::<Arc<str>>()
    );
    println!("token_shared=yes tokens={tokens}");
}
