//! Host-side runtime for isolated offscreen UI Environments (`Environments`, `EnvHost`, and `EnvBoard`).

mod board;
mod manager;
#[cfg(test)]
mod tests;
mod worker;

use super::kinds::*;

pub use board::{EnvBoard, EnvBoardPin};
pub use manager::{
    EnvApplyingOverlay, EnvCaptureEncoding, EnvCaptureReading, EnvDriving, EnvInspecting, EnvResizing, EnvSettingUp,
    EnvStagingOverlay, EnvUpdatingActivity, EnvUpdatingPins, Environments, EnvironmentsConfig,
};
pub use worker::{
    ApplyEnvOverlay, EnvFramePurpose, EnvHost, EnvHostActivityReply, EnvHostConfig, EnvHostDriving, EnvHostInspecting,
    EnvHostOverlayReply, EnvHostParent, EnvHostPinsReply, EnvHostPinsSynced, EnvHostResizeReply, EnvHostSetupReply,
    HostDriveEnv, HostInspectEnv, HostPinScreen, HostResizeEnv, HostSetActivity, HostUnpinScreen, SetupEnvHost,
    ShutdownEnvHost,
};
