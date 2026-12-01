//! Timing: how long the GPU took over each pass of a frame, read from timestamps it writes as each pass begins and
//! ends, on a device that has them (ADR-0023).

use aethereal_data::Plain;

/// Asks the renderer how long the GPU takes over each pass of the next frame it draws. Answered with [`Timed`] once
/// the GPU has drawn it and the host has mapped its timestamps back, a frame or more later; refused at once on a
/// device without timestamps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.time_frame")]
pub struct TimeFrame;

/// What the renderer answers [`TimeFrame`] with.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.timed")]
pub enum Timed {
    /// The nanoseconds from the beginning of each pass to its end, in the order they run: each pass of each frame
    /// that ends on a texture, in the order the frames run, then each pass of the main frame of each window drawn,
    /// in the order its chassis opened them.
    Took {
        passes: Vec<u64>,
    },
    Refused(TimingRefused),
}

/// Why a frame was not timed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.timing_refused")]
pub enum TimingRefused {
    /// The device has no timestamps: the GPU it was opened on does not offer WebGPU's `timestamp-query`.
    Unsupported,
    /// The GPU did not map the timestamps back.
    Unmapped,
}
