//! Dynamic actor lifecycle bridge between `aethereal-actor::guest` and spliced Quine callbacks (ADR-0066).

use crate::memory::{alloc_zeroed_checked, guest_slice, guest_slice_mut, quine_rt_alloc, quine_rt_dealloc, slice_ptr};
use crate::{
    ACTIVE_CTX, ACTIVE_OLD_STATE, ACTIVE_READER, ACTIVE_WRITER, ActiveContext, ActorHooks, LAST_FAULT, OldStateView,
    clear_fault, hooks_for, kind_id_bits, kind_id_from_bits, take_fault,
};
use aethereal_actor::guest::DynamicActor;
use aethereal_actor::{
    Actors, Closing, Declared, DynamicBeginning, DynamicEnding, DynamicTurn, Fault, How, Item, Preparing, Runs,
    Turning, Upgrade, Why, Within, Written,
};
use aethereal_data::{DecodeError, EncodeError, NamedFields, NamedSchema, Reader, SchemaNodes, Writer};
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::ptr;
use core::str;

const CTX_BEGINNING: u32 = 1;
const CTX_TURN: u32 = 2;
const CTX_ENDING: u32 = 3;

const ITEM_MAIL: u32 = 0;
const ITEM_ENDED: u32 = 1;
const ITEM_ANSWER: u32 = 2;
const ITEM_UNANSWERED: u32 = 3;

struct ContextGuard;

impl Drop for ContextGuard {
    fn drop(&mut self) {
        ACTIVE_CTX.set(ActiveContext::None);
    }
}

struct WriterGuard;

impl Drop for WriterGuard {
    fn drop(&mut self) {
        ACTIVE_WRITER.set(ptr::null_mut());
    }
}

struct ReaderGuard;

impl Drop for ReaderGuard {
    fn drop(&mut self) {
        ACTIVE_READER.set(ptr::null_mut());
    }
}

struct OldStateGuard;

impl Drop for OldStateGuard {
    fn drop(&mut self) {
        ACTIVE_OLD_STATE.set(ptr::null());
    }
}

/// Live Quine actor instance holding a heap-allocated state buffer and its registered [`ActorHooks`].
pub struct QuineActor {
    hooks: ActorHooks,
    state_ptr: u32,
}

fn drop_state_ptr(hooks: ActorHooks, state_ptr: u32) {
    if state_ptr == 0 {
        return;
    }
    if let Some(drop_fn) = hooks.drop_state {
        drop_fn(state_ptr);
    } else if hooks.state_size > 0 {
        quine_rt_dealloc(state_ptr, hooks.state_size, hooks.state_align);
    }
}

impl Drop for QuineActor {
    fn drop(&mut self) {
        drop_state_ptr(self.hooks, self.state_ptr);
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

        clear_fault();
        ACTIVE_CTX.set(ActiveContext::Turn { ptr: turn_ptr, ctx_ptr, ctx_len });
        let guard = ContextGuard;
        let status = turn_fn(CTX_TURN, self.state_ptr, item_tag, kind_id, payload_ptr, payload_len);
        drop(guard);

        if status != 0 {
            return Err(take_fault());
        }
        clear_fault();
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
        clear_fault();
        ACTIVE_CTX.set(ActiveContext::Ending(ending_ptr));
        let guard = ContextGuard;
        let status = end_fn(CTX_ENDING, self.state_ptr, why_tag);
        drop(guard);

        if status != 0 {
            return Err(take_fault());
        }
        clear_fault();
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

pub fn dyn_begin(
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
        clear_fault();
        ACTIVE_CTX.set(ActiveContext::Beginning(begin_ptr));
        let guard = ContextGuard;
        let ptr = begin_fn(CTX_BEGINNING, cfg_ptr, cfg_len);
        drop(guard);
        let faulted = LAST_FAULT.with(|cell| cell.borrow().is_some());
        if faulted || (ptr == 0 && hooks.state_size > 0) {
            drop_state_ptr(hooks, ptr);
            return Err(take_fault());
        }
        clear_fault();
        ptr
    } else if hooks.state_size > 0 {
        alloc_zeroed_checked(hooks.state_size, hooks.state_align)
            .ok_or_else(|| Fault::of_parts(kind_id_from_bits(0), Vec::new()))?
    } else {
        0
    };

    Ok(Box::new(QuineActor { hooks, state_ptr }))
}

pub fn dyn_take_in(
    declared: &'static Declared,
    reader: &mut Reader<'_, Within>,
) -> Result<Box<dyn DynamicActor>, DecodeError> {
    let hooks = hooks_for(declared.id()).ok_or(DecodeError::UnexpectedEnd)?;
    let state_ptr = decode_actor_state(hooks, reader)?;
    Ok(Box::new(QuineActor { hooks, state_ptr }))
}

pub fn dyn_take_over(
    declared: &'static Declared,
    state: &Written,
    schema: &SchemaNodes,
    read_limit: usize,
) -> Result<Box<dyn DynamicActor>, String> {
    let hooks = hooks_for(declared.id()).ok_or_else(|| String::from("quine actor hooks not registered"))?;
    let current = declared.state().nodes();

    if let Some(take_over_fn) = hooks.take_over {
        let named = NamedSchema::of(schema);
        let fields = NamedFields::of(&named, state.bytes()).map_err(|error| format!("{error}"))?;
        let view = OldStateView { fields, target: &current };
        let view_ptr: *const OldStateView<'static> = ptr::from_ref(&view).cast();
        clear_fault();
        ACTIVE_OLD_STATE.set(view_ptr);
        let guard = OldStateGuard;
        let state_ptr = take_over_fn();
        drop(guard);
        let faulted = LAST_FAULT.with(|cell| cell.borrow().is_some());
        if faulted || (state_ptr == 0 && hooks.state_size > 0) {
            drop_state_ptr(hooks, state_ptr);
            let fault = take_fault();
            if let Ok(detail) = str::from_utf8(fault.bytes())
                && !detail.is_empty()
            {
                return Err(String::from(detail));
            }
            return Err(format!("quine take_over failed (kind={:?}, bytes={})", fault.kind(), fault.bytes().len()));
        }
        clear_fault();
        return Ok(Box::new(QuineActor { hooks, state_ptr }));
    }

    if *schema == *current {
        let state_ptr = state
            .read_carried(read_limit, |reader| decode_actor_state(hooks, reader))
            .map_err(|error| format!("{error}"))?;
        return Ok(Box::new(QuineActor { hooks, state_ptr }));
    }

    Err(String::from("schema changed and actor declares no take_over handler"))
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
