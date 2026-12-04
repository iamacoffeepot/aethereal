//! Pre-compiled WebAssembly runtime shell wrapped by Quine-compiled guest modules (ADR-0066).
//!
//! Shares the 30 `aethereal` host imports and 15 `aethereal_*` guest ABI exports from `aethereal_actor::guest_dynamic!`,
//! backed by `guest::Type::dynamic`. Quine's WASM splicer appends user actor code, passive `Data` segments, indirect
//! function table entries, and a WASM `Start` function that registers each actor's hooks via
//! [`quine_rt_init_declared`], [`quine_rt_register_actor`], and [`quine_rt_finalize`].

#![cfg(target_family = "wasm")]

extern crate alloc;

mod actor;
mod codec;
mod effects;
mod exports;
mod math;
mod memory;

use aethereal_actor::guest::{Calls, Type};
use aethereal_actor::{Declared, DynamicBeginning, DynamicEnding, DynamicTurn, Fault, Within, section};
use aethereal_data::{Budget, KindId, NamedFields, Reader, SchemaNodes, Writer};
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::cell::{Cell, OnceCell, RefCell};
use core::ptr;

pub use codec::{
    quine_rt_old_field, quine_rt_reader_read_bytes, quine_rt_reader_remaining, quine_rt_writer_write_bytes,
};
pub use effects::{
    quine_rt_answer_raw, quine_rt_ask_raw, quine_rt_close, quine_rt_hold_raw, quine_rt_item_context, quine_rt_log,
    quine_rt_me, quine_rt_now, quine_rt_reply_raw, quine_rt_resolve, quine_rt_send_raw, quine_rt_set_fault,
    quine_rt_source, quine_rt_subscribe_raw, quine_rt_unsubscribe_raw, quine_rt_wall_time, quine_rt_watch,
};
pub use math::{
    quine_rt_f32_cos, quine_rt_f32_exp, quine_rt_f32_hypot, quine_rt_f32_log2, quine_rt_f32_max, quine_rt_f32_min,
    quine_rt_f32_mul_add, quine_rt_f32_round, quine_rt_f32_sin, quine_rt_f64_cos, quine_rt_f64_exp, quine_rt_f64_hypot,
    quine_rt_f64_log2, quine_rt_f64_max, quine_rt_f64_min, quine_rt_f64_mul_add, quine_rt_f64_round, quine_rt_f64_sin,
};
pub use memory::{quine_rt_alloc, quine_rt_dealloc};

/// Spliced actor `begin` callback: `(ctx_tag, cfg_ptr, cfg_len) -> state_ptr` (`0` = fault for sized state, or when a
/// fault was recorded via [`quine_rt_set_fault`]).
pub type BeginFn = extern "C" fn(u32, u32, u32) -> u32;

/// Spliced actor `turn` callback: `(ctx_tag, state_ptr, item_tag, kind_id, payload_ptr, payload_len) -> status`
/// (`0` = ok, non-zero = fault).
pub type TurnFn = extern "C" fn(u32, u32, u32, u64, u32, u32) -> u32;

/// Spliced actor `end` callback: `(ctx_tag, state_ptr, why_tag) -> status` (`0` = ok, non-zero = fault).
pub type EndFn = extern "C" fn(u32, u32, u32) -> u32;

/// Spliced actor state encoder: `(state_ptr, writer_handle) -> status` (`0` = ok, non-zero = err).
pub type EncodeStateFn = extern "C" fn(u32, u32) -> u32;

/// Spliced actor state decoder: `(reader_handle) -> state_ptr` (`0` = err).
pub type DecodeStateFn = extern "C" fn(u32) -> u32;

/// Spliced actor state destructor: `(state_ptr)`.
pub type DropStateFn = extern "C" fn(u32);

/// Spliced actor upgrade policy callback: `(state_ptr) -> policy` (`0` = `Upgrade::Now`, non-zero = `Upgrade::Later`).
pub type UpgradeFn = extern "C" fn(u32) -> u32;

/// Spliced actor schema-evolving `take_over` callback: `() -> state_ptr` (`0` = migration failed). Reads surviving
/// fields from the old state by name via [`quine_rt_old_field`].
pub type TakeOverFn = extern "C" fn() -> u32;

/// Registered runtime metadata and indirect-table callbacks for one spliced Quine actor type.
#[derive(Clone, Copy)]
pub(crate) struct ActorHooks {
    pub(crate) declared: &'static Declared,
    pub(crate) state_size: u32,
    pub(crate) state_align: u32,
    pub(crate) begin: Option<BeginFn>,
    pub(crate) turn: Option<TurnFn>,
    pub(crate) end: Option<EndFn>,
    pub(crate) encode_state: Option<EncodeStateFn>,
    pub(crate) decode_state: Option<DecodeStateFn>,
    pub(crate) drop_state: Option<DropStateFn>,
    pub(crate) upgrade: Option<UpgradeFn>,
    pub(crate) take_over: Option<TakeOverFn>,
}

