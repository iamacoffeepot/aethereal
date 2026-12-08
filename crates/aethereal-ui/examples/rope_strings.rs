//! What retained growable text (`Rope`) and `Rope`-backed `Document` save (ADR-0062):
//! heap allocations, bytes allocated, and wall-clock time across four workloads:
//!
//! - streaming a 20 KB reply (400 x 50 B `Str` chunks) + 60 view clones;
//! - streaming a 20 KB Markdown reply (400 chunks) + 60 rendered & raw view frames;
//! - slicing a 50-line window at line 5,000 of a 10,000-line (~740 KB) file 60 times;
//! - 100 mid-buffer edits into a 20 KB draft + 60 view snapshots.
//!
//! Run with `cargo run --release -p aethereal-ui --example rope_strings`. Each row reports the best of 5 runs.

#![allow(clippy::print_stdout, reason = "benchmark prints its measurement table")]
#![allow(clippy::cast_precision_loss, reason = "printable microsecond summary")]
#![allow(clippy::disallowed_methods, reason = "native benchmark binary times host workloads")]

use aethereal_data::{Rope, Str};
use aethereal_ui::markdown::Document;
use std::alloc::{GlobalAlloc, Layout, System};
use std::fmt::Write as _;
use std::hint::black_box;
use std::mem::size_of;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

const RUNS: usize = 5;

static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);
static ALLOCATED_BYTES: AtomicU64 = AtomicU64::new(0);

struct Counting;

