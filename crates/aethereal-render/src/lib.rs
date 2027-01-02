//! The renderer (ADR-0021): the root that owns the GPU the chassis opens, and makes what is drawn for the actors that
//! ask it. Every actor, native or a guest, reaches the GPU through it, and everything it makes is checked as it is made,
//! so nothing it draws can fail.

pub mod bundle;
#[cfg(feature = "tools")]
mod capture;
pub mod compute;
pub mod dispatch;
pub mod draw_list;
pub mod effect;
pub mod font;
pub mod frame;
#[cfg(all(any(test, feature = "harness"), not(target_arch = "wasm32")))]
pub mod harness;
#[cfg(feature = "host")]
mod host;
pub mod inspect;
pub mod instances;
mod kerning;
pub mod mark;
pub mod mesh;
mod metrics;
pub mod pack;
pub mod pass;
pub mod placement;
pub mod prelude;
pub mod program;
pub mod readback;
#[cfg(feature = "tools")]
mod record;
mod rendering;
#[cfg(feature = "shaders")]
pub mod shaders;
pub mod shape;
mod spec;
mod state;
pub mod stats;
#[cfg(feature = "tools")]
mod stats_tool;
pub mod storage;
#[cfg(feature = "tools")]
mod target;
pub mod text;
pub mod texture;
pub mod timing;
pub mod uniforms;

#[cfg(feature = "tools")]
pub use capture::encode::{Encode, Encoded, PngEncoder, PngEncoderConfig};
#[cfg(feature = "tools")]
pub use capture::{CaptureTool, crop_or_whole, is_shown, longest_or_frame, unread};
#[cfg(feature = "host")]
pub use host::{
    AdoptSharedTexture, Gpu, MarkSharedTextureDirty, RebindSharedTexture, RendererConfig, SharedGpuHandle,
    SharedTexture, SharedTextureAdopted, SharedTextureRebound, SharedTextureRefused, image as capture_image, mapping,
    surface,
};
#[cfg(feature = "tools")]
pub use record::{RecordTool, RecordToolConfig};
pub use rendering::{Release, Renderer, Rendering};
pub use spec::{
    CAPTURE_WAIT_NANOS, Capture, Crop, PassTimes, Pixel, ReadRenderStats, ReadTarget, Record, Recorded, RenderStats,
    TargetRead, Values,
};
#[cfg(feature = "tools")]
pub use stats_tool::{StatsTool, StatsToolConfig};
#[cfg(feature = "tools")]
pub use target::{TargetTool, TargetToolConfig};
