//! The build driver's settings, the section `build` (ADR-0028, ADR-0071).

use aethereal_data::{Plain, Str};
use aethereal_wasi::WasiLimits;

/// The section `build`: how many steps a build runs at once, and the bounds each run is held within, which the WASI
/// root refuses past its own.
#[derive(Plain, Debug, Clone, PartialEq, Eq)]
#[kind(name = "bloomery.build.settings")]
#[settings]
pub struct BuildDriverSettings {
    /// The most steps of a build in flight at once: a crate's codegen units are emitted side by side up to it.
    #[flag]
    pub most_concurrent_steps: u32,
    /// The fuel each run burns before it faults, or none for the WASI root's own.
    pub fuel: Option<u64>,
    /// The most bytes each run's linear memory grows to.
    #[flag]
    pub memory_limit_bytes: u64,
    /// The WebAssembly stack each run needs: a compiler's analysis recurses deeply.
    #[flag]
    pub max_wasm_stack_bytes: u64,
    /// The most bytes the files each run writes hold together, or none for the WASI root's own.
    pub most_output_bytes: Option<u64>,
}

impl Default for BuildDriverSettings {
    fn default() -> Self {
        Self {
            most_concurrent_steps: 8,
            fuel: None,
            memory_limit_bytes: 2 << 30,
            max_wasm_stack_bytes: 64 << 20,
            most_output_bytes: None,
        }
    }
}

impl BuildDriverSettings {
    /// The bounds every run of a step is asked within.
    #[must_use]
    pub const fn limits(&self) -> WasiLimits {
        WasiLimits {
            fuel: self.fuel,
            memory_limit_bytes: self.memory_limit_bytes,
            max_wasm_stack_bytes: self.max_wasm_stack_bytes,
            most_output_bytes: self.most_output_bytes,
        }
    }

    /// Checks the settings are ones a build runs within.
    ///
    /// # Errors
    ///
    /// [`Unfit`] naming the first bound that is zero, which no step could run within.
    pub fn checked(self) -> Result<Self, Unfit> {
        if self.most_concurrent_steps == 0 {
            return Err(Unfit { bound: Str::from_static("most_concurrent_steps") });
        }
        if self.memory_limit_bytes == 0 {
            return Err(Unfit { bound: Str::from_static("memory_limit_bytes") });
        }

        Ok(self)
    }
}

/// Why the build driver did not begin: a bound of its settings no step runs within is zero.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.unfit")]
pub struct Unfit {
    /// The bound.
    pub bound: Str,
}
