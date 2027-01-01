//! App-supplied sandboxed environments (ADR-0077): isolated child `Engine` universes built from host-supplied
//! capability providers.
//!
//! Without the `host` feature, this crate is `#![no_std]` and exposes only the typed protocol (`aether.env.*`),
//! declarative [`EnvironmentSpec`] / [`EnvironmentOutcome`] types (carrying binary payloads as zero-copy ADR-0042
//! [`Bytes`](aethereal_actor::Bytes) blobs), and erased actor markers ([`TestControl`] and [`Environments`]) so
//! `wasm32-unknown-unknown` guests can implement scenario actors and request sandboxed runs without linking any native
//! or substrate runtime.
//!
//! With the `host` feature enabled (default), the [`host`] module supplies [`EnvironmentHost`],
//! [`EnvironmentHostBuilder`], [`CapabilityProvider`], [`HostMountProvider`], [`OverlayMount`], single-threaded child
//! `Engine` execution over [`RawEnvironmentSpec`] / [`RawEnvironmentOutcome`], and the fair-scheduled [`Environments`]
//! root actor.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(feature = "host")]
extern crate std;

mod control;
#[cfg(feature = "host")]
mod host;
mod protocol;
mod root;
mod spec;

pub use control::{TestControl, TestControlConfig};
#[cfg(feature = "host")]
pub use host::{
    CapabilityProvider, ChildEngineBuilder, EnvironmentHost, EnvironmentHostBuilder, EnvironmentRunnerConfig,
    HostMountProvider, ModuleResolver, OverlayMount, OverlayMountConfig, OverlayTracker, ProviderError,
    RawCapabilitySpec, RawEnvironmentOutcome, RawEnvironmentSpec, RawEvidenceItem, RawFilesCapability, RawModuleSource,
    RawOverlayDiff, RawSeededFile, SeededMount, StoppedClock,
};
pub use protocol::{
    CapabilityList, EnvironmentResult, EnvironmentsProtocol, ListCapabilities, RecordEvidence, ReportFail, ReportPass,
    RunEnvironment, Scenario, StartScenario, TestControlProtocol,
};
pub use root::{Environments, EnvironmentsConfig};
pub use spec::{
    CapabilitySpec, ClockMode, DEFAULT_MAX_CONCURRENT_CPU, DEFAULT_MAX_STEPS, DEFAULT_TIMEOUT_MILLIS, EnvironmentId,
    EnvironmentOutcome, EnvironmentSpec, EvidenceItem, FilesAccess, FilesCapability, MissingCapabilityPolicy,
    ModuleSource, NoConfig, OverlayDiff, OverlayPersistence, ScenarioConfig, SeededFile, StepBudget,
};
