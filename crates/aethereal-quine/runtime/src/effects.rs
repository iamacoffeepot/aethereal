//! Active turn, beginning, and ending effect helpers exported to spliced Quine code (ADR-0066).

use crate::memory::{guest_slice, guest_slice_mut};
use crate::{ACTIVE_CTX, ActiveContext, LAST_FAULT, kind_id_from_bits};
use aethereal_actor::{Due, Fault, Level, Owed, SeatNumber, Seated, Time};
use aethereal_data::{ActorId, ActorPath};
use core::str;

fn seated_from_parts(actor_id: u64, seat: u64) -> Seated {
    Seated { id: ActorId::new(actor_id), seat: SeatNumber::new(seat) }
}

fn write_seated(out_ptr: u32, seated: Seated) {
    // SAFETY: caller provides 16 writable bytes at `out_ptr`.
    let out = unsafe { guest_slice_mut(out_ptr, 16) };
    out[0..8].copy_from_slice(&seated.id.bits().to_le_bytes());
    out[8..16].copy_from_slice(&seated.seat.number().to_le_bytes());
}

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
    let target = seated_from_parts(actor_id, seat);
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
/// `due_nanos == 0` encodes [`Due::Never`]; any non-zero value encodes [`Due::Before`].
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
    due_nanos: u64,
) -> u32 {
    let target = seated_from_parts(actor_id, seat);
    let due = if due_nanos == 0 {
        Due::Never
    } else {
        Due::Before(Time::from_nanos(due_nanos))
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
        holder: seated_from_parts(holder_id, holder_seat),
        asker: seated_from_parts(asker_id, asker_seat),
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
    let target = seated_from_parts(actor_id, seat);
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
    let Ok(path) = ActorPath::parse(text) else {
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
