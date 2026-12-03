//! What the widget library's retained text costs on the paths ADR-0062 names: a view's static labels and short
//! formatted readouts built into a tree, each text's runs made for layout and for drawing and measured with the
//! renderer's own font, and a fenced 50-line Rust block read from markdown and built, highlighted, into its widgets.
//!
//! Run with `cargo run --release -p aethereal-ui --example strings`. Each line is the best of five runs of `CALLS`
//! calls: heap allocations a call, and nanoseconds a call.

#![allow(clippy::print_stdout)] // A bench prints its table.
#![allow(clippy::cast_precision_loss)] // A rate printed to two places loses nothing it shows.

use aethereal_data::Str;
use aethereal_render::font::{Font as FontFile, Metrics};
use aethereal_render::text::{Face, Faces, Font, Wrap, measure};
use aethereal_ui::markdown::{Document, Images, MarkdownBlock, Prose};
use aethereal_ui::prelude::*;
use aethereal_ui::{Element, Raises};
use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// Calls in a run.
const CALLS: u32 = 2_000;

/// The renderer's own proportional font, regular.
const SANS: &[u8] = include_bytes!("../../aethereal-render/fonts/IBMPlexSans-Regular.ttf");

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
fn best(mut call: impl FnMut()) -> (f64, f64) {
    let mut fastest = f64::INFINITY;
    let mut allocations = 0;
    for _ in 0..5 {
        let counted = ALLOCATIONS.load(Ordering::Relaxed);
        #[allow(clippy::disallowed_methods)] // A bench times itself on the native host it runs on.
        let started = Instant::now();
        for _ in 0..CALLS {
            call();
        }
        let nanos = started.elapsed().as_nanos() as f64 / f64::from(CALLS);
        allocations = ALLOCATIONS.load(Ordering::Relaxed) - counted;
        fastest = fastest.min(nanos);
    }

    (allocations as f64 / f64::from(CALLS), fastest)
}

/// One row: the workload, then allocations and nanoseconds a call.
fn row(name: &str, (allocations, nanos): (f64, f64)) {
    println!("| {name:<62} | {allocations:>8.2} | {nanos:>10.1} |");
}

aethereal_ui::widget! {
    /// A HUD's labels: three static, and three short readouts.
    pub struct Hud { gold: u32, minutes: u32, millis: f32 }

    Column {
        Text { "Hide chat" }
        Text { "Inventory" }
        Text { "Settings" }
        Text { "Gold: {gold}" }
        Text { "{minutes}m ago" }
        Text { "{millis:.1} ms" }
    }
}

/// The renderer's own proportional font's regular face, the one face the labels are set in.
struct Sans(Metrics);

impl Faces for Sans {
    type Fallback = Metrics;

    fn metrics(&self, face: Face) -> Option<(&Metrics, &[Metrics])> {
        (face == Face::regular(Font::Sans)).then_some((&self.0, &[]))
    }
}

/// The six texts the HUD's view builds, as `view!` lowers each: a literal, or a format of the readout.
fn labels(gold: u32, minutes: u32, millis: f32) -> [Text; 6] {
    [
        Text { text: Str::from_static("Hide chat") },
        Text { text: Str::from_static("Inventory") },
        Text { text: Str::from_static("Settings") },
        Text { text: Str::from_args(format_args!("Gold: {gold}")) },
        Text { text: Str::from_args(format_args!("{minutes}m ago")) },
        Text { text: Str::from_args(format_args!("{millis:.1} ms")) },
    ]
}

/// A realistic 50-line Rust block in a fence, as a reply holds one.
const REPLY: &str = r#"Here is the scheduler's inner loop:

```rust
use std::collections::VecDeque;

/// One unit of work and the actor it belongs to.
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub actor: u64,
    pub cost: u32,
    pub label: &'static str,
}

impl Job {
    /// A job for `actor` costing `cost` units.
    pub const fn new(actor: u64, cost: u32) -> Self {
        Self { actor, cost, label: "job" }
    }
}

/// Runs every queued job within `budget`, returning how many ran.
pub fn drain(queue: &mut VecDeque<Job>, budget: u32) -> usize {
    let mut spent = 0_u32;
    let mut ran = 0;
    while let Some(job) = queue.pop_front() {
        // A job past the budget waits for the next turn.
        if spent.saturating_add(job.cost) > budget {
            queue.push_front(job);
            break;
        }
        spent += job.cost;
        ran += 1;
        println!("ran {} for actor {} ({} units)", job.label, job.actor, job.cost);
    }
    ran
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_past_the_budget_waits() {
        let mut queue = VecDeque::from([Job::new(1, 3), Job::new(2, 8)]);
        assert_eq!(drain(&mut queue, 5), 1);
        assert_eq!(queue.len(), 1);
        let left = queue.front().map(|job| job.actor);
        assert_eq!(left, Some(2));
        let total: u32 = queue.iter().map(|job| job.cost).sum();
        assert!(total >= 8, "the second job is still queued: {total}");
    }
}
```
"#;

/// Workload a: the HUD's tree built, and each of its texts' runs made for layout and for drawing.
fn hud(sans: &Sans) {
    let (gold, minutes, millis) = (black_box(42), black_box(2), black_box(6.9));
    row(
        "a1. view! tree: 3 static labels + 3 readouts",
        best(|| {
            black_box(Element::node(Hud { gold, minutes, millis }, Segment::Place(0), Vec::new()));
        }),
    );

    let style = Style::default();
    row(
        "a2. 6 texts made as view! makes them, runs to measure + draw",
        best(|| {
            for text in labels(gold, minutes, millis) {
                black_box(text.runs(&style));
                let drawn: Vec<_> = text.runs(&style).into();
                black_box(drawn);
            }
        }),
    );
    row(
        "a3. a2, measured in the renderer's own font",
        best(|| {
            for text in labels(gold, minutes, millis) {
                let measured = measure(sans, style.font, style.font_size, &text.runs(&style), Wrap::None);
                black_box(measured.ok());
                let drawn: Vec<_> = text.runs(&style).into();
                black_box(drawn);
            }
        }),
    );
}

/// Workload b: the reply's markdown read, and its code block built into widgets, highlighted.
fn reply() {
    let prose = Prose::default();
    let read = Document::new(REPLY);
    let blocks = read.blocks();
    let Some(code) = blocks.get(1).cloned() else {
        panic!("the reply reads as a paragraph and a code block");
    };
    let build = |block| {
        let block =
            MarkdownBlock { block, prose: prose.clone(), images: Images::default(), link: Raises::<()>::Nothing };
        Element::node(block, Segment::Place(0), Vec::new())
    };
    row(
        "b1. markdown read: paragraph + 50-line rust fence",
        best(|| {
            black_box(Document::new(black_box(REPLY)));
        }),
    );
    row(
        "b2. the code block built, highlighted, into widgets",
        best(|| {
            black_box(build(code.clone()));
        }),
    );
    row(
        "b3. b1 + b2: read and build",
        best(|| {
            let read = Document::new(black_box(REPLY));
            black_box(read.blocks().iter().cloned().map(build).count());
        }),
    );
}

fn main() {
    let Ok(font) = FontFile::read(SANS) else {
        panic!("the renderer's own font reads");
    };
    let sans = Sans(font.metrics().clone());

    println!("| {:<62} | {:>8} | {:>10} |", "workload (per call)", "allocs", "ns");
    println!("|{}|{}|{}|", "-".repeat(64), "-".repeat(10), "-".repeat(12));
    hud(&sans);
    reply();
}
