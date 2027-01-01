//! `wasm32` C-ABI exports and host panic import for Bloomery's WASM test runner.
//!
//! Each test executes inside a fresh Wasmtime instance. The host invokes `aethereal_test_list` to read the encoded
//! [`TestManifest`](crate::wire::TestManifest), then invokes `aethereal_test_run(index)` in a clean instance per test.

use crate::wire::{TestRunResult, pack_ptr_len};
use crate::{TestFn, manifest_from_tests, registered_tests};
use std::sync::Mutex;

/// Keeps the most recent encoded response alive in guest linear memory so the host can read the returned `(ptr, len)`.
static LAST_RESPONSE: Mutex<Vec<u8>> = Mutex::new(Vec::new());

#[link(wasm_import_module = "env")]
unsafe extern "C" {
    /// Captures a formatted panic payload and location before `panic = "abort"` traps the WASM instance.
    fn __aethereal_test_panic(ptr: u32, len: u32);
}

unsafe extern "C" {
    /// Compiler-synthesized `--test` entrypoint that calls [`crate::test_main_env_args_abort`] with the static test
    /// table.
    fn main() -> i32;
}

/// Ensures the compiler-generated `main` has registered the static test slice and returns it.
fn ensure_tests() -> &'static [&'static crate::TestDescAndFn] {
    if let Some(tests) = registered_tests() {
        return tests;
    }

    // SAFETY: `main` is synthesized by `rustc --test` in the same linked command module and only registers the static
    // test slice through `test_main_env_args_abort`.
    unsafe {
        let _ = main();
    }

    registered_tests().unwrap_or(&[])
}

/// Stores `bytes` in [`LAST_RESPONSE`] and returns its packed `(ptr, len)` descriptor.
fn return_bytes(bytes: Vec<u8>) -> u64 {
    let mut guard = LAST_RESPONSE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    *guard = bytes;
    let ptr = u32::try_from(guard.as_ptr() as usize).unwrap_or(u32::MAX);
    let len = u32::try_from(guard.len()).unwrap_or(u32::MAX);

    pack_ptr_len(ptr, len)
}

/// Allocates `len` bytes in guest linear memory and returns the base pointer.
#[unsafe(no_mangle)]
pub extern "C" fn aethereal_alloc(len: u32) -> u32 {
    let mut buffer = Vec::<u8>::with_capacity(len as usize);
    let ptr = u32::try_from(buffer.as_mut_ptr() as usize).unwrap_or(u32::MAX);
    core::mem::forget(buffer);

    ptr
}

/// Registers the test table (lazily invoking `main` once) and returns packed `(ptr, len)` of the encoded
/// [`TestManifest`](crate::wire::TestManifest).
#[unsafe(no_mangle)]
pub extern "C" fn aethereal_test_list() -> u64 {
    let tests = ensure_tests();
    let manifest = manifest_from_tests(tests);

    return_bytes(manifest.encode())
}

/// Runs the test at `index`, reporting any panic through `__aethereal_test_panic` before aborting, and otherwise
/// returns packed `(ptr, len)` of the encoded [`TestRunResult`].
#[unsafe(no_mangle)]
pub extern "C" fn aethereal_test_run(index: u32) -> u64 {
    std::panic::set_hook(Box::new(|info| {
        let payload = if let Some(text) = info.payload().downcast_ref::<&str>() {
            *text
        } else if let Some(text) = info.payload().downcast_ref::<String>() {
            text.as_str()
        } else {
            "panic payload is not a string"
        };
        let message = match info.location() {
            Some(location) => format!("{payload} (at {}:{}:{})", location.file(), location.line(), location.column()),
            None => String::from(payload),
        };
        let ptr = u32::try_from(message.as_ptr() as usize).unwrap_or(u32::MAX);
        let len = u32::try_from(message.len()).unwrap_or(u32::MAX);

        // SAFETY: `message` remains live for the duration of the host call, and `ptr`/`len` name its valid UTF-8
        // bytes in guest linear memory.
        unsafe {
            __aethereal_test_panic(ptr, len);
        }
    }));

    let tests = ensure_tests();
    let Some(test) = tests.get(index as usize) else {
        return return_bytes(TestRunResult::OutOfBounds.encode());
    };
    let result = match test.testfn {
        TestFn::StaticTestFn(func) => match func() {
            Ok(()) => TestRunResult::Passed,
            Err(message) => TestRunResult::ReturnedErr(message),
        },
        TestFn::StaticBenchFn(_) => {
            TestRunResult::ReturnedErr(String::from("benchmarks are not supported in the WASM test runner"))
        }
    };

    return_bytes(result.encode())
}
