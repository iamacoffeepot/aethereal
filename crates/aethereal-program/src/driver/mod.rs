//! The driver: the engine's runner of programs, a root actor over the journal and the host's [`Executor`] (ADR-0064,
//! §6).

mod executor;
mod jobs;
mod mail;
mod root;
mod settings;
#[cfg(test)]
mod tests;

pub use executor::{ExecutionLimits, ExecutionStep, Executor, Suspended, SuspendedRun};
pub use jobs::{ResumeRun, Resumed, StartRun, Stepped, Stepping};
pub use mail::{
    BundleDescribed, Call, Called, DescribeBundle, EffectHandled, EffectHandler, HandleEffect, RegisterCapability,
};
pub use root::{Appending, Driver, Fetching, Heading, PagingLog, Relaying, Sleeping, Unfolded, Unheaded, Unput};
pub use settings::{DriverConfig, DriverSettings, Unfit};
