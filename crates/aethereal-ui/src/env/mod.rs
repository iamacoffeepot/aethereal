//! Isolated offscreen UI Environments (Bloomery ADR-0002): unifies multi-layer offscreen verification and live
//! viewport previews over one typed [`EnvId`] primitive.
//!
//! Plain protocol types (`EnvId`, `EnvBranchId`, `SeedMode`, `EnvActivity`, `AgentDriveTelemetry`, `EnvInfo`, and
//! `EnvironmentsControl`) are built with no feature flag so `wasm32` guests can address Environments cleanly. The
//! `Environments` supervisor, `EnvHost` per-Environment texture owner, and `EnvBoard` 3-layer pin table are
//! gated behind the `board` feature.

#[cfg(feature = "board")]
mod board;
#[cfg(feature = "board")]
mod host;
mod kinds;
#[cfg(feature = "board")]
mod manager;
#[cfg(all(feature = "board", not(target_arch = "wasm32")))]
#[cfg(test)]
mod tests;

#[cfg(feature = "board")]
pub use board::{EnvBoard, EnvBoardPin};
#[cfg(feature = "board")]
pub use host::{
    ApplyEnvOverlay, EnvFramePurpose, EnvHost, EnvHostActivityReply, EnvHostConfig, EnvHostDriving, EnvHostInspecting,
    EnvHostOverlayReply, EnvHostParent, EnvHostPinsReply, EnvHostPinsSynced, EnvHostResizeReply, EnvHostSetupReply,
    HostDriveEnv, HostInspectEnv, HostPinScreen, HostResizeEnv, HostSetActivity, HostUnpinScreen, SetupEnvHost,
    ShutdownEnvHost,
};
pub use kinds::{
    AgentDriveTelemetry, CaptureEnv, CloseEnv, DEFAULT_ENV_HEIGHT_PIXELS, DEFAULT_ENV_SCALE, DEFAULT_ENV_WIDTH_PIXELS,
    DEFAULT_MAX_ENVS, DriveEnv, EnvActivity, EnvBranchId, EnvCaptureReply, EnvDriveReply, EnvId, EnvInfo,
    EnvInspectReply, EnvList, EnvOverlayEntry, EnvOverlayReply, EnvPinSpec, EnvReply, EnvironmentsControl, InspectEnv,
    ListEnvs, MAX_ENV_DIMENSION_PIXELS, ModuleOrigin, OpenEnv, PinEnvScreen, ResizeEnv, SeedMode, SetEnvActivity,
    StageEnvOverlay, UnpinEnvScreen,
};
#[cfg(feature = "board")]
pub use manager::{
    EnvApplyingOverlay, EnvCaptureEncoding, EnvCaptureReading, EnvDriving, EnvInspecting, EnvResizing, EnvSettingUp,
    EnvStagingOverlay, EnvUpdatingActivity, EnvUpdatingPins, Environments, EnvironmentsConfig,
};
