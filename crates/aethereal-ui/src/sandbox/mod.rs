//! Offscreen UI sandbox (ADR-0054, ADR-0056, ADR-0059): runs any pinned UI screen in complete isolation on its own
//! offscreen GPU texture (`Frame::Texture`), without opening an OS window or touching live board screens.
//!
//! Plain request, reply, and tool spec types are built with no feature; the [`UiSandbox`] root, [`SandboxHost`]
//! per-sandbox texture owner, and [`UiSandboxTools`] worker are behind the `board` feature.

#[cfg(feature = "board")]
mod host;
mod kinds;
#[cfg(feature = "board")]
mod manager;
#[cfg(all(feature = "board", not(target_arch = "wasm32")))]
#[cfg(test)]
mod tests;
#[cfg(feature = "board")]
mod tools;

#[cfg(feature = "board")]
pub use host::{SandboxHost, SandboxHostConfig, SandboxOrigin, SandboxSetupReply, SetupSandbox, ShutdownSandbox};
pub use kinds::{
    CaptureUiSandbox, CloseUiSandbox, DEFAULT_SANDBOX_HEIGHT, DEFAULT_SANDBOX_SCALE, DEFAULT_SANDBOX_WIDTH,
    DriveUiSandbox, InspectUiSandbox, ListUiSandboxes, MAX_SANDBOX_DIMENSION, OpenUiSandbox, OpenUiSandboxBlob,
    SandboxInfo, SandboxScreen, UiSandboxCaptureReply, UiSandboxControl, UiSandboxDriveReply, UiSandboxInspectReply,
    UiSandboxList, UiSandboxReply,
};
#[cfg(feature = "board")]
pub use manager::{DEFAULT_MAX_SANDBOXES, UiSandbox, UiSandboxConfig};
#[cfg(feature = "board")]
pub use tools::{UiSandboxTools, UiSandboxToolsConfig};
