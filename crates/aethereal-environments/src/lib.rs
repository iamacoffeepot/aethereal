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
//! [`EnvironmentHostBuilder`], [`SharedGpu`], [`CapabilityProvider`], [`HostMountProvider`], [`OverlayMount`],
//! single-threaded child `Engine` execution (CPU and offscreen GPU) over [`RawEnvironmentSpec`] /
//! [`RawEnvironmentOutcome`], and the split CPU/GPU fair-scheduled [`Environments`] root actor.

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
    RawCapabilitySpec, RawCapturedFrame, RawEnvironmentOutcome, RawEnvironmentSpec, RawEvidenceItem,
    RawFilesCapability, RawModuleSource, RawOverlayDiff, RawSeededFile, SeededMount, SharedGpu, StoppedClock,
};
pub use protocol::{
    AdvanceFrames, CapabilityList, EnvironmentResult, EnvironmentsProtocol, FrameCapture, FramesAdvanced,
    ListCapabilities, ReadFrame, RecordEvidence, ReportFail, ReportPass, RunEnvironment, Scenario, StartScenario,
    TestControlProtocol,
};
pub use root::{Environments, EnvironmentsConfig, RunLane};
pub use spec::{
    CapabilitySpec, CapturedFrame, ClockMode, DEFAULT_MAX_CONCURRENT_CPU, DEFAULT_MAX_CONCURRENT_GPU,
    DEFAULT_MAX_STEPS, DEFAULT_TIMEOUT_MILLIS, EnvironmentId, EnvironmentOutcome, EnvironmentSpec, EvidenceItem,
    FilesAccess, FilesCapability, MAX_ENV_DIMENSION_PIXELS, MissingCapabilityPolicy, ModuleSource, NoConfig,
    OverlayDiff, OverlayPersistence, RenderMode, ScenarioConfig, SeededFile, StepBudget,
};
