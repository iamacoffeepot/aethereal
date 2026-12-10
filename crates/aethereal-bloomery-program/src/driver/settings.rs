//! The driver's settings (ADR-0028, ADR-0064).

use super::executor::ProgramCompiler;
use aethereal_actor::Given;
use aethereal_data::{Bound, Plain};
use alloc::string::String;
use core::error::Error;
use core::fmt;

/// The driver's section, `driver`: its bounds, and those of its host's executor (ADR-0064).
#[derive(Plain, Debug, Clone, PartialEq, Eq)]
#[kind(name = "bloomery.program.driver_settings")]
#[settings]
pub struct DriverSettings {
    /// The most runs in flight at once, computing or reading: requests past it wait their turn, in the order they were
    /// made. A sampled run waiting on its clock or a capability is not among them.
    #[flag]
    pub most_concurrent_runs: u32,
    /// The most sampled runs held suspended at once while they wait on their clock or a capability, apart from those in
    /// flight: a run that asks for such an effect past it keeps its place in flight until one is resumed.
    #[flag]
    pub most_suspended_runs: u32,
    /// The fuel each run is given, across all its steps.
    #[flag]
    pub fuel_per_run: u64,
    /// The most bytes a run's linear memory grows to.
    #[flag]
    pub memory_limit_bytes: u64,
    /// The most bytes a run's WebAssembly call stack grows to. Its host's alone.
    #[flag]
    pub max_wasm_stack_bytes: u64,
    /// The most elements a pooled run's WebAssembly table holds. Its host's alone.
    #[flag]
    pub max_table_elements: u32,
    /// The most bundles the host's executor keeps compiled. Its host's alone.
    #[flag]
    pub most_compiled_bundles: u32,
    /// The most bytes a fault's detail keeps: a longer one is cut on a character's boundary.
    #[flag]
    pub most_fault_detail_bytes: u32,
    /// The directory the host's executor keeps each module it compiled in, so another executor, or the next launch,
    /// loads it rather than compiling it again: relative to where the program runs, or absolute; none when empty, the
    /// default. Its host's alone.
    #[flag]
    pub cache_dir: String,
}

impl Default for DriverSettings {
    fn default() -> Self {
        Self {
            most_concurrent_runs: 8,
            most_suspended_runs: 64,
            fuel_per_run: 10_000_000_000,
            memory_limit_bytes: 256 << 20,
            max_wasm_stack_bytes: 512 << 10,
            max_table_elements: 65_536,
            most_compiled_bundles: 32,
            most_fault_detail_bytes: 4096,
            cache_dir: String::new(),
        }
    }
}

impl DriverSettings {
    /// What the root is made from: the settings that are its, and not its host's, and no compiler, which its host
    /// hands it with [`DriverConfig::with_compiler`].
    ///
    /// # Errors
    ///
    /// [`Unfit`] naming the first bound that is zero, which no run could be held within.
    pub fn config(&self) -> Result<DriverConfig, Unfit> {
        Ok(DriverConfig { bounds: self.bounds()?, compiler: None })
    }

    /// The bounds the root keeps: the settings that are its, and not its host's.
    ///
    /// # Errors
    ///
    /// [`Unfit`] naming the first bound that is zero, which no run could be held within.
    pub const fn bounds(&self) -> Result<DriverBounds, Unfit> {
        if self.most_concurrent_runs == 0 {
            return Err(Unfit::Zero("most_concurrent_runs"));
        }
        if self.most_suspended_runs == 0 {
            return Err(Unfit::Zero("most_suspended_runs"));
        }
        if self.fuel_per_run == 0 {
            return Err(Unfit::Zero("fuel_per_run"));
        }
        if self.memory_limit_bytes == 0 {
            return Err(Unfit::Zero("memory_limit_bytes"));
        }
        if self.max_wasm_stack_bytes == 0 {
            return Err(Unfit::Zero("max_wasm_stack_bytes"));
        }
        if self.max_table_elements == 0 {
            return Err(Unfit::Zero("max_table_elements"));
        }
        if self.most_compiled_bundles == 0 {
            return Err(Unfit::Zero("most_compiled_bundles"));
        }

        Ok(DriverBounds {
            most_concurrent_runs: self.most_concurrent_runs,
            most_suspended_runs: self.most_suspended_runs,
            fuel_per_run: self.fuel_per_run,
            memory_limit_bytes: self.memory_limit_bytes,
            most_fault_detail_bytes: self.most_fault_detail_bytes,
        })
    }
}

/// What the driver's root is made from: its bounds, and the compiler its host hands it, none on a host that compiles
/// no bundle, where every run faults that it serves no executor (ADR-0010, ADR-0064).
#[derive(Bound)]
#[kind(name = "bloomery.program.driver_config")]
pub struct DriverConfig {
    pub bounds: DriverBounds,
    pub compiler: Option<Given<ProgramCompiler>>,
}

impl DriverConfig {
    /// The same config, with `compiler` to compile its bundles with.
    #[must_use]
    pub fn with_compiler(self, compiler: Given<ProgramCompiler>) -> Self {
        Self { compiler: Some(compiler), ..self }
    }
}

/// The driver's bounds, and those it runs each program within. How many bundles its executor keeps compiled is its
/// host's.
#[derive(Plain, Debug, Clone, Copy, PartialEq, Eq)]
#[kind(name = "bloomery.program.driver_bounds")]
pub struct DriverBounds {
    /// The most runs in flight at once.
    pub most_concurrent_runs: u32,
    /// The most sampled runs held suspended at once, waiting on their clock or a capability.
    pub most_suspended_runs: u32,
    /// The fuel each run is given.
    pub fuel_per_run: u64,
    /// The most bytes a run's linear memory grows to.
    pub memory_limit_bytes: u64,
    /// The most bytes a fault's detail keeps.
    pub most_fault_detail_bytes: u32,
}

/// Settings no driver runs within (ADR-0064).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unfit {
    /// The bound named is zero.
    Zero(&'static str),
}

impl fmt::Display for Unfit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Zero(bound) => write!(f, "the driver's `{bound}` is zero, which no run is held within"),
        }
    }
}

impl Error for Unfit {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zero_bound_the_host_reads_is_refused_and_the_detail_bound_may_be_zero() {
        // Catches a check that lets a driver begin that can run nothing, or one that refuses a fault detail kept empty,
        // which is a choice a host may make.
        let zero = |change: fn(&mut DriverSettings)| {
            let mut settings = DriverSettings::default();
            change(&mut settings);
            settings.bounds()
        };
        assert_eq!(zero(|settings| settings.most_concurrent_runs = 0), Err(Unfit::Zero("most_concurrent_runs")));
        assert_eq!(zero(|settings| settings.most_suspended_runs = 0), Err(Unfit::Zero("most_suspended_runs")));
        assert_eq!(zero(|settings| settings.fuel_per_run = 0), Err(Unfit::Zero("fuel_per_run")));
        assert_eq!(zero(|settings| settings.memory_limit_bytes = 0), Err(Unfit::Zero("memory_limit_bytes")));
        assert_eq!(zero(|settings| settings.max_wasm_stack_bytes = 0), Err(Unfit::Zero("max_wasm_stack_bytes")));
        assert_eq!(zero(|settings| settings.max_table_elements = 0), Err(Unfit::Zero("max_table_elements")));
        assert_eq!(zero(|settings| settings.most_compiled_bundles = 0), Err(Unfit::Zero("most_compiled_bundles")));
        assert!(zero(|settings| settings.most_fault_detail_bytes = 0).is_ok());
    }
}
