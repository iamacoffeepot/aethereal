//! The driver: the engine's runner of programs, a thin root coordinator over the journal that spawns one
//! [`ProgramRun`] child actor per invocation (ADR-0064).

mod compiler;
mod executor;
mod mail;
mod root;
mod settings;
#[cfg(test)]
mod tests;

pub use compiler::{
    CompileProgramBundle, Compiling, ProgramBundleCompiled, ProgramBundleCompiler, ProgramBundleCompilerConfig,
};
pub use executor::{
    CompiledProgramBundle, ExecutionLimits, ExecutionStep, Executor, InPlaceStep, ProgramBundleCode, ProgramCompiler,
    Suspended, SuspendedRun,
};
pub use mail::{
    BundleDescribed, Call, Called, DescribeBundle, EffectHandled, EffectHandler, HandleEffect, RegisterCapability,
};
pub use root::{
    Appending, CancelRun, Driver, Fetching, Heading, PagingLog, ProgramRun, RunConfig, RunFetching, RunFinished,
    RunRelaying, RunSleeping, Unfolded, Unheaded, Unput,
};
pub use settings::{DriverBounds, DriverConfig, DriverSettings, Unfit};
