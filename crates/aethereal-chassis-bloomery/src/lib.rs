//! Bloomery, the desktop omni-application: a soft, pixel-dithered stone-and-washi ground, the live guest
//! screens a person's requests take form as on [`Screens`](aethereal_ui::Screens) over it, and one quiet
//! request bar, the desk, over both.
//!
//! Both [`VoidBackdrop`] (`PinLayer::Back`) and [`Desk`] (`PinLayer::Top`) are bundled as hot-reloadable default WASM
//! guests on `Screens<(VoidBackdrop, Desk)>` (ADR-0054), so the shell itself can be refined live in place without
//! restarting the window. Each is a module of its own: the backdrop (`aethereal-bloomery-backdrop`) and desk (`aethereal-bloomery-desk`) are crates of their own,
//! re-exported here, so editing one rebuilds and reloads it alone (ADR-0071):
//!
//! ```text
//! Screens<(VoidBackdrop, Desk)>
//!   ├── Back  ──> VoidBackdrop: ordered Bayer pixel-dithered warm ground, opaque
//!   ├── Board ──> guest screens pinned as requests take form (none while inert)
//!   └── Top   ──> Desk: centered cherry blossom + request bar while inert, docked foot bar with separate fold
//!                 control once active, or quiet bottom-right pill when folded
//! ```

#![forbid(unsafe_code)]

#[cfg(all(test, not(target_arch = "wasm32")))]
mod backdrop_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod desk_tests;
#[cfg(not(target_arch = "wasm32"))]
pub mod host;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod idle_tests;
#[cfg(not(target_arch = "wasm32"))]
pub mod runtime;
#[cfg(not(target_arch = "wasm32"))]
pub mod splash;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

#[cfg(not(target_arch = "wasm32"))]
pub use aethereal_bloomery_agent::AgentBus;
pub use aethereal_bloomery_backdrop::{BackdropFocus, BackdropStyle, MapperStyle, SetBackdropStyle, VoidBackdrop};
pub use aethereal_bloomery_desk::{
    Activity, Desk, DeskRequested, DeskState, PickPin, Placement, RailSide, Stroke, Visibility,
};
#[cfg(not(target_arch = "wasm32"))]
pub use aethereal_bloomery_pong::Pong;
#[cfg(not(target_arch = "wasm32"))]
pub use aethereal_bloomery_sandbox::Sandbox;
pub use aethereal_bloomery_settings::Settings;
pub use aethereal_bloomery_stage::{
    AllocateProjectId, BackdropControl, BindStageActor, MergeStatus, PatchDiffStats, PlaybackStage, PublishStageState,
    QueuedPatch, Stage, StageAction, StageActor, StageActorCommand, StageBus, StageBusCommand, StageControl,
    StageFrameUpdate, StageGuest, StageHubSnapshot, StagePlayback, StageRect, StageState, StageUpgradeNotice,
    StageUpgradeState, SubscribeBackdrop, WorkerJob, WorkerPhase, stage,
};
#[cfg(not(target_arch = "wasm32"))]
pub use splash::{BootError, BootSplash, BootSplashConfig, BootSplashControl, DismissBootSplash, UpdateBootSplash};
