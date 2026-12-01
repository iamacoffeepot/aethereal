//! Host-side resource validation, wgpu conversions, draw-list walking, readback copying, and frame ordering.

pub mod compute;
pub mod dispatch;
pub mod draw_list;
pub mod effect;
pub mod frame;
mod frame_order;
pub mod instances;
pub mod mesh;
pub mod placement;
pub mod program;
pub mod readback;
pub mod shape;
pub mod stats;
pub mod storage;
pub mod texture;
pub mod timing;
pub mod uniforms;
