//! Isolated offscreen UI Environments (Bloomery ADR-0002): unifies multi-layer offscreen verification and live
//! viewport previews over one typed [`EnvId`] primitive.
//!
//! Plain protocol types (`kinds`) compile with no feature flag so `wasm32` guests can address Environments cleanly;
//! the host runtime (`Environments`, `EnvHost`, `EnvBoard`) lives behind a single `board` feature boundary in `host`.

#[cfg(feature = "board")]
mod host;
mod kinds;

#[cfg(feature = "board")]
pub use host::{
    ApplyEnvOverlay, EnvApplyingOverlay, EnvBoard, EnvBoardPin, EnvCaptureEncoding, EnvCaptureReading, EnvDriving,
    EnvFramePurpose, EnvHost, EnvHostActivityReply, EnvHostConfig, EnvHostDriving, EnvHostInspecting,
    EnvHostOverlayReply, EnvHostParent, EnvHostPinsReply, EnvHostPinsSynced, EnvHostResizeReply, EnvHostSetupReply,
    EnvInspecting, EnvResizing, EnvSettingUp, EnvStagingOverlay, EnvUpdatingActivity, EnvUpdatingPins, Environments,
    EnvironmentsConfig, HostDriveEnv, HostInspectEnv, HostPinScreen, HostResizeEnv, HostSetActivity, HostUnpinScreen,
    SetupEnvHost, ShutdownEnvHost,
};
pub use kinds::{
    AgentDriveTelemetry, CaptureEnv, CloseEnv, DEFAULT_ENV_HEIGHT_PIXELS, DEFAULT_ENV_SCALE, DEFAULT_ENV_WIDTH_PIXELS,
    DEFAULT_MAX_ENVS, DriveEnv, EnvActivity, EnvBranchId, EnvCaptureReply, EnvDriveReply, EnvId, EnvInfo,
    EnvInspectReply, EnvList, EnvOverlayEntry, EnvOverlayReply, EnvPinSpec, EnvReply, EnvironmentsControl, InspectEnv,
    ListEnvs, MAX_ENV_DIMENSION_PIXELS, ModuleOrigin, OpenEnv, PinEnvScreen, ResizeEnv, SeedMode, SetEnvActivity,
    StageEnvOverlay, UnpinEnvScreen,
};
