//! Pre-compiled WebAssembly runtime shell wrapped by Quine-compiled guest modules (ADR-0066).
//!
//! Exports the 15 `aethereal_*` guest entry points and imports the 28 `aethereal` host functions directly from
//! `aethereal-actor::guest`, backed by `guest::Type::dynamic`. Quine's WASM splicer appends user actor code, passive
//! `Data` segments, indirect function table entries, and a WASM `Start` function that registers each actor's hooks
//! via [`quine_rt_init_declared`], [`quine_rt_register_actor`], and [`quine_rt_finalize`].

#![cfg(target_family = "wasm")]

extern crate alloc;

use aethereal_actor::guest::{
    Calls, DynamicActor, Type, begin_at, drop_at, end_at, given_seat, holders_out, inbox, out, pins_out, put_utf8_with,
    put_with, read_limit_at, reread_at, take_in_at, take_out_at, take_over_at, turns, upgrade_at,
};
use aethereal_actor::{
    Actors, BlobId, Closing, Declared, Due, DynamicBeginning, DynamicEnding, DynamicTurn, ErasedActorRef, Fault,
    HostPuts, How, Item, Level, Owed, Preparing, Refused, Runs, SeatNumber, Seated, Time, Turning, Upgrade, Why,
    Within, Written, section,
};
use aethereal_data::{
    ActorId, ActorPath, Budget, Decode, DecodeError, EncodeError, KindId, Reader, Schema, SchemaNodes, Shape, Writer,
    from_bytes, to_bytes,
};
use alloc::alloc::{Layout, alloc, dealloc};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{Cell, OnceCell, RefCell};
use core::{ptr, slice, str};

/// Spliced actor `begin` callback: `(ctx_tag, cfg_ptr, cfg_len) -> state_ptr` (`0` = fault).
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

/// Spliced actor upgrade policy callback: `(state_ptr) -> policy` (`0` = Now, `1` = Never, `2` = Later).
pub type UpgradeFn = extern "C" fn(u32) -> u32;

/// Context tag passed to spliced callbacks while [`DynamicBeginning`] is active.
const CTX_BEGINNING: u32 = 1;
/// Context tag passed to spliced callbacks while [`DynamicTurn`] is active.
const CTX_TURN: u32 = 2;
/// Context tag passed to spliced callbacks while [`DynamicEnding`] is active.
const CTX_ENDING: u32 = 3;

/// Item tags passed to [`TurnFn`].
const ITEM_MAIL: u32 = 0;
const ITEM_ENDED: u32 = 1;
const ITEM_ANSWER: u32 = 2;
const ITEM_UNANSWERED: u32 = 3;

/// Registered runtime metadata and indirect-table callbacks for one spliced Quine actor type.
#[derive(Clone, Copy)]
struct ActorHooks {
    declared: &'static Declared,
    state_size: u32,
    state_align: u32,
    begin: Option<BeginFn>,
    turn: Option<TurnFn>,
    end: Option<EndFn>,
    encode_state: Option<EncodeStateFn>,
    decode_state: Option<DecodeStateFn>,
    drop_state: Option<DropStateFn>,
    upgrade: Option<UpgradeFn>,
}

