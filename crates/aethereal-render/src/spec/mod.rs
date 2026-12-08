//! What the renderer's tools take and answer, and each one's [`ToolSpec`](aethereal_tools::ToolSpec) (ADR-0037): plain
//! data built with no feature, so a program that only calls them names them here. Their workers are the `tools`
//! feature's.

mod capture;
mod record;
mod stats;
mod target;

pub use capture::{CAPTURE_WAIT_NANOS, Capture, Crop};
pub use record::{Record, Recorded};
pub use stats::{PassTimes, ReadRenderStats, RenderStats};
pub use target::{Pixel, ReadTarget, TargetRead, Values};