// SAFETY: forwards every call unchanged to the system allocator while incrementing relaxed atomics.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        ALLOCATED_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        // SAFETY: forwarded unchanged.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: forwarded unchanged.
        unsafe { System.dealloc(pointer, layout) }
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        ALLOCATED_BYTES.fetch_add(new_size as u64, Ordering::Relaxed);
        // SAFETY: forwarded unchanged.
        unsafe { System.realloc(pointer, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

struct Sample {
    allocs: u64,
    bytes: u64,
    micros: f64,
}

fn measure<F: FnMut()>(mut work: F) -> Sample {
    work();
    let mut best: Option<Sample> = None;
    for _ in 0..RUNS {
        let a0 = ALLOCATIONS.load(Ordering::Relaxed);
        let b0 = ALLOCATED_BYTES.load(Ordering::Relaxed);
        let t0 = Instant::now();
        work();
        let micros = t0.elapsed().as_secs_f64() * 1_000_000.0;
        let allocs = ALLOCATIONS.load(Ordering::Relaxed) - a0;
        let bytes = ALLOCATED_BYTES.load(Ordering::Relaxed) - b0;
        if best.as_ref().is_none_or(|prev| micros < prev.micros) {
            best = Some(Sample { allocs, bytes, micros });
        }
    }
    best.expect("at least one run")
}

fn print_row(label: &str, sample: &Sample) {
    println!("{label:<58} | {:>7} allocs | {:>10} B | {:>9.1} us", sample.allocs, sample.bytes, sample.micros);
}

fn build_markdown_chunks() -> Vec<Str> {
    let mut full = String::with_capacity(21_000);
    for section in 0..40_u32 {
        let _ = writeln!(full, "## Section {section}\n");
        let _ = writeln!(
            full,
            "Paragraph **{section}** explaining streaming `aethereal_data::Rope` chunks and zero-copy views.\n"
        );
        let _ = writeln!(full, "```rust\nfn step_{section}(x: usize) -> usize {{ x + {section} }}\n```\n");
    }
    let mut chunks = Vec::new();
    let mut index = 0;
    while index < full.len() {
        let mut end = (index + 50).min(full.len());
        while end < full.len() && !full.is_char_boundary(end) {
            end += 1;
        }
        chunks.push(Str::copy_str(&full[index..end]));
        index = end;
    }
    chunks
}

fn bench_streaming(chunks: &[Str], total_bytes: usize) {
    println!("Workload 1: Stream {total_bytes} B ({} chunks) + 60 view clones", chunks.len());

    let before_str_rebuild = measure(|| {
        let mut acc = Str::empty();
        for (idx, chunk) in chunks.iter().enumerate() {
            let mut combined = String::with_capacity(acc.len() + chunk.len());
            combined.push_str(acc.as_str());
            combined.push_str(chunk.as_str());
            acc = Str::from_owned(combined);
            if idx % 7 == 0 {
                black_box(acc.clone());
            }
        }
        for _ in 0..60 {
            black_box(acc.clone());
        }
    });
    print_row("  Before (origin/main: Str rebuilt per chunk)", &before_str_rebuild);

    let before_string_copy = measure(|| {
        let mut acc = String::new();
        for (idx, chunk) in chunks.iter().enumerate() {
            acc.push_str(chunk.as_str());
            if idx % 7 == 0 {
                black_box(Str::copy_str(&acc));
            }
        }
        for _ in 0..60 {
            black_box(Str::copy_str(&acc));
        }
    });
    print_row("  Before (String + Str::copy_str on view frames)", &before_string_copy);

    let after_rope = measure(|| {
        let mut acc = Rope::new();
        for (idx, chunk) in chunks.iter().enumerate() {
            acc.push(chunk.clone());
            if idx % 7 == 0 {
                black_box(acc.clone());
            }
        }
        acc.freeze();
        for _ in 0..60 {
            black_box(acc.clone());
        }
    });
    print_row("  After  (Rope::push + O(1) Rope::clone)", &after_rope);
}

fn bench_markdown(chunks: &[Str], total_bytes: usize) {
    println!();
    println!("Workload 2: Stream {total_bytes} B Markdown ({} chunks) + 60 rendered/raw view frames", chunks.len());

    let before_doc_reparse = measure(|| {
        let mut acc = String::new();
        for chunk in chunks {
            acc.push_str(chunk.as_str());
        }
        for _ in 0..60 {
            let doc = Document::new(&acc);
            black_box(doc.blocks());
            black_box(Str::copy_str(&acc));
        }
    });
    print_row("  Before (origin/main: Document::new + copy per frame)", &before_doc_reparse);

    let after_doc_rope = measure(|| {
        let mut doc = Document::default();
        for chunk in chunks {
            doc.push(chunk.clone());
        }
        doc.freeze();
        for _ in 0..60 {
            black_box(doc.blocks());
            black_box(doc.rope());
        }
    });
    print_row("  After  (Rope-backed Document::push + blocks/rope)", &after_doc_rope);
}

fn bench_lines() {
    println!();
    let mut big_file = String::with_capacity(800_000);
    for line in 0..10_000_u32 {
        let _ = writeln!(big_file, "line {line:05}: pub fn handle_event_{line}(value: u64) -> u64 {{ value + 1 }}");
    }
    let big_rope = Rope::copy_str(&big_file);
    println!("Workload 3: Slice 50-line window at line 5000 of 10,000-line ({} B) file x 60", big_file.len());

    let before_lines = measure(|| {
        for _ in 0..60 {
            let mut out = String::new();
            for line in big_file.lines().skip(5000).take(50) {
                out.push_str(line);
                out.push('\n');
            }
            black_box(Str::from_owned(out));
        }
    });
    print_row("  Before (String linear skip + collect -> Str)", &before_lines);

    let after_lines = measure(|| {
        for _ in 0..60 {
            black_box(big_rope.lines(5000..5050));
        }
    });
    print_row("  After  (Rope::lines O(log C) zero-copy slice)", &after_lines);
}

fn bench_edits() {
    println!();
    let draft_base = "word ".repeat(4_000);
    println!("Workload 4: 100 mid-buffer inserts in {} B draft + 60 view snapshots", draft_base.len());

    let before_edit = measure(|| {
        let mut draft = draft_base.clone();
        for pos in (draft.len() / 2..).take(100) {
            draft.insert(pos, 'x');
        }
        for _ in 0..60 {
            black_box(Str::copy_str(&draft));
        }
    });
    print_row("  Before (String::insert + Str::copy_str x 60)", &before_edit);

    let after_edit = measure(|| {
        let mut draft = Rope::copy_str(&draft_base);
        for pos in (draft.len() / 2..).take(100) {
            draft.insert(pos, Str::from_static("x"));
        }
        draft.freeze();
        for _ in 0..60 {
            black_box(draft.clone());
        }
    });
    print_row("  After  (Rope::insert + O(1) Rope::clone x 60)", &after_edit);
}

fn main() {
    println!(
        "size_of: Str={} B, Rope={} B, String={} B, Option<Rope>={} B",
        size_of::<Str>(),
        size_of::<Rope>(),
        size_of::<String>(),
        size_of::<Option<Rope>>()
    );
    println!("{}", "-".repeat(100));

    let chunks = build_markdown_chunks();
    let total_bytes: usize = chunks.iter().map(|chunk| chunk.len()).sum();
    bench_streaming(&chunks, total_bytes);
    bench_markdown(&chunks, total_bytes);
    bench_lines();
    bench_edits();
}