/// Active turn/begin/end context lent to spliced callbacks for the duration of one synchronous call.
#[derive(Clone, Copy)]
enum ActiveContext {
    None,
    Beginning(*mut DynamicBeginning<'static>),
    Turn { ptr: *mut DynamicTurn<'static>, ctx_ptr: u32, ctx_len: u32 },
    Ending(*mut DynamicEnding<'static>),
}

/// RAII guard restoring [`ACTIVE_CTX`] to [`ActiveContext::None`] when a callback returns.
struct ContextGuard;

impl Drop for ContextGuard {
    fn drop(&mut self) {
        ACTIVE_CTX.set(ActiveContext::None);
    }
}

/// RAII guard restoring [`ACTIVE_WRITER`] to null when an `encode_state` callback returns.
struct WriterGuard;

impl Drop for WriterGuard {
    fn drop(&mut self) {
        ACTIVE_WRITER.set(ptr::null_mut());
    }
}

/// RAII guard restoring [`ACTIVE_READER`] to null when a `decode_state` callback returns.
struct ReaderGuard;

impl Drop for ReaderGuard {
    fn drop(&mut self) {
        ACTIVE_READER.set(ptr::null_mut());
    }
}

thread_local! {
    static DECLARED: RefCell<Vec<&'static Declared>> = const { RefCell::new(Vec::new()) };
    static HOOKS: RefCell<Vec<ActorHooks>> = const { RefCell::new(Vec::new()) };
    static MADE: OnceCell<&'static [Type]> = const { OnceCell::new() };
    static CALLS: OnceCell<&'static Calls> = const { OnceCell::new() };
    static ACTIVE_CTX: Cell<ActiveContext> = const { Cell::new(ActiveContext::None) };
    static ACTIVE_WRITER: Cell<*mut Writer<'static, Within>> = const { Cell::new(ptr::null_mut()) };
    static ACTIVE_READER: Cell<*mut Reader<'static, Within>> = const { Cell::new(ptr::null_mut()) };
    static TAKE_OVER_HOOKS: Cell<Option<ActorHooks>> = const { Cell::new(None) };
    static LAST_FAULT: RefCell<Option<Fault>> = const { RefCell::new(None) };
}

#[link(wasm_import_module = "aethereal")]
unsafe extern "C" {
    safe fn aethereal_child(parent: u64, naming: u32, len: u32) -> u64;
    safe fn aethereal_child_seat(id: u64) -> u64;
    safe fn aethereal_has_made(id: u64) -> u32;
    safe fn aethereal_resolve(path: u32, len: u32, seated: u32) -> u32;
    safe fn aethereal_reach(path: u32, len: u32, kind: u64, seated: u32);
    safe fn aethereal_reach_child(parent: u64, naming: u32, len: u32, kind: u64, seated: u32) -> u32;
    safe fn aethereal_is_live(id: u64) -> u32;
    safe fn aethereal_lists(id: u64, kinds: u32, len: u32) -> u32;
    safe fn aethereal_sent_is(item: u32, actor_type: u64) -> u32;
    safe fn aethereal_sent_proves(item: u32, source: u64, relying: u32, len: u32) -> u32;
    safe fn aethereal_proves(turn: u32, by: u64, id: u64, relying: u32, len: u32) -> u32;
    safe fn aethereal_reads(turn: u32, by: u64, id: u64, seat: u64, relying: u32, len: u32) -> u32;
    safe fn aethereal_rely(turn: u32, by: u64, id: u64, relying: u32, len: u32);
    safe fn aethereal_held(id: u64) -> u32;
    safe fn aethereal_take_seat() -> u64;
    safe fn aethereal_give_back_seat(seat: u64);
    safe fn aethereal_spawn(spawning: u32, len: u32) -> u64;
    safe fn aethereal_refusal(fault: u32);
    safe fn aethereal_blob_len(engine: u32, bits: u64) -> u64;
    safe fn aethereal_blob_read(engine: u32, bits: u64, at: u32);
    safe fn aethereal_blob_hash(engine: u32, bits: u64, at: u32) -> u32;
    safe fn aethereal_put(at: u32, len: u32, id: u32) -> u64;
    safe fn aethereal_put_utf8(at: u32, len: u32, id: u32) -> u64;
    safe fn aethereal_now() -> u64;
    safe fn aethereal_wall_time() -> u64;
    safe fn aethereal_runs_stage(stage: u64) -> u32;
    safe fn aethereal_head(kind: u32, len: u32, blob: u32) -> u32;
    safe fn aethereal_recent_len(since: u64) -> u32;
    safe fn aethereal_engine_stats_len() -> u32;
    safe fn aethereal_reply_read(at: u32);
}

fn host_put(bytes: &[u8]) -> Result<BlobId, Refused> {
    put_with(aethereal_put, bytes)
}

fn host_put_utf8(text: &str) -> Result<BlobId, Refused> {
    put_utf8_with(aethereal_put_utf8, text)
}

fn host_take_seat() -> SeatNumber {
    given_seat(aethereal_take_seat())
}

fn host_give_back_seat(seat: SeatNumber) {
    aethereal_give_back_seat(seat.number());
}

fn made() -> &'static [Type] {
    MADE.with(|cell| *cell.get().expect("quine_rt_finalize was called at module start"))
}

fn calls() -> &'static Calls {
    CALLS.with(|cell| *cell.get().expect("quine_rt_finalize was called at module start"))
}

fn hooks_for(id: KindId) -> Option<ActorHooks> {
    HOOKS.with(|cell| cell.borrow().iter().copied().find(|entry| entry.declared.id() == id))
}

fn slice_ptr(bytes: &[u8]) -> u32 {
    if bytes.is_empty() {
        0
    } else {
        u32::try_from(bytes.as_ptr() as usize).unwrap_or(0)
    }
}

fn kind_id_bits(id: KindId) -> u64 {
    u64::from_le_bytes(id.plain_bytes())
}

fn kind_id_from_bits(bits: u64) -> KindId {
    let mut budget = Budget::new(16);
    from_bytes::<KindId>(&bits.to_le_bytes(), &mut budget).expect("8-byte KindId always decodes")
}

fn erased_ref_from_parts(actor_id: u64, seat: u64) -> ErasedActorRef {
    let mut raw = Vec::with_capacity(16);
    raw.extend_from_slice(&actor_id.to_le_bytes());
    raw.extend_from_slice(&seat.to_le_bytes());
    Written::new(raw, Vec::new()).read::<ErasedActorRef>(32).expect("16-byte ErasedActorRef always decodes")
}

fn take_fault() -> Fault {
    LAST_FAULT
        .with(|cell| cell.borrow_mut().take())
        .unwrap_or_else(|| Fault::of_parts(kind_id_from_bits(0), Vec::new()))
}

/// Reads a guest linear memory slice `(ptr, len)`.
///
/// # Safety
///
/// `ptr` must point to at least `len` readable bytes within the module's linear memory (when `len > 0`).
unsafe fn guest_slice<'a>(ptr: u32, len: u32) -> &'a [u8] {
    if len == 0 {
        return &[];
    }
    // SAFETY: caller guarantees `(ptr, len)` is valid readable linear memory.
    unsafe { slice::from_raw_parts(ptr as *const u8, len as usize) }
}

/// Reads a mutable guest linear memory slice `(ptr, len)`.
///
/// # Safety
///
/// `ptr` must point to at least `len` writable, non-aliased bytes within the module's linear memory (when `len > 0`).
unsafe fn guest_slice_mut<'a>(ptr: u32, len: u32) -> &'a mut [u8] {
    if len == 0 {
        return &mut [];
    }
    // SAFETY: caller guarantees `(ptr, len)` is valid writable non-aliased linear memory.
    unsafe { slice::from_raw_parts_mut(ptr as *mut u8, len as usize) }
}

/// Live Quine actor instance holding a heap-allocated state buffer and its registered [`ActorHooks`].
struct QuineActor {
    hooks: ActorHooks,
    state_ptr: u32,
}

impl Drop for QuineActor {
    fn drop(&mut self) {
        if self.state_ptr == 0 {
            return;
        }
        if let Some(drop_fn) = self.hooks.drop_state {
            drop_fn(self.state_ptr);
        } else if self.hooks.state_size > 0 {
            quine_rt_dealloc(self.state_ptr, self.hooks.state_size, self.hooks.state_align);
        }
        self.state_ptr = 0;
    }
}

impl Runs for QuineActor {
    fn declared(&self) -> &'static Declared {
        self.hooks.declared
    }

