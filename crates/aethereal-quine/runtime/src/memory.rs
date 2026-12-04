//! Linear-memory allocation and slice helpers for spliced Quine code (ADR-0066).

use alloc::alloc::{Layout, alloc, alloc_zeroed, dealloc};
use core::slice;

/// Converts a non-empty byte slice pointer to a 32-bit guest linear-memory address (`0` when empty).
pub fn slice_ptr(bytes: &[u8]) -> u32 {
    if bytes.is_empty() {
        0
    } else {
        u32::try_from(bytes.as_ptr() as usize).unwrap_or(0)
    }
}

/// Reads a guest linear-memory slice `(ptr, len)`.
///
/// # Safety
///
/// `ptr` must point to at least `len` readable bytes within the module's linear memory (when `len > 0`).
pub unsafe fn guest_slice<'a>(ptr: u32, len: u32) -> &'a [u8] {
    if len == 0 {
        return &[];
    }
    // SAFETY: caller guarantees `(ptr, len)` is valid readable linear memory.
    unsafe { slice::from_raw_parts(ptr as *const u8, len as usize) }
}

/// Reads a mutable guest linear-memory slice `(ptr, len)`.
///
/// # Safety
///
/// `ptr` must point to at least `len` writable, non-aliased bytes within the module's linear memory (when `len > 0`).
pub unsafe fn guest_slice_mut<'a>(ptr: u32, len: u32) -> &'a mut [u8] {
    if len == 0 {
        return &mut [];
    }
    // SAFETY: caller guarantees `(ptr, len)` is valid writable non-aliased linear memory.
    unsafe { slice::from_raw_parts_mut(ptr as *mut u8, len as usize) }
}

/// Allocates `len` zero-initialized bytes aligned to `align`, returning `None` on invalid layout or OOM.
pub fn alloc_zeroed_checked(len: u32, align: u32) -> Option<u32> {
    let align = align.max(1) as usize;
    let layout = Layout::from_size_align(len as usize, align).ok()?;
    if layout.size() == 0 {
        return u32::try_from(align).ok();
    }
    // SAFETY: `layout` has non-zero size and valid power-of-two alignment checked above.
    let ptr = unsafe { alloc_zeroed(layout) };
    if ptr.is_null() {
        return None;
    }
    u32::try_from(ptr as usize).ok()
}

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
