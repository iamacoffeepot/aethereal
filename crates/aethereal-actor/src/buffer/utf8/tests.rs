use super::*;
use crate::{Maker, Puts, Refused, Spares, pins};
use core::fmt::Write;
use core::ptr;
#[cfg(not(target_arch = "wasm32"))]
mod clock {
    use std::time::Instant;

    pub struct Started(Instant);

    #[allow(clippy::disallowed_methods, reason = "test measurement prints elapsed wall time without asserting on it")]
    pub fn start() -> Started {
        Started(Instant::now())
    }

    pub fn elapsed_nanos(started: Started) -> u128 {
        started.0.elapsed().as_nanos()
    }
}

#[cfg(target_arch = "wasm32")]
mod clock {
    pub struct Started;

    pub fn start() -> Started {
        Started
    }

    pub fn elapsed_nanos(_: Started) -> u128 {
        0
    }
}

use std::println;

#[test]
fn a_dropped_buffer_of_text_goes_back_emptied_and_is_handed_out_again() {
    // Catches a buffer of text dropped rather than given back, which the next turn would allocate again, and one given
    // back with its text still in it.
    let mut spares = Spares::default();
    let mut pool = Pool::kept(&mut spares, usize::MAX);
    let mut first = pool.utf8(4096);
    first.push_str("kept");
    let at = first.as_ptr().addr();
    drop(first);

    let again = pool.utf8(3000);

    assert_eq!((again.as_ptr().addr(), again.capacity(), again.as_str()), (at, 4096, ""));
}

#[test]
fn a_buffer_of_text_past_what_the_actor_keeps_is_not_kept() {
    // Catches a buffer of text kept past `most_kept_bytes`, which a buffer of bytes is held to.
    let mut spares = Spares::default();
    let mut pool = Pool::kept(&mut spares, 1000);
    drop(pool.utf8(4096));

    assert_eq!(pool.utf8(3000).capacity(), 3000);
}

#[test]
fn trimming_in_place_keeps_the_buffer_and_moves_what_is_left_to_its_start() {
    // Catches a trim that leaves whitespace at either end, cuts into the text, or makes a new buffer.
    let mut spares = Spares::default();
    let mut pool = Pool::kept(&mut spares, usize::MAX);
    let mut text = pool.utf8(64);
    text.push_str(" \t Grüße WORLD \n");
    let (at, capacity) = (text.as_ptr().addr(), text.capacity());

    text.trim_in_place();
    text.make_ascii_lowercase();

    assert_eq!((text.as_str(), text.as_ptr().addr(), text.capacity()), ("grüße world", at, capacity));
}

#[test]
fn every_buffer_of_text_handed_out_together_goes_back_together_emptied() {
    // Catches a buffer of the guard not given back as it drops, which the next turn would allocate again, and one
    // given back with its text still in it.
    let mut spares = Spares::default();
    spares.keep(Vec::with_capacity(4096), usize::MAX);
    spares.keep(Vec::with_capacity(8192), usize::MAX);
    let mut pool = Pool::kept(&mut spares, usize::MAX);
    {
        let mut first = pool.utf8s::<2>(4096);
        first[0].push_str("read");
        first[1].push_str("written");
    }

    let again = pool.utf8s::<2>(4096).each_ref().map(|text| (text.capacity(), text.len()));

    assert_eq!(again, [(4096, 0), (8192, 0)]);
}

#[test]
fn a_buffer_of_text_whose_put_is_refused_goes_back_as_it_drops() {
    // Catches a refused put that drops the buffer it was handed, which the next turn would allocate again, and one
    // that hands it back with its text still in it.
    let mut spares = Spares::default();
    let mut puts = Puts::new(12, 1, 1000);
    let mut pool = Pool::kept(&mut spares, usize::MAX);
    let mut text = pool.utf8(4096);
    text.push_str("too much");
    let at = text.as_ptr().addr();

    let put = text.put_in(&mut puts, Maker::Chassis);
    let again = pool.utf8(3000);

    assert_eq!(put, Err(Refused::NoRoom));
    assert_eq!((again.as_ptr().addr(), again.capacity(), again.as_str()), (at, 4096, ""));
}