    fn prepares(&self) -> bool {
        false
    }

    fn prepare(&mut self, _: Preparing<'_>) {}

    fn turn(&mut self, item: Item<'_>, turning: Turning<'_>) -> Result<(), Fault> {
        let mut turn = turning.into_dynamic(self.hooks.declared);
        let Some(turn_fn) = self.hooks.turn else {
            return turn.settled();
        };

        let ended_bytes: Vec<u8>;
        let (item_tag, kind_id, payload, ask_ctx): (u32, u64, &[u8], &[u8]) = match &item {
            Item::Mail(mail) => (ITEM_MAIL, kind_id_bits(mail.kind()), mail.bytes(), &[]),
            Item::Ended(ended) => {
                let mut buf = Vec::with_capacity(24);
                let seated = ended.actor().seated();
                buf.extend_from_slice(&seated.id.bits().to_le_bytes());
                buf.extend_from_slice(&seated.seat.number().to_le_bytes());
                match ended.how() {
                    How::Closed => buf.extend_from_slice(&0u32.to_le_bytes()),
                    How::Failed(fault) => {
                        buf.extend_from_slice(&1u32.to_le_bytes());
                        buf.extend_from_slice(&fault.kind().plain_bytes());
                        buf.extend_from_slice(fault.bytes());
                    }
                    How::Earlier => buf.extend_from_slice(&2u32.to_le_bytes()),
                }
                ended_bytes = buf;
                (ITEM_ENDED, 0, &ended_bytes, &[])
            }
            Item::Answer { mail, asking } => {
                (ITEM_ANSWER, kind_id_bits(mail.kind()), mail.bytes(), asking.context.bytes())
            }
            Item::Unanswered { mail, asking } => {
                (ITEM_UNANSWERED, kind_id_bits(mail.kind()), mail.bytes(), asking.context.bytes())
            }
        };

        let turn_ptr: *mut DynamicTurn<'static> = ptr::from_mut(&mut turn).cast();
        let ctx_ptr = slice_ptr(ask_ctx);
        let ctx_len = u32::try_from(ask_ctx.len()).unwrap_or(u32::MAX);
        let payload_ptr = slice_ptr(payload);
        let payload_len = u32::try_from(payload.len()).unwrap_or(u32::MAX);

        ACTIVE_CTX.set(ActiveContext::Turn { ptr: turn_ptr, ctx_ptr, ctx_len });
        let guard = ContextGuard;
        let status = turn_fn(CTX_TURN, self.state_ptr, item_tag, kind_id, payload_ptr, payload_len);
        drop(guard);

        if status != 0 {
            return Err(take_fault());
        }
        turn.settled()
    }

    fn end(self: Box<Self>, closing: Closing<'_>) -> Result<(), Fault> {
        let mut ending = closing.into_dynamic(self.hooks.declared);
        let Some(end_fn) = self.hooks.end else {
            return Ok(());
        };
        let why_tag = match ending.why() {
            Why::Closed => 0,
            Why::Faulted => 1,
        };
        let ending_ptr: *mut DynamicEnding<'static> = ptr::from_mut(&mut ending).cast();
        ACTIVE_CTX.set(ActiveContext::Ending(ending_ptr));
        let guard = ContextGuard;
        let status = end_fn(CTX_ENDING, self.state_ptr, why_tag);
        drop(guard);

        if status != 0 {
            return Err(take_fault());
        }
        Ok(())
    }
}

impl DynamicActor for QuineActor {
    fn upgrade(&self) -> Upgrade {
        let Some(upgrade_fn) = self.hooks.upgrade else {
            return Upgrade::Now;
        };
        if upgrade_fn(self.state_ptr) == 0 {
            Upgrade::Now
        } else {
            Upgrade::Later
        }
    }

