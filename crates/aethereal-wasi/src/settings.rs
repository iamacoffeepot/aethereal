//! The WASI root's settings, and what it is made from (ADR-0028, ADR-0071).

use crate::WasiLimits;
use aethereal_data::{Plain, Str, text};
use core::error::Error;
use core::fmt;

/// The section `wasi`: the bounds the root runs each module within, and those of its host's executor (ADR-0071).
#[derive(Plain, Debug, Clone, PartialEq, Eq)]
#[kind(name = "aether.wasi.settings")]
#[settings]
pub struct WasiSettings {
    /// The most runs in flight at once: requests past it wait their turn, in the order they were made.
    #[flag]
    pub most_concurrent_runs: u32,
    /// The most requests waiting for a run at once: one past it is answered busy.
    #[flag]
    pub most_queued_runs: u32,
    /// The most fuel a run is given, and what a run that names none is given.
    #[flag]
    pub most_fuel: u64,
    /// The most bytes a run's linear memory grows to.
    #[flag]
    pub memory_limit_bytes: u64,
    /// The bytes of WebAssembly stack every run is given, the most a request may ask for: a compiler's analysis
    /// recurses deeply. Its host's alone, which gives each run an operating-system stack deeper still.
    #[flag]
    pub max_wasm_stack_bytes: u64,
    /// The most bytes each of a run's standard output and standard error keeps: the rest is let go.
    #[flag]
    pub most_stream_bytes: u64,
    /// The most bytes the files a run writes under `/out` hold together, and what a run that names none is given: a
    /// write past it is refused. A link's output is the largest a build writes.
    #[flag]
    pub most_output_bytes: u64,
    /// The most modules the host's executor keeps compiled. Its host's alone.
    #[flag]
    pub most_compiled_modules: u32,
    /// The directory the host's executor keeps each module it compiled in, so another executor, or the next launch,
    /// loads it rather than compiling it again: relative to where the program runs, or absolute; none when empty, the
    /// default. Its host's alone.
    #[flag]
    pub cache_dir: String,
}

impl Default for WasiSettings {
    fn default() -> Self {
        Self {
            most_concurrent_runs: 4,
            most_queued_runs: 256,
            most_fuel: 1 << 40,
            memory_limit_bytes: 2 << 30,
            max_wasm_stack_bytes: 64 << 20,
            most_stream_bytes: 16 << 20,
            most_output_bytes: 256 << 20,
            most_compiled_modules: 16,
            cache_dir: String::new(),
        }
    }
}

impl WasiSettings {
    /// What the root is made from: the settings that are its, and not its host's.
    ///
    /// # Errors
    ///
    /// [`Unfit`] naming the first bound that is zero, which no run could be held within.
    pub const fn config(&self) -> Result<WasiConfig, Unfit> {
        if self.most_concurrent_runs == 0 {
            return Err(Unfit::Zero("most_concurrent_runs"));
        }
        if self.most_fuel == 0 {
            return Err(Unfit::Zero("most_fuel"));
        }
        if self.memory_limit_bytes == 0 {
            return Err(Unfit::Zero("memory_limit_bytes"));
        }
        if self.max_wasm_stack_bytes == 0 {
            return Err(Unfit::Zero("max_wasm_stack_bytes"));
        }
        if self.most_compiled_modules == 0 {
            return Err(Unfit::Zero("most_compiled_modules"));
        }

        Ok(WasiConfig {
            most_concurrent_runs: self.most_concurrent_runs,
            most_queued_runs: self.most_queued_runs,
            most_fuel: self.most_fuel,
            memory_limit_bytes: self.memory_limit_bytes,
            max_wasm_stack_bytes: self.max_wasm_stack_bytes,
            most_stream_bytes: self.most_stream_bytes,
            most_output_bytes: self.most_output_bytes,
        })
    }
}

/// What the WASI root is made from: its bounds, and those it runs each module within. How many modules its executor
/// keeps compiled is its host's.
#[derive(Plain, Debug, Clone, Copy, PartialEq, Eq)]
#[kind(name = "aether.wasi.config")]
pub struct WasiConfig {
    /// The most runs in flight at once.
    pub most_concurrent_runs: u32,
    /// The most requests waiting for a run at once.
    pub most_queued_runs: u32,
    /// The most fuel a run is given.
    pub most_fuel: u64,
    /// The most bytes a run's linear memory grows to.
    pub memory_limit_bytes: u64,
    /// The bytes of WebAssembly stack every run is given.
    pub max_wasm_stack_bytes: u64,
    /// The most bytes each standard stream of a run keeps.
    pub most_stream_bytes: u64,
    /// The most bytes the files a run writes hold together.
    pub most_output_bytes: u64,
}