#[test]
fn a_buffer_of_text_taken_out_of_a_group_goes_back_as_it_drops_when_its_put_is_refused() {
    // Catches a buffer taken out of a group that gives nothing back when its put is refused, and a group that gives
    // the slot taken back again as it drops, so the same buffer would be kept twice.
    let mut spares = Spares::default();
    spares.keep(Vec::with_capacity(4096), usize::MAX);
    spares.keep(Vec::with_capacity(8192), usize::MAX);
    let mut puts = Puts::new(12, 1, 1000);
    let mut pool = Pool::kept(&mut spares, usize::MAX);
    {
        let mut group = pool.utf8s::<2>(4096);
        let mut taken = group.take(0);
        taken.push_str("refused");

        assert_eq!(taken.put_in(&mut puts, Maker::Chassis), Err(Refused::NoRoom));
        assert_eq!(group[0].capacity(), 0, "the slot taken out holds nothing");
    }

    let again = pool.utf8s::<3>(4096).each_ref().map(|text| (text.capacity(), text.len()));

    assert_eq!(again, [(4096, 0), (8192, 0), (0, 0)]);
}

#[test]
fn a_buffer_of_text_put_is_moved_into_its_blob_and_gives_nothing_back() {
    // Catches a put that copies the text out rather than moving its buffer, and one that gives the buffer moved back as
    // it drops, so the pool would hand out a buffer the blob still holds.
    pins::open(12, Vec::new());
    let mut spares = Spares::default();
    let mut puts = Puts::new(12, 1, usize::MAX);
    let mut pool = Pool::kept(&mut spares, usize::MAX);
    let mut text = pool.utf8(4096);
    text.push_str("ink");
    let at = text.as_ptr().addr();

    let Ok(put) = text.put_in(&mut puts, Maker::Chassis) else {
        panic!("the text fits");
    };
    let kept = puts.stored(put.id()).map(|stored| (stored.text().as_ptr().addr(), stored.text()));
    let again = pool.utf8(3000).capacity();
    drop(put);
    drop(pins::close());

    assert_eq!(kept, Some((at, "ink")));
    assert_eq!(again, 3000, "the buffer moved into the blob is not handed out again");
}

/// How many turns the measurement of text worked in place runs.
const TURNS: usize = 1000;

/// A line of a readout, as a turn formats it: padded, and in capitals, to be trimmed and lowered.
fn readout(text: &mut impl Write, turn: usize) {
    for line in 0..64 {
        let _ = writeln!(text, "  FRAME {turn} LINE {line}: 6.9 MS, GOLD 1234  ");
    }
}

#[test]
#[allow(
    clippy::print_stdout,
    clippy::disallowed_methods,
    reason = "a measurement prints its table, timed on the machine's clock, which it never asserts on"
)]
fn text_worked_in_place_in_a_pooled_buffer_allocates_nothing_once_kept() {
    // Catches a buffer of text that does not go back as it drops, or a trim or a lowering that makes a new buffer,
    // either of which allocates on every turn; measured against a new `String` formatted, trimmed, and lowered each
    // turn, as text was worked before a pool handed out buffers of text.
    let mut spares = Spares::default();
    let mut first = None;
    let mut made_new = 0;
    let mut kept_bytes = 0;
    let started = clock::start();
    for turn in 0..TURNS {
        let mut pool = Pool::kept(&mut spares, usize::MAX);
        let mut text = pool.utf8(8 << 10);
        readout(&mut text, turn);
        text.trim_in_place();
        text.make_ascii_lowercase();
        let took = (text.as_ptr().addr(), text.capacity());
        made_new += usize::from(first.is_some_and(|first| first != took));
        first.get_or_insert(took);
        kept_bytes += text.len();
    }
    let pooled_nanos = clock::elapsed_nanos(started);
    let started = clock::start();
    let mut fresh_bytes = 0;
    for turn in 0..TURNS {
        let mut text = String::new();
        readout(&mut text, turn);
        let lowered = text.trim().to_ascii_lowercase();
        fresh_bytes += lowered.len();
    }
    let fresh_nanos = clock::elapsed_nanos(started);

    println!("text worked in place across {TURNS} turns: formatted, trimmed, and lowered");
    println!("| mode | allocations after the first turn | wall clock micros |");
    println!("|---|---|---|");
    let fresh_made = 2 * (TURNS - 1);
    println!("| before: new String, trim().to_ascii_lowercase() | at least {fresh_made} | {} |", fresh_nanos / 1000);
    println!("| after: Utf8Buffer, trim_in_place, make_ascii_lowercase | {made_new} | {} |", pooled_nanos / 1000);
    assert_eq!(made_new, 0);
    assert_eq!(kept_bytes, fresh_bytes, "both ways write the same text");
}

/// Whether `text`'s bytes are inside the `Str` value itself, rather than in a buffer it points to.
fn held_inline(text: &Str) -> bool {
    let at = ptr::from_ref(text).addr();
    let value = at..at + size_of::<Str>();

    value.contains(&text.as_ptr().addr())
}

