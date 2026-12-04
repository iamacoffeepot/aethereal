//! Standard `aethereal` host imports and 15 `aethereal_*` guest ABI exports shared via
//! `aethereal_actor::guest_dynamic!` (ADR-0015, ADR-0066).

use crate::{CALLS, MADE};
use aethereal_actor::Declared;
use aethereal_actor::guest::{Calls, Type};
use alloc::boxed::Box;

fn made() -> &'static [Type] {
    MADE.with(|cell| *cell.get().expect("quine_rt_finalize was called at module start"))
}

fn calls() -> &'static Calls {
    CALLS.with(|cell| *cell.get().expect("quine_rt_finalize was called at module start"))
}

aethereal_actor::guest_dynamic!(calls_fn: make_calls, made: made(), calls: calls());

pub fn leak_calls(declared_slice: &'static [&'static Declared]) -> &'static Calls {
    Box::leak(Box::new(make_calls(declared_slice)))
}
