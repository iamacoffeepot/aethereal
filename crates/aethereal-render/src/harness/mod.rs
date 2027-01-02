//! What a test that draws is given, here and, by the feature `harness`, in the crates that draw with the renderer: a
//! GPU to draw on, or one that draws nothing, and the renderer's bootstrap on any desk (ADR-0036).

pub mod gpu;
#[cfg(feature = "host")]
mod renderer;

#[cfg(feature = "host")]
pub use renderer::{RendererEnds, begin_on};