    fn encode_state(&self, out: &mut Writer<'_, Within>) -> Result<(), EncodeError> {
        if let Some(encode_fn) = self.hooks.encode_state {
            let writer_ptr: *mut Writer<'static, Within> = ptr::from_mut(out).cast();
            ACTIVE_WRITER.set(writer_ptr);
            let guard = WriterGuard;
            let status = encode_fn(self.state_ptr, 1);
            drop(guard);
            if status != 0 {
                return Err(EncodeError::NotCarried { name: "quine.encode_state" });
            }
            return Ok(());
        }
        if self.hooks.state_size > 0 && self.state_ptr != 0 {
            // SAFETY: `state_ptr` was allocated with `hooks.state_size` bytes for this actor instance.
            let raw = unsafe { guest_slice(self.state_ptr, self.hooks.state_size) };
            out.bytes().extend_from_slice(raw);
        }
        Ok(())
    }
}

fn dyn_begin(
    declared: &'static Declared,
    config: &mut Reader<'_, Actors>,
    begin: &mut DynamicBeginning<'_>,
) -> Result<Box<dyn DynamicActor>, Fault> {
    let hooks = hooks_for(declared.id()).ok_or_else(|| Fault::of_parts(kind_id_from_bits(0), Vec::new()))?;
    let state_ptr = if let Some(begin_fn) = hooks.begin {
        let cfg = config.input();
        let cfg_ptr = slice_ptr(cfg);
        let cfg_len = u32::try_from(cfg.len()).unwrap_or(u32::MAX);
        let begin_ptr: *mut DynamicBeginning<'static> = ptr::from_mut(begin).cast();
        ACTIVE_CTX.set(ActiveContext::Beginning(begin_ptr));
        let guard = ContextGuard;
        let ptr = begin_fn(CTX_BEGINNING, cfg_ptr, cfg_len);
        drop(guard);
        if ptr == 0 && hooks.state_size > 0 {
            return Err(take_fault());
        }
        if ptr == 0 && LAST_FAULT.with(|cell| cell.borrow().is_some()) {
            return Err(take_fault());
        }
        ptr
    } else if hooks.state_size > 0 {
        quine_rt_alloc(hooks.state_size, hooks.state_align)
    } else {
        0
    };

    Ok(Box::new(QuineActor { hooks, state_ptr }))
}

fn dyn_take_in(
    declared: &'static Declared,
    reader: &mut Reader<'_, Within>,
) -> Result<Box<dyn DynamicActor>, DecodeError> {
    let hooks = hooks_for(declared.id()).ok_or(DecodeError::UnexpectedEnd)?;
    let state_ptr = decode_actor_state(hooks, reader)?;
    Ok(Box::new(QuineActor { hooks, state_ptr }))
}

/// Adapter decoding a dynamic actor's state through [`Written::read`] using [`TAKE_OVER_HOOKS`].
struct TakeOverState(u32);

impl Schema for TakeOverState {
    const SHAPE: Shape = <() as Schema>::SHAPE;
}

impl Decode<Within> for TakeOverState {
    fn decode(reader: &mut Reader<'_, Within>) -> Result<Self, DecodeError> {
        let hooks = TAKE_OVER_HOOKS.get().ok_or(DecodeError::UnexpectedEnd)?;
        decode_actor_state(hooks, reader).map(Self)
    }
}

fn dyn_take_over(
    declared: &'static Declared,
    state: &Written,
    schema: &SchemaNodes,
    read_limit: usize,
) -> Result<Box<dyn DynamicActor>, String> {
    let hooks = hooks_for(declared.id()).ok_or_else(|| String::from("quine actor hooks not registered"))?;
    let current = declared.state().nodes();
    if *schema == *current {
        TAKE_OVER_HOOKS.set(Some(hooks));
        let decoded = state.read::<TakeOverState>(read_limit);
        TAKE_OVER_HOOKS.set(None);
        let TakeOverState(state_ptr) = decoded.map_err(|error| alloc::format!("{error}"))?;
        return Ok(Box::new(QuineActor { hooks, state_ptr }));
    }
    Err(String::from("schema-evolving Quine take_over requires a migration handler"))
}

fn decode_actor_state(hooks: ActorHooks, reader: &mut Reader<'_, Within>) -> Result<u32, DecodeError> {
    if let Some(decode_fn) = hooks.decode_state {
        let reader_ptr: *mut Reader<'static, Within> = ptr::from_mut(reader).cast();
        ACTIVE_READER.set(reader_ptr);
        let guard = ReaderGuard;
        let ptr = decode_fn(1);
        drop(guard);
        if ptr == 0 && hooks.state_size > 0 {
            return Err(DecodeError::UnexpectedEnd);
        }
        return Ok(ptr);
    }
    let size = hooks.state_size as usize;
    if size == 0 {
        return Ok(0);
    }
    let input = reader.input();
    if input.len() < size {
        return Err(DecodeError::UnexpectedEnd);
    }
    let (bytes, rest) = input.split_at(size);
    *input = rest;
    let ptr = quine_rt_alloc(hooks.state_size, hooks.state_align);
    if ptr == 0 {
        return Err(DecodeError::UnexpectedEnd);
    }
    // SAFETY: `ptr` was just allocated by `quine_rt_alloc` with `hooks.state_size` writable bytes.
    let dst = unsafe { guest_slice_mut(ptr, hooks.state_size) };
    dst.copy_from_slice(bytes);
    Ok(ptr)
}

// -----------------------------------------------------------------------------
// Registration entry points called by the spliced WASM `start` function
// -----------------------------------------------------------------------------

/// Decodes and leaks `Vec<section::Made>` from linear memory `(ptr, len)` (populated from passive data via
/// `memory.init`), preparing `Declared` descriptors for [`quine_rt_register_actor`] and [`quine_rt_finalize`].
///
/// # Panics
///
/// Panics if the spliced `aethereal.declared` payload fails to decode.
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_init_declared(ptr: u32, len: u32) {
    // SAFETY: spliced start function passes a valid buffer allocated via `quine_rt_alloc` + `memory.init`.
    let bytes = unsafe { guest_slice(ptr, len) };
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
) {
    let declared = DECLARED.with(|cell| {
        let list = cell.borrow();
        list[actor_idx as usize]
    });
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
        });
    });
}

/// Finalizes `MADE` and `CALLS` after all actors have been registered by the spliced `start` function.
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_finalize() {
    let declared_slice: &'static [&'static Declared] =
        DECLARED.with(|cell| Box::leak(cell.borrow().clone().into_boxed_slice()));
    let types: Vec<Type> =
        declared_slice.iter().map(|&declared| Type::dynamic(declared, dyn_begin, dyn_take_in, dyn_take_over)).collect();
    let made_slice: &'static [Type] = Box::leak(types.into_boxed_slice());

    let calls: &'static Calls = Box::leak(Box::new(Calls {
        child: aethereal_child,
        child_seat: aethereal_child_seat,
        has_made: aethereal_has_made,
        resolve: aethereal_resolve,
        reach: aethereal_reach,
        reach_child: aethereal_reach_child,
        is_live: aethereal_is_live,
        lists: aethereal_lists,
        sent_is: aethereal_sent_is,
        sent_proves: aethereal_sent_proves,
        proves: aethereal_proves,
        reads: aethereal_reads,
        rely: aethereal_rely,
        held: aethereal_held,
        take: host_take_seat,
        give_back: host_give_back_seat,
        spawn: aethereal_spawn,
        refusal: aethereal_refusal,
        made: declared_slice,
        blob_len: aethereal_blob_len,
        blob_read: aethereal_blob_read,
        blob_hash: aethereal_blob_hash,
        put: HostPuts { bytes: host_put, text: host_put_utf8 },
        now: aethereal_now,
        wall_time: aethereal_wall_time,
        runs_stage: aethereal_runs_stage,
        head: aethereal_head,
        recent_len: aethereal_recent_len,
        engine_stats_len: aethereal_engine_stats_len,
        reply_read: aethereal_reply_read,
    }));

    MADE.with(|cell| {
        let _ = cell.set(made_slice);
    });
    CALLS.with(|cell| {
        let _ = cell.set(calls);
    });
}

