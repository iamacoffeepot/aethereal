use super::*;
use crate::Spares;
use core::fmt::Write;
use std::println;
use std::time::Instant;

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
    let started = Instant::now();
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
    let pooled_nanos = started.elapsed().as_nanos();
    let started = Instant::now();
    let mut fresh_bytes = 0;
    for turn in 0..TURNS {
        let mut text = String::new();
        readout(&mut text, turn);
        let lowered = text.trim().to_ascii_lowercase();
        fresh_bytes += lowered.len();
    }
    let fresh_nanos = started.elapsed().as_nanos();

    println!("text worked in place across {TURNS} turns: formatted, trimmed, and lowered");
    println!("| mode | allocations after the first turn | wall clock micros |");
    println!("|---|---|---|");
    let fresh_made = 2 * (TURNS - 1);
    println!("| before: new String, trim().to_ascii_lowercase() | at least {fresh_made} | {} |", fresh_nanos / 1000);
    println!("| after: Utf8Buffer, trim_in_place, make_ascii_lowercase | {made_new} | {} |", pooled_nanos / 1000);
    assert_eq!(made_new, 0);
    assert_eq!(kept_bytes, fresh_bytes, "both ways write the same text");
}
