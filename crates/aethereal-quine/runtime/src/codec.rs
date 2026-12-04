//! Active `Within` writer, reader, and `OldState` field-lookup codec helpers (ADR-0054, ADR-0066).

use crate::memory::{guest_slice, guest_slice_mut};
use crate::{ACTIVE_OLD_STATE, ACTIVE_READER, ACTIVE_WRITER};
use aethereal_data::{FieldBytes, SchemaNode};
use core::str;

/// Appends raw bytes `(ptr, len)` to the active `Writer<Within>` during `encode_state`.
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

/// Reads exactly `len` bytes from the active `Reader<Within>` into `dst_ptr`. Returns `0` on ok, `1` on error.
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

/// Returns how many unread bytes remain in the active `Reader<Within>`.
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

/// Looks up field `name` in the active old state during `take_over`, checking layout compatibility against the new
/// state's declared field schema via `NamedFields::field_at` (ADR-0054).
///
/// Return codes:
/// - `>= 0`: number of bytes copied into `dst_ptr`
/// - `-1`: field absent in old state (or unknown in target struct)
/// - `-2`: field existed in old state with an incompatible layout
/// - `-3`: `max_len` was smaller than the field's encoded byte length
#[unsafe(no_mangle)]
pub extern "C" fn quine_rt_old_field(name_ptr: u32, name_len: u32, dst_ptr: u32, max_len: u32) -> i32 {
    let view_ptr = ACTIVE_OLD_STATE.get();
    if view_ptr.is_null() {
        return -1;
    }
    // SAFETY: caller passes valid UTF-8 field name bytes.
    let name_bytes = unsafe { guest_slice(name_ptr, name_len) };
    let Ok(name) = str::from_utf8(name_bytes) else {
        return -1;
    };
    // SAFETY: `view_ptr` is live for the duration of the active `dyn_take_over` call.
    let view = unsafe { &*view_ptr };
    let SchemaNode::Struct { fields: target_fields, .. } = view.target.root() else {
        return -1;
    };
    let Some(target_field) = target_fields.iter().find(|field| field.name == name) else {
        return -1;
    };
    match view.fields.field_at(name, view.target, target_field.shape) {
        FieldBytes::Absent => -1,
        FieldBytes::OtherLayout => -2,
        FieldBytes::Same(bytes) => {
            if bytes.len() > max_len as usize {
                return -3;
            }
            let Ok(byte_len) = u32::try_from(bytes.len()) else {
                return -3;
            };
            let Ok(out_len) = i32::try_from(bytes.len()) else {
                return -3;
            };
            // SAFETY: caller provides at least `max_len >= byte_len` writable bytes at `dst_ptr`.
            let dst = unsafe { guest_slice_mut(dst_ptr, byte_len) };
            dst.copy_from_slice(bytes);
            out_len
        }
    }
}