impl WasiConfig {
    /// The bounds a run asking `limits` is held within: the root's own when it names none.
    ///
    /// # Errors
    ///
    /// Why the limits are refused: one past the root's, or a memory of no bytes.
    pub fn bounds(&self, limits: Option<&WasiLimits>) -> Result<RunBounds, Str> {
        let Some(&WasiLimits { fuel, memory_limit_bytes, max_wasm_stack_bytes, most_output_bytes }) = limits else {
            return Ok(RunBounds {
                fuel: self.most_fuel,
                memory_limit_bytes: self.memory_limit_bytes,
                most_stream_bytes: self.most_stream_bytes,
                most_output_bytes: self.most_output_bytes,
            });
        };
        let fuel = fuel.unwrap_or(self.most_fuel);
        if fuel > self.most_fuel {
            return Err(text!("the run asks {fuel} fuel, past the {} a run is given", self.most_fuel));
        }
        if !(1..=self.memory_limit_bytes).contains(&memory_limit_bytes) {
            return Err(text!(
                "the run asks a memory of {memory_limit_bytes} bytes, outside 1 to {}",
                self.memory_limit_bytes
            ));
        }
        if max_wasm_stack_bytes > self.max_wasm_stack_bytes {
            return Err(text!(
                "the run asks a stack of {max_wasm_stack_bytes} bytes, past the {} every run is given",
                self.max_wasm_stack_bytes
            ));
        }

        let most_output_bytes = most_output_bytes.unwrap_or(self.most_output_bytes);
        if most_output_bytes > self.most_output_bytes {
            return Err(text!(
                "the run asks {most_output_bytes} bytes of output, past the {} a run is given",
                self.most_output_bytes
            ));
        }

        Ok(RunBounds { fuel, memory_limit_bytes, most_stream_bytes: self.most_stream_bytes, most_output_bytes })
    }
}

/// The bounds one run is held within, as the root resolved them from its request and its own (ADR-0071).
#[derive(Plain, Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunBounds {
    /// The fuel it burns before it faults.
    pub fuel: u64,
    /// The most bytes its linear memory grows to.
    pub memory_limit_bytes: u64,
    /// The most bytes each of its standard streams keeps.
    pub most_stream_bytes: u64,
    /// The most bytes the files it writes hold together.
    pub most_output_bytes: u64,
}

/// Settings no WASI root runs within (ADR-0071).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unfit {
    /// The bound named is zero.
    Zero(&'static str),
}

impl fmt::Display for Unfit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Zero(bound) => write!(f, "the WASI root's `{bound}` is zero, which no run is held within"),
        }
    }
}

impl Error for Unfit {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_past_the_root_s_are_refused_and_those_within_are_kept() {
        // Catches a request that raises its own fuel, memory, stack, or output past what the host sized its executor
        // for, a memory of no bytes let through, and fuel or output left unnamed given anything but the root's.
        let config = WasiSettings::default().config().unwrap_or_else(|unfit| panic!("the defaults fit: {unfit}"));
        let asking = |fuel, memory_limit_bytes, max_wasm_stack_bytes, most_output_bytes| {
            config.bounds(Some(&WasiLimits { fuel, memory_limit_bytes, max_wasm_stack_bytes, most_output_bytes }))
        };
        let (memory, stack, output) =
            (config.memory_limit_bytes, config.max_wasm_stack_bytes, config.most_output_bytes);
        assert!(asking(Some(config.most_fuel + 1), memory, stack, None).is_err());
        assert!(asking(None, memory + 1, stack, None).is_err());
        assert!(asking(None, 0, stack, None).is_err());
        assert!(asking(None, memory, stack + 1, None).is_err());
        assert!(asking(None, memory, stack, Some(output + 1)).is_err());
        assert_eq!(
            asking(Some(7), 1 << 16, 1, Some(0)),
            Ok(RunBounds {
                fuel: 7,
                memory_limit_bytes: 1 << 16,
                most_stream_bytes: config.most_stream_bytes,
                most_output_bytes: 0,
            })
        );
        let unnamed = asking(None, memory, stack, None);
        assert_eq!(unnamed.map(|bounds| (bounds.fuel, bounds.most_output_bytes)), Ok((config.most_fuel, output)));
        assert_eq!(config.bounds(None).map(|bounds| bounds.memory_limit_bytes), Ok(memory));
    }

    #[test]
    fn a_zero_bound_the_root_reads_is_refused() {
        // Catches a root that begins able to run nothing; a queue of none, which runs only what finds a free slot,
        // streams kept empty, and runs that may write nothing are choices a host may make.
        let zero = |change: fn(&mut WasiSettings)| {
            let mut settings = WasiSettings::default();
            change(&mut settings);
            settings.config()
        };
        assert_eq!(zero(|settings| settings.most_concurrent_runs = 0), Err(Unfit::Zero("most_concurrent_runs")));
        assert_eq!(zero(|settings| settings.most_fuel = 0), Err(Unfit::Zero("most_fuel")));
        assert_eq!(zero(|settings| settings.memory_limit_bytes = 0), Err(Unfit::Zero("memory_limit_bytes")));
        assert_eq!(zero(|settings| settings.max_wasm_stack_bytes = 0), Err(Unfit::Zero("max_wasm_stack_bytes")));
        assert_eq!(zero(|settings| settings.most_compiled_modules = 0), Err(Unfit::Zero("most_compiled_modules")));
        assert!(zero(|settings| settings.most_queued_runs = 0).is_ok());
        assert!(zero(|settings| settings.most_stream_bytes = 0).is_ok());
        assert!(zero(|settings| settings.most_output_bytes = 0).is_ok());
    }
}