// -----------------------------------------------------------------------------
// Heap allocator helpers (used by passive-data memory.init and state storage)
// -----------------------------------------------------------------------------

/// Allocates `len` bytes aligned to `align` on the Rust WASM allocator.
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_alloc(len: u32, align: u32) -> u32 {
    let align = align.max(1) as usize;
    let Ok(layout) = Layout::from_size_align(len as usize, align) else {
        return 0;
    };
    if layout.size() == 0 {
        return u32::try_from(align).unwrap_or(1);
    }
    // SAFETY: `layout` has non-zero size and valid power-of-two alignment checked above.
    let ptr = unsafe { alloc(layout) };
    u32::try_from(ptr as usize).unwrap_or(0)
}

/// Frees a block previously allocated by [`quine_rt_alloc`].
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_dealloc(ptr: u32, len: u32, align: u32) {
    if ptr == 0 || len == 0 {
        return;
    }
    let align = align.max(1) as usize;
    if let Ok(layout) = Layout::from_size_align(len as usize, align) {
        // SAFETY: caller passes the exact pointer and layout returned by `quine_rt_alloc`.
        unsafe { dealloc(ptr as *mut u8, layout) };
    }
}

// -----------------------------------------------------------------------------
// Active turn / beginning / ending effect helpers
// -----------------------------------------------------------------------------

/// Logs UTF-8 bytes `(ptr, len)` at `level` (`0=Debug, 1=Info, 2=Warn, 3=Error`).
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_log(level: u32, ptr: u32, len: u32) {
    let level = match level {
        0 => Level::Debug,
        2 => Level::Warn,
        3 => Level::Error,
        _ => Level::Info,
    };
    // SAFETY: caller passes valid UTF-8 linear memory bytes.
    let bytes = unsafe { guest_slice(ptr, len) };
    let text = str::from_utf8(bytes).unwrap_or("<invalid utf-8>");
    match ACTIVE_CTX.get() {
        ActiveContext::Beginning(ctx) => {
            // SAFETY: `ctx` is live for the duration of the active synchronous `dyn_begin` call.
            unsafe { (*ctx).log(level, text) };
        }
        ActiveContext::Turn { ptr: ctx, .. } => {
            // SAFETY: `ctx` is live for the duration of the active synchronous `turn` call.
            unsafe { (*ctx).log(level, text) };
        }
        ActiveContext::Ending(ctx) => {
            // SAFETY: `ctx` is live for the duration of the active synchronous `end` call.
            unsafe { (*ctx).log(level, text) };
        }
        ActiveContext::None => {}
    }
}

/// Answers the active request turn with pre-encoded ADR-0002 bytes `(ptr, len)` of kind `kind_id`.
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_reply_raw(kind_id: u64, ptr: u32, len: u32) -> u32 {
    let ActiveContext::Turn { ptr: ctx, .. } = ACTIVE_CTX.get() else {
        return 1;
    };
    // SAFETY: caller passes valid readable linear memory slice `(ptr, len)`.
    let raw = unsafe { guest_slice(ptr, len) };
    // SAFETY: `ctx` is live for the duration of the active synchronous `turn` call.
    let res = unsafe { (*ctx).reply_raw(kind_id_from_bits(kind_id), raw) };
    u32::from(res.is_err())
}

/// Sends pre-encoded ADR-0002 bytes `(ptr, len)` of kind `kind_id` to `(actor_id, seat)`.
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_send_raw(actor_id: u64, seat: u64, kind_id: u64, ptr: u32, len: u32) -> u32 {
    let target = erased_ref_from_parts(actor_id, seat);
    // SAFETY: caller passes valid readable linear memory slice `(ptr, len)`.
    let raw = unsafe { guest_slice(ptr, len) };
    let res = match ACTIVE_CTX.get() {
        ActiveContext::Beginning(ctx) => {
            // SAFETY: `ctx` is live for the duration of the active synchronous `dyn_begin` call.
            unsafe { (*ctx).send_raw(target, kind_id_from_bits(kind_id), raw) }
        }
        ActiveContext::Turn { ptr: ctx, .. } => {
            // SAFETY: `ctx` is live for the duration of the active synchronous `turn` call.
            unsafe { (*ctx).send_raw(target, kind_id_from_bits(kind_id), raw) }
        }
        ActiveContext::Ending(ctx) => {
            // SAFETY: `ctx` is live for the duration of the active synchronous `end` call.
            unsafe { (*ctx).send_raw(target, kind_id_from_bits(kind_id), raw) }
        }
        ActiveContext::None => return 1,
    };
    u32::from(res.is_err())
}