#[test]
fn a_short_buffer_of_text_made_a_str_is_held_inline_and_its_buffer_goes_back() {
    // Catches short text made a `Str` on the heap rather than inline, and a buffer that does not go back as the text
    // is taken out, which the next turn would allocate again.
    let mut spares = Spares::default();
    let mut pool = Pool::kept(&mut spares, usize::MAX);
    let mut text = pool.utf8(64);
    text.push_str(&"é".repeat(Str::INLINE_MAX / 2));
    let at = text.as_ptr().addr();

    let made = text.into_str();
    let again = pool.utf8(32);

    assert_eq!(made, "é".repeat(Str::INLINE_MAX / 2));
    assert!(held_inline(&made), "text of at most {} bytes is held inline", Str::INLINE_MAX);
    assert_eq!((again.as_ptr().addr(), again.capacity(), again.as_str()), (at, 64, ""));
}

#[test]
fn a_long_buffer_of_text_made_a_str_is_shared_whole_and_its_buffer_goes_back() {
    // Catches long text cut, changed, or held inline when made a `Str`, one that still points into the pool's buffer,
    // which the pool would hand out again under it, and a buffer freed rather than kept.
    let mut spares = Spares::default();
    let mut pool = Pool::kept(&mut spares, usize::MAX);
    let mut text = pool.utf8(4096);
    let long = "Grüße, 世界! ".repeat(8);
    text.push_str(&long);
    let at = text.as_ptr().addr();

    let made = text.into_str();
    let again = pool.utf8(3000);

    assert!(long.len() > Str::INLINE_MAX);
    assert_eq!(made, long.as_str());
    assert!(!held_inline(&made));
    assert_ne!(made.as_ptr().addr(), at, "the Str does not point into a buffer the pool hands out again");
    assert_eq!((again.as_ptr().addr(), again.capacity(), again.as_str()), (at, 4096, ""));
}

/// A short label, as a turn formats it: padded, and in capitals, to be trimmed and lowered.
fn label(text: &mut impl Write, turn: usize) {
    let _ = write!(text, "  GOLD {turn}  ");
}

#[test]
#[allow(
    clippy::print_stdout,
    clippy::disallowed_methods,
    reason = "a measurement prints its table, timed on the machine's clock, which it never asserts on"
)]
fn a_short_label_made_a_str_from_a_pooled_buffer_allocates_nothing_once_kept() {
    // Catches `into_str` freeing the buffer of a short label rather than giving it back, which would allocate on every
    // turn; measured against a new `String` formatted, trimmed, and made a `Str` each turn, as a retained label was
    // made before a pool handed out buffers of text.
    let mut spares = Spares::default();
    let mut first = None;
    let mut made_new = 0;
    let mut pooled = Vec::with_capacity(TURNS);
    let started = clock::start();
    for turn in 0..TURNS {
        let mut pool = Pool::kept(&mut spares, usize::MAX);
        let mut text = pool.utf8(Str::INLINE_MAX);
        label(&mut text, turn);
        text.trim_in_place();
        text.make_ascii_lowercase();
        let took = (text.as_ptr().addr(), text.capacity());
        made_new += usize::from(first.is_some_and(|first| first != took));
        first.get_or_insert(took);
        pooled.push(text.into_str());
    }
    let pooled_nanos = clock::elapsed_nanos(started);
    let started = clock::start();
    let mut fresh = Vec::with_capacity(TURNS);
    let mut fresh_made = 0;
    for turn in 0..TURNS {
        let mut text = String::new();
        label(&mut text, turn);
        let lowered = text.trim().to_ascii_lowercase();
        fresh_made += usize::from(text.capacity() > 0) + usize::from(lowered.capacity() > 0);
        fresh.push(Str::from_owned(lowered));
    }
    let fresh_nanos = clock::elapsed_nanos(started);

    println!("a short label made a Str across {TURNS} turns: formatted, trimmed, and lowered");
    println!("| mode | buffers allocated | after the first turn | wall clock micros |");
    println!("|---|---|---|---|");
    let fresh_after = fresh_made - fresh_made / TURNS;
    let (fresh_micros, pooled_micros) = (fresh_nanos / 1000, pooled_nanos / 1000);
    println!(
        "| before: new String, trim().to_ascii_lowercase(), Str::from_owned | {fresh_made} | {fresh_after} | {fresh_micros} |"
    );
    println!("| after: Pool::utf8, trim_in_place, make_ascii_lowercase, into_str | 1 | {made_new} | {pooled_micros} |");
    assert_eq!(made_new, 0);
    assert_eq!(fresh_made, 2 * TURNS, "each turn before allocates its String and its lowered copy");
    assert!(pooled.iter().all(held_inline), "every label is held inline");
    assert_eq!(pooled, fresh, "both ways make the same labels");
}