/// Active turn, beginning, or ending context lent to spliced callbacks during one synchronous call.
#[derive(Clone, Copy)]
pub(crate) enum ActiveContext {
    None,
    Beginning(*mut DynamicBeginning<'static>),
    Turn { ptr: *mut DynamicTurn<'static>, ctx_ptr: u32, ctx_len: u32 },
    Ending(*mut DynamicEnding<'static>),
}

/// Active old-state view lent to [`quine_rt_old_field`] during a schema-evolving `take_over` callback.
pub(crate) struct OldStateView<'a> {
    pub(crate) fields: NamedFields<'a>,
    pub(crate) target: &'a SchemaNodes,
}

thread_local! {
    pub(crate) static DECLARED: RefCell<Vec<&'static Declared>> = const { RefCell::new(Vec::new()) };
    pub(crate) static HOOKS: RefCell<Vec<ActorHooks>> = const { RefCell::new(Vec::new()) };
    pub(crate) static MADE: OnceCell<&'static [Type]> = const { OnceCell::new() };
    pub(crate) static CALLS: OnceCell<&'static Calls> = const { OnceCell::new() };
    pub(crate) static ACTIVE_CTX: Cell<ActiveContext> = const { Cell::new(ActiveContext::None) };
    pub(crate) static ACTIVE_WRITER: Cell<*mut Writer<'static, Within>> = const { Cell::new(ptr::null_mut()) };
    pub(crate) static ACTIVE_READER: Cell<*mut Reader<'static, Within>> = const { Cell::new(ptr::null_mut()) };
    pub(crate) static ACTIVE_OLD_STATE: Cell<*const OldStateView<'static>> = const { Cell::new(ptr::null()) };
    pub(crate) static LAST_FAULT: RefCell<Option<Fault>> = const { RefCell::new(None) };
}

pub(crate) fn kind_id_bits(id: KindId) -> u64 {
    u64::from_le_bytes(id.plain_bytes())
}

pub(crate) fn kind_id_from_bits(bits: u64) -> KindId {
    KindId::from_plain_bytes(bits.to_le_bytes())
}

pub(crate) fn hooks_for(id: KindId) -> Option<ActorHooks> {
    HOOKS.with(|cell| cell.borrow().iter().copied().find(|entry| entry.declared.id() == id))
}

pub(crate) fn clear_fault() {
    LAST_FAULT.with(|cell| {
        *cell.borrow_mut() = None;
    });
}

pub(crate) fn take_fault() -> Fault {
    LAST_FAULT
        .with(|cell| cell.borrow_mut().take())
        .unwrap_or_else(|| Fault::of_parts(kind_id_from_bits(0), Vec::new()))
}

/// Decodes and leaks `Vec<section::Made>` from linear memory `(ptr, len)` (populated from passive data via
/// `memory.init`), preparing `Declared` descriptors for [`quine_rt_register_actor`] and [`quine_rt_finalize`].
///
/// # Panics
///
/// Panics if the spliced `aethereal.declared` payload fails to decode.
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_init_declared(ptr: u32, len: u32) {
    // SAFETY: spliced start function passes a valid buffer allocated via `quine_rt_alloc` + `memory.init`.
    let bytes = unsafe { memory::guest_slice(ptr, len) };
    let mut budget = Budget::new(bytes.len().saturating_mul(8).max(4096));
    let made = section::read(bytes, &mut budget).expect("spliced aethereal.declared bytes are valid");
    DECLARED.with(|cell| {
        let mut list = cell.borrow_mut();
        list.clear();
        for entry in made {
            list.push(entry.leak());
        }
    });
}

/// Registers indirect-table hooks for actor index `actor_idx` (matching the order in `aethereal.declared`).
/// Passing `0` for any function-pointer argument leaves that hook unset (`None`).
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "flat C ABI registration call emitted by the WASM splicer")]
pub extern "C" fn quine_rt_register_actor(
    actor_idx: u32,
    state_size: u32,
    state_align: u32,
    begin: Option<BeginFn>,
    turn: Option<TurnFn>,
    end: Option<EndFn>,
    encode_state: Option<EncodeStateFn>,
    decode_state: Option<DecodeStateFn>,
    drop_state: Option<DropStateFn>,
    upgrade: Option<UpgradeFn>,
    take_over: Option<TakeOverFn>,
) {
    let declared = DECLARED.with(|cell| cell.borrow()[actor_idx as usize]);
    HOOKS.with(|cell| {
        cell.borrow_mut().push(ActorHooks {
            declared,
            state_size,
            state_align: state_align.max(1),
            begin,
            turn,
            end,
            encode_state,
            decode_state,
            drop_state,
            upgrade,
            take_over,
        });
    });
}

/// Finalizes `MADE` and `CALLS` after all actors have been registered by the spliced `start` function.
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_finalize() {
    let declared_slice: &'static [&'static Declared] =
        DECLARED.with(|cell| Box::leak(cell.borrow().clone().into_boxed_slice()));
    let types: Vec<Type> = declared_slice
        .iter()
        .map(|&declared| Type::dynamic(declared, actor::dyn_begin, actor::dyn_take_in, actor::dyn_take_over))
        .collect();
    let made_slice: &'static [Type] = Box::leak(types.into_boxed_slice());
    let calls: &'static Calls = exports::leak_calls(declared_slice);

    MADE.with(|cell| {
        let _ = cell.set(made_slice);
    });
    CALLS.with(|cell| {
        let _ = cell.set(calls);
    });
}
