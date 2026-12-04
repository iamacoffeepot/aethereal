//! Host-side GPU statistics accounting, memory sizing, and pass-time naming (ADR-0053).

#[cfg(test)]
mod tests;

use crate::frame::Frame;
use crate::pass::PassName;
use crate::stats::{FrameDrawn, GpuDescribed, GpuMemory, PassTime};
use aethereal_data::{Str, text};

impl GpuMemory {
    /// Counts `more` in, each kind into its own.
    pub(crate) const fn add(&mut self, more: Self) {
        self.meshes_bytes = self.meshes_bytes.saturating_add(more.meshes_bytes);
        self.textures_bytes = self.textures_bytes.saturating_add(more.textures_bytes);
        self.targets_bytes = self.targets_bytes.saturating_add(more.targets_bytes);
        self.buffers_bytes = self.buffers_bytes.saturating_add(more.buffers_bytes);
        self.atlas_bytes = self.atlas_bytes.saturating_add(more.atlas_bytes);
    }

    /// Counts `gone` out, each kind out of its own.
    pub(crate) const fn remove(&mut self, gone: Self) {
        self.meshes_bytes = self.meshes_bytes.saturating_sub(gone.meshes_bytes);
        self.textures_bytes = self.textures_bytes.saturating_sub(gone.textures_bytes);
        self.targets_bytes = self.targets_bytes.saturating_sub(gone.targets_bytes);
        self.buffers_bytes = self.buffers_bytes.saturating_sub(gone.buffers_bytes);
        self.atlas_bytes = self.atlas_bytes.saturating_sub(gone.atlas_bytes);
    }
}

/// A pass a frame ran, before the GPU's time over it is mapped back: its frame, its name, and its label.
#[derive(Debug, PartialEq, Eq)]
pub struct Ran {
    pub frame: Frame,
    pub pass: PassName,
    pub label: Str,
}

impl GpuDescribed {
    /// The adapter `info` describes.
    #[must_use]
    pub fn of(info: &wgpu::AdapterInfo) -> Self {
        Self {
            name: Str::copy_str(&info.name),
            device_type: text!("{:?}", info.device_type),
            backend: Str::from_static(info.backend.to_str()),
            driver: Str::copy_str(&info.driver),
            driver_info: Str::copy_str(&info.driver_info),
        }
    }
}

/// Each pass's nanoseconds, `nanos`, in the order the passes ran, beside the pass it is of, `named`, in the same order:
/// what [`GpuTimes::Took`] holds. A pass with no time, as when fewer were mapped back than were run, is left out, and
/// so is a time with no pass.
pub fn named(named: Vec<Ran>, nanos: &[u64]) -> Vec<PassTime> {
    named
        .into_iter()
        .zip(nanos)
        .map(|(Ran { frame, pass, label }, &nanos)| PassTime { frame, pass, label, nanos })
        .collect()
}

/// What a frame's recording counts: nothing, while no one is sent [`FrameStats`], or each draw it records.
#[derive(Debug, PartialEq, Eq)]
pub enum Tally {
    /// No one is sent them: nothing is counted.
    Off,
    /// Each draw recorded is counted into this.
    On(FrameDrawn),
}

impl Tally {
    /// Counts one draw of `triangles`, when it counts.
    pub const fn draw(&mut self, triangles: u64) {
        if let Self::On(drawn) = self {
            drawn.draws += 1;
            drawn.triangles += triangles;
        }
    }
}

/// The triangles of `count` instances of a mesh drawn with `indices` indices, as a list of triangles.
pub fn triangles(indices: u32, count: u32) -> u64 {
    u64::from(indices / 3) * u64::from(count)
}

/// The bytes of `texture`'s first level, each of its samples: its width, height, and layers, by its format's bytes
/// a texel. A format whose texels are not counted alone, a depth and stencil together, is counted at four.
pub fn texture_bytes(texture: &wgpu::Texture) -> u64 {
    let size = texture.size();
    let texel = texture.format().block_copy_size(None).unwrap_or(4);
    let texels = u64::from(size.width) * u64::from(size.height) * u64::from(size.depth_or_array_layers);

    texels * u64::from(texel) * u64::from(texture.sample_count())
}
