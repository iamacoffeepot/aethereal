//! A run's macro host: Sabi's `/macro-host` device, mounted at the root of every run's tree, which runs each proc-macro
//! program the module asks for natively, on the executor's macro engine, rather than inside the module's own interpreter
//! (ADR-0071).
//!
//! The module reaches it only through files of preview 1, opened at `/macro-host`, so it imports nothing else, and one
//! that never opens it runs as it would without it. A program is run only when it is a file of the run's own store,
//! the closure the run was handed: the device can run nothing the run could not already read.

use super::{Shared, module};
use aethereal_data::{Digest, Str, text};
use aethereal_wasi::{SharedBytes, StoreFile, WasiRun};
use sabi_wasi::{MacroHostConfig, WasmtimeMacroHost};
use std::collections::BTreeMap;
use std::sync::Arc;
use wasmtime::Module;

impl Shared {
    /// The macro host of `run`, each memory of whose programs is at most `memory_limit_bytes`, as the run's own is, and
    /// each of whose invocations runs within the run's fuel, when it is metered, on a thread as deep as the executor's
    /// own: it loads a program only from `run`'s store, compiled once by the executor, and kept compiled beside its
    /// runs' modules.
    ///
    /// # Errors
    ///
    /// Why Wasmtime could not link preview 1 for the host's programs.
    pub(super) fn macro_host(
        self: &Arc<Self>,
        run: &WasiRun,
        memory_limit_bytes: usize,
    ) -> Result<WasmtimeMacroHost, Str> {
        let closure: BTreeMap<[u8; 32], SharedBytes> =
            run.store.iter().map(|StoreFile { digest, bytes }| (digest.bytes(), bytes.clone())).collect();
        let shared = Arc::clone(self);
        let load_module = Box::new(move |digest_bytes: [u8; 32]| {
            let digest = Digest::from_bytes(digest_bytes);
            let framed = closure
                .get(&digest_bytes)
                .ok_or_else(|| format!("macro program {digest} is not in this run's input closure"))?;

            shared.macro_program(digest, framed).map_err(|refused| refused.to_string())
        });

        WasmtimeMacroHost::new(MacroHostConfig {
            engine: self.macro_engine().clone(),
            load_module,
            memory_limit_bytes: Some(memory_limit_bytes),
            fuel_limit: run.bounds.fuel,
            thread_stack_bytes: Some(self.stack_bytes),
            stderr_factory: None,
        })
        .map_err(|error| text!("the run's macro host did not start: {error:#}"))
    }

    /// The proc-macro program framed as a Sabi module in `framed`, whose digest is `digest`: kept compiled, or loaded
    /// from the disk cache, or compiled and kept. Refused, saying why, when `framed` is no framed module or its `.wasm`
    /// is no [`module::program`].
    fn macro_program(&self, digest: Digest, framed: &[u8]) -> Result<Module, Str> {
        self.macro_modules.compiled(digest, framed, |framed| {
            let sabi_contracts::Module(wasm) = sabi_contracts::unframe(framed)
                .map_err(|error| text!("macro program {digest} is no framed module: {error:?}"))?;

            module::program(self.macro_engine(), self.disk.as_ref(), &wasm)
        })
    }
}