/// Sends a request of kind `kind_id` with payload `(payload_ptr, payload_len)` and context `(ctx_ptr, ctx_len)`.
/// `due_ns == 0` encodes [`Due::Never`]; any non-zero value encodes [`Due::Before`].
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "flat C ABI request call emitted by the WASM backend")]
pub extern "C" fn quine_rt_ask_raw(
    actor_id: u64,
    seat: u64,
    kind_id: u64,
    payload_ptr: u32,
    payload_len: u32,
    answer_kind: u64,
    ctx_ptr: u32,
    ctx_len: u32,
    due_ns: u64,
) -> u32 {
    let target = erased_ref_from_parts(actor_id, seat);
    let due = if due_ns == 0 {
        Due::Never
    } else {
        Due::Before(Time::from_nanos(due_ns))
    };
    // SAFETY: caller passes valid readable linear memory slices.
    let raw = unsafe { guest_slice(payload_ptr, payload_len) };
    // SAFETY: caller passes valid readable linear memory slices.
    let context = unsafe { guest_slice(ctx_ptr, ctx_len) };
    let kind = kind_id_from_bits(kind_id);
    let answer = kind_id_from_bits(answer_kind);
    let res = match ACTIVE_CTX.get() {
        ActiveContext::Beginning(ctx) => {
            // SAFETY: `ctx` is live for the duration of the active synchronous `dyn_begin` call.
            unsafe { (*ctx).ask_raw(target, kind, raw, answer, context, due) }
        }
        ActiveContext::Turn { ptr: ctx, .. } => {
            // SAFETY: `ctx` is live for the duration of the active synchronous `turn` call.
            unsafe { (*ctx).ask_raw(target, kind, raw, answer, context, due) }
        }
        ActiveContext::Ending(_) | ActiveContext::None => return 1,
    };
    u32::from(res.is_err())
}

/// Holds the active request, writing 40 bytes `(holder_id, holder_seat, asker_id, asker_seat, request)` into
/// `out_owed_ptr`. Returns `0` on success, `1` if not owed.
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_hold_raw(answer_kind: u64, out_owed_ptr: u32) -> u32 {
    let ActiveContext::Turn { ptr: ctx, .. } = ACTIVE_CTX.get() else {
        return 1;
    };
    // SAFETY: `ctx` is live for the duration of the active synchronous `turn` call.
    let Ok(owed) = (unsafe { (*ctx).hold_raw(kind_id_from_bits(answer_kind)) }) else {
        return 1;
    };
    // SAFETY: caller provides 40 writable bytes at `out_owed_ptr`.
    let out = unsafe { guest_slice_mut(out_owed_ptr, 40) };
    out[0..8].copy_from_slice(&owed.holder.id.bits().to_le_bytes());
    out[8..16].copy_from_slice(&owed.holder.seat.number().to_le_bytes());
    out[16..24].copy_from_slice(&owed.asker.id.bits().to_le_bytes());
    out[24..32].copy_from_slice(&owed.asker.seat.number().to_le_bytes());
    out[32..40].copy_from_slice(&owed.request.to_le_bytes());
    0
}

/// Answers a previously held request `Owed` with pre-encoded ADR-0002 bytes `(ptr, len)` of kind `kind_id`.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments, reason = "flat C ABI answer call emitted by the WASM backend")]
pub extern "C" fn quine_rt_answer_raw(
    holder_id: u64,
    holder_seat: u64,
    asker_id: u64,
    asker_seat: u64,
    request: u64,
    kind_id: u64,
    ptr: u32,
    len: u32,
) -> u32 {
    let ActiveContext::Turn { ptr: ctx, .. } = ACTIVE_CTX.get() else {
        return 1;
    };
    let owed = Owed {
        holder: Seated { id: ActorId::new(holder_id), seat: SeatNumber::new(holder_seat) },
        asker: Seated { id: ActorId::new(asker_id), seat: SeatNumber::new(asker_seat) },
        request,
    };
    // SAFETY: caller passes valid readable linear memory slice `(ptr, len)`.
    let raw = unsafe { guest_slice(ptr, len) };
    // SAFETY: `ctx` is live for the duration of the active synchronous `turn` call.
    let res = unsafe { (*ctx).answer_raw(owed, kind_id_from_bits(kind_id), raw) };
    u32::from(res.is_err())
}

/// Subscribes the active actor to lifecycle stage `stage_kind`.
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_subscribe_raw(stage_kind: u64) {
    let kind = kind_id_from_bits(stage_kind);
    match ACTIVE_CTX.get() {
        ActiveContext::Beginning(ctx) => {
            // SAFETY: `ctx` is live for the duration of `dyn_begin`.
            unsafe { (*ctx).subscribe_raw(kind) };
        }
        ActiveContext::Turn { ptr: ctx, .. } => {
            // SAFETY: `ctx` is live for the duration of `turn`.
            unsafe { (*ctx).subscribe_raw(kind) };
        }
        ActiveContext::Ending(_) | ActiveContext::None => {}
    }
}

/// Unsubscribes the active actor from lifecycle stage `stage_kind`.
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_unsubscribe_raw(stage_kind: u64) {
    if let ActiveContext::Turn { ptr: ctx, .. } = ACTIVE_CTX.get() {
        // SAFETY: `ctx` is live for the duration of `turn`.
        unsafe { (*ctx).unsubscribe_raw(kind_id_from_bits(stage_kind)) };
    }
}

/// Watches `(actor_id, seat)` for ending.
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_watch(actor_id: u64, seat: u64) {
    let target = erased_ref_from_parts(actor_id, seat);
    match ACTIVE_CTX.get() {
        ActiveContext::Beginning(ctx) => {
            // SAFETY: `ctx` is live for the duration of `dyn_begin`.
            unsafe { (*ctx).watch(target) };
        }
        ActiveContext::Turn { ptr: ctx, .. } => {
            // SAFETY: `ctx` is live for the duration of `turn`.
            unsafe { (*ctx).watch(target) };
        }
        ActiveContext::Ending(_) | ActiveContext::None => {}
    }
}

/// Closes the active actor at the end of its current turn.
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_close() {
    if let ActiveContext::Turn { ptr: ctx, .. } = ACTIVE_CTX.get() {
        // SAFETY: `ctx` is live for the duration of `turn`.
        unsafe { (*ctx).close() };
    }
}

