//! What `render_stats` takes and answers.

use crate::stats::{FrameStats, GpuDescribed, PassTime};
use aethereal_data::Plain;
use aethereal_tools::ToolSpec;

/// What the agent asks `render_stats` for: the next frame's statistics, and its passes' times unless `gpu_times` is
/// false.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.read_render_stats")]
pub struct ReadRenderStats {
    /// Whether to wait for the GPU's time over the frame's passes too, which comes a frame or more later: yes when
    /// left out.
    #[flag(short = 'g')]
    pub gpu_times: Option<bool>,
}

/// What `render_stats` answers: the frame's statistics, the adapter the renderer draws on, and the GPU's time over the
/// passes of a frame drawn since the call.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.render_stats")]
pub struct RenderStats {
    pub frame: FrameStats,
    pub adapter: GpuDescribed,
    pub gpu_times: PassTimes,
}

/// The GPU's time over a frame's passes, as `render_stats` answers it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.pass_times")]
pub enum PassTimes {
    /// Each pass of the frame of the cycle at `elapsed_nanos`, in the order they ran.
    Took { elapsed_nanos: u64, passes: Vec<PassTime> },
    /// The device has no timestamps.
    Unsupported,
    /// The call asked for none.
    Unasked,
    /// The frame read drew nothing, as no window was drawn: no pass ran for the GPU to time.
    Undrawn,
}

/// `render_stats`.
impl ToolSpec for ReadRenderStats {
    const NAME: &'static str = "render_stats";
    const DOC: &'static str = "Reads the renderer's statistics of the next frame it draws. They are as the dev \
        overlay's meters show them: the cycle's elapsed_nanos, which lines it up with Tick; the frame budget, a Limit \
        the frames are paced to (capped:N, or fifo at the display's refresh) or a Reference they are drawn against \
        (uncapped, at the display's refresh); the draws, triangles, and bytes written to the GPU since the frame \
        before; the GPU memory of what the renderer made, by meshes, textures, render targets, buffers, and the glyph \
        atlas; how many meshes, textures, programs, placements, and texts are alive; how full the glyph atlas is; and \
        the adapter it draws on. Unless gpu_times is false, it also waits for the GPU's time over each pass of a \
        frame drawn since the call, a frame or more later, each beside its frame, its pass's type id, and its label, \
        the name of the pass's kind (aether.render.main); Unsupported on a device without timestamps. A cycle that \
        drew nothing, as while no window is shown or the compositor asks for no window's frame, is answered with \
        drawn Undrawn and gpu_times Undrawn. Nothing is answered while the clock is held and no cycle runs.";
    type Input = Self;
    type Output = RenderStats;
}