/// Reads the current monotonic step time in nanoseconds.
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_now() -> u64 {
    match ACTIVE_CTX.get() {
        ActiveContext::Beginning(ctx) => {
            // SAFETY: `ctx` is live for the duration of `dyn_begin`.
            unsafe { (*ctx).now().nanos() }
        }
        ActiveContext::Turn { ptr: ctx, .. } => {
            // SAFETY: `ctx` is live for the duration of `turn`.
            unsafe { (*ctx).now().nanos() }
        }
        ActiveContext::Ending(_) | ActiveContext::None => 0,
    }
}

/// Reads the current wall-clock step time in Unix milliseconds.
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_wall_time() -> u64 {
    match ACTIVE_CTX.get() {
        ActiveContext::Beginning(ctx) => {
            // SAFETY: `ctx` is live for the duration of `dyn_begin`.
            unsafe { (*ctx).wall_time().millis() }
        }
        ActiveContext::Turn { ptr: ctx, .. } => {
            // SAFETY: `ctx` is live for the duration of `turn`.
            unsafe { (*ctx).wall_time().millis() }
        }
        ActiveContext::Ending(_) | ActiveContext::None => 0,
    }
}

/// Writes the active actor's `(id: u64, seat: u64)` (16 bytes) into `out_ptr`.
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_me(out_ptr: u32) {
    let me = match ACTIVE_CTX.get() {
        ActiveContext::Beginning(ctx) => {
            // SAFETY: `ctx` is live for the duration of `dyn_begin`.
            unsafe { (*ctx).me().seated() }
        }
        ActiveContext::Turn { ptr: ctx, .. } => {
            // SAFETY: `ctx` is live for the duration of `turn`.
            unsafe { (*ctx).me().seated() }
        }
        ActiveContext::Ending(ctx) => {
            // SAFETY: `ctx` is live for the duration of `end`.
            unsafe { (*ctx).me().seated() }
        }
        ActiveContext::None => return,
    };
    write_seated(out_ptr, me);
}

/// Writes the active item's source `(id: u64, seat: u64)` (16 bytes) into `out_ptr`.
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_source(out_ptr: u32) {
    let ActiveContext::Turn { ptr: ctx, .. } = ACTIVE_CTX.get() else {
        return;
    };
    // SAFETY: `ctx` is live for the duration of `turn`.
    let src = unsafe { (*ctx).source().seated() };
    write_seated(out_ptr, src);
}

/// Writes the active `Answer`/`Unanswered` ask-context `(ptr: u32, len: u32)` (8 bytes) into `out_ptr`.
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_item_context(out_ptr: u32) {
    let ActiveContext::Turn { ctx_ptr, ctx_len, .. } = ACTIVE_CTX.get() else {
        return;
    };
    // SAFETY: caller provides 8 writable bytes at `out_ptr`.
    let out = unsafe { guest_slice_mut(out_ptr, 8) };
    out[0..4].copy_from_slice(&ctx_ptr.to_le_bytes());
    out[4..8].copy_from_slice(&ctx_len.to_le_bytes());
}

/// Resolves an `ActorPath` UTF-8 string `(path_ptr, path_len)`, writing `(id: u64, seat: u64)` into `out_ptr`.
/// Returns `1` when found, `0` otherwise.
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_resolve(path_ptr: u32, path_len: u32, out_ptr: u32) -> u32 {
    // SAFETY: caller passes valid UTF-8 linear memory bytes.
    let bytes = unsafe { guest_slice(path_ptr, path_len) };
    let Ok(text) = str::from_utf8(bytes) else {
        return 0;
    };
    let Ok(encoded) = to_bytes(&String::from(text)) else {
        return 0;
    };
    let mut budget = Budget::new(encoded.len().saturating_add(64));
    let Ok(path) = from_bytes::<ActorPath>(&encoded, &mut budget) else {
        return 0;
    };
    let found = match ACTIVE_CTX.get() {
        ActiveContext::Beginning(ctx) => {
            // SAFETY: `ctx` is live for the duration of `dyn_begin`.
            unsafe { (*ctx).resolve(&path) }
        }
        ActiveContext::Turn { ptr: ctx, .. } => {
            // SAFETY: `ctx` is live for the duration of `turn`.
            unsafe { (*ctx).resolve(&path) }
        }
        ActiveContext::Ending(_) | ActiveContext::None => None,
    };
    let Some(actor) = found else {
        return 0;
    };
    write_seated(out_ptr, actor.seated());
    1
}

/// Records the fault `(kind_id, bytes)` to return when the active callback exits with a non-zero status.
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_set_fault(kind_id: u64, ptr: u32, len: u32) {
    // SAFETY: caller passes valid readable linear memory slice `(ptr, len)`.
    let raw = unsafe { guest_slice(ptr, len) }.to_vec();
    LAST_FAULT.with(|cell| {
        *cell.borrow_mut() = Some(Fault::of_parts(kind_id_from_bits(kind_id), raw));
    });
}

fn write_seated(out_ptr: u32, seated: Seated) {
    // SAFETY: caller provides 16 writable bytes at `out_ptr`.
    let out = unsafe { guest_slice_mut(out_ptr, 16) };
    out[0..8].copy_from_slice(&seated.id.bits().to_le_bytes());
    out[8..16].copy_from_slice(&seated.seat.number().to_le_bytes());
}

// -----------------------------------------------------------------------------
// Active Within Writer / Reader codec helpers
// -----------------------------------------------------------------------------

/// Appends raw bytes `(ptr, len)` to the active [`Writer<Within>`] during `encode_state`.
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_writer_write_bytes(_writer_handle: u32, ptr: u32, len: u32) {
    let writer = ACTIVE_WRITER.get();
    if writer.is_null() {
        return;
    }
    // SAFETY: caller passes valid readable linear memory slice `(ptr, len)`.
    let raw = unsafe { guest_slice(ptr, len) };
    // SAFETY: `writer` is live for the duration of the active `encode_state` call.
    unsafe { (*writer).bytes().extend_from_slice(raw) };
}

/// Reads exactly `len` bytes from the active [`Reader<Within>`] into `dst_ptr`. Returns `0` on ok, `1` on error.
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_reader_read_bytes(_reader_handle: u32, dst_ptr: u32, len: u32) -> u32 {
    let reader = ACTIVE_READER.get();
    if reader.is_null() {
        return 1;
    }
    // SAFETY: `reader` is live for the duration of the active `decode_state` call.
    let bytes = unsafe {
        let input = (*reader).input();
        if input.len() < len as usize {
            return 1;
        }
        let (head, tail) = input.split_at(len as usize);
        *input = tail;
        head
    };
    // SAFETY: caller provides `len` writable bytes at `dst_ptr`.
    let dst = unsafe { guest_slice_mut(dst_ptr, len) };
    dst.copy_from_slice(bytes);
    0
}

/// Returns how many unread bytes remain in the active [`Reader<Within>`].
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_reader_remaining(_reader_handle: u32) -> u32 {
    let reader = ACTIVE_READER.get();
    if reader.is_null() {
        return 0;
    }
    // SAFETY: `reader` is live for the duration of the active `decode_state` call.
    let rem = unsafe { (*reader).input().len() };
    u32::try_from(rem).unwrap_or(u32::MAX)
}

// -----------------------------------------------------------------------------
// Rust-semantic float math helpers (`core` + `libm`, per ADR-0066)
// -----------------------------------------------------------------------------

/// Rust `f32::round` (ties away from zero, unlike WASM `f32.nearest` ties-to-even).
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f32_round(x: f32) -> f32 {
    libm::roundf(x)
}

/// Rust `f64::round` (ties away from zero).
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f64_round(x: f64) -> f64 {
    libm::round(x)
}

/// Rust `f32::min` (prefers non-NaN, unlike WASM `f32.min` NaN propagation).
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f32_min(a: f32, b: f32) -> f32 {
    a.min(b)
}

/// Rust `f32::max` (prefers non-NaN).
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f32_max(a: f32, b: f32) -> f32 {
    a.max(b)
}

/// Rust `f64::min` (prefers non-NaN).
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f64_min(a: f64, b: f64) -> f64 {
    a.min(b)
}

/// Rust `f64::max` (prefers non-NaN).
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f64_max(a: f64, b: f64) -> f64 {
    a.max(b)
}

#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f32_sin(x: f32) -> f32 {
    libm::sinf(x)
}

#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f32_cos(x: f32) -> f32 {
    libm::cosf(x)
}

#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f32_hypot(x: f32, y: f32) -> f32 {
    libm::hypotf(x, y)
}

#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f32_exp(x: f32) -> f32 {
    libm::expf(x)
}

#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f32_log2(x: f32) -> f32 {
    libm::log2f(x)
}

#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f32_mul_add(a: f32, b: f32, c: f32) -> f32 {
    libm::fmaf(a, b, c)
}

#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f64_sin(x: f64) -> f64 {
    libm::sin(x)
}

#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f64_cos(x: f64) -> f64 {
    libm::cos(x)
}

#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f64_hypot(x: f64, y: f64) -> f64 {
    libm::hypot(x, y)
}

#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f64_exp(x: f64) -> f64 {
    libm::exp(x)
}

#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f64_log2(x: f64) -> f64 {
    libm::log2(x)
}

#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_f64_mul_add(a: f64, b: f64, c: f64) -> f64 {
    libm::fma(a, b, c)
}

// -----------------------------------------------------------------------------
// Standard 15 `aethereal_*` guest ABI exports (identical to `guest!`)
// -----------------------------------------------------------------------------

#[unsafe(no_mangle)]
extern "C" fn aethereal_read_limit(bytes: u32) {
    read_limit_at(bytes);
}

#[unsafe(no_mangle)]
extern "C" fn aethereal_pins() -> u64 {
    pins_out()
}

#[unsafe(no_mangle)]
extern "C" fn aethereal_holders() -> u64 {
    holders_out()
}

#[unsafe(no_mangle)]
extern "C" fn aethereal_end(handle: u32, why: u32) -> u64 {
    end_at(made(), calls(), handle, why)
}

#[unsafe(no_mangle)]
extern "C" fn aethereal_drop(handle: u32) {
    drop_at(handle);
}

#[unsafe(no_mangle)]
extern "C" fn aethereal_inbox(len: u32) -> u32 {
    inbox(len)
}

#[unsafe(no_mangle)]
extern "C" fn aethereal_out() -> u64 {
    out()
}

#[unsafe(no_mangle)]
extern "C" fn aethereal_begin(of: u32, me: u64, seat: u64, len: u32) -> u32 {
    begin_at(made(), calls(), of, me, seat, len)
}

#[unsafe(no_mangle)]
extern "C" fn aethereal_take_in(of: u32, me: u64, seat: u64, len: u32) -> u32 {
    take_in_at(made(), of, me, seat, len)
}

#[unsafe(no_mangle)]
extern "C" fn aethereal_take_out(handle: u32) -> u64 {
    take_out_at(handle)
}

#[unsafe(no_mangle)]
extern "C" fn aethereal_turns(handle: u32, items: u32, len: u32, sent: u64) -> u64 {
    turns(made(), calls(), handle, items, len, sent)
}

#[unsafe(no_mangle)]
extern "C" fn aethereal_upgrade(handle: u32) -> u32 {
    upgrade_at(handle)
}

#[unsafe(no_mangle)]
extern "C" fn aethereal_take_over(of: u32, me: u64, seat: u64, len: u32) -> u64 {
    take_over_at(made(), of, me, seat, len)
}

#[unsafe(no_mangle)]
extern "C" fn aethereal_reread(handle: u32, len: u32) -> u64 {
    reread_at(calls(), handle, len)
}
