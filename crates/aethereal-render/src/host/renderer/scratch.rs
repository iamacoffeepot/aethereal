//! Global transient render-target pool shared across frames within the renderer (ADR-0025).

use crate::frame::{Frame, Size, TargetKind};
use crate::host::check::stats;
use crate::shape::{ColourFormat, Samples};
use std::collections::HashMap;

/// Default number of `Render` cycles an unused scratch target stays resident before eviction.
pub const DEFAULT_SCRATCH_IDLE_CYCLES: u64 = 60;

/// Default total byte ceiling for idle scratch targets not borrowed during the current cycle.
pub const DEFAULT_MOST_IDLE_SCRATCH_BYTES: u64 = 256 * 1024 * 1024;

/// Cache key describing one physical GPU render target allocation in [`ScratchPool`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ScratchKey {
    pub size: Size,
    pub kind: TargetKind,
    pub samples: Samples,
    pub transient: bool,
}

/// One pooled GPU render target texture tracked with its generation, byte weight, and last usage.
struct ScratchEntry {
    view: wgpu::TextureView,
    generation: u64,
    bytes: u64,
    last_used_cycle: u64,
    last_owner: Option<Frame>,
}

/// Entries sharing one [`ScratchKey`], plus the per-walk borrow cursor reset before each frame runs.
#[derive(Default)]
struct Bucket {
    entries: Vec<ScratchEntry>,
    borrowed: usize,
}

/// Renderer-wide pool of transient intermediate frame targets shared sequentially across frames, with idle TTL and
/// idle-byte LRU eviction.
pub struct ScratchPool {
    buckets: HashMap<ScratchKey, Bucket>,
    cycle: u64,
    next_generation: u64,
    resident_bytes: u64,
    idle_cycles: u64,
    most_idle_bytes: u64,
    allow_transient: bool,
    transient_saves_memory: bool,
}

impl ScratchPool {
    /// Creates an empty pool configured for `device` with default idle TTL and idle-byte ceiling.
    pub fn new(device: &wgpu::Device) -> Self {
        let info = device.adapter_info();
        Self {
            buckets: HashMap::new(),
            cycle: 0,
            next_generation: 1,
            resident_bytes: 0,
            idle_cycles: DEFAULT_SCRATCH_IDLE_CYCLES,
            most_idle_bytes: DEFAULT_MOST_IDLE_SCRATCH_BYTES,
            allow_transient: info.backend != wgpu::Backend::BrowserWebGpu,
            transient_saves_memory: info.transient_saves_memory == Some(true),
        }
    }

    /// Advances the pool cycle counter at the start of a `Render` cycle and resets borrow cursors.
    pub fn begin_cycle(&mut self) {
        self.cycle = self.cycle.saturating_add(1);
        self.begin_walk();
    }

    /// Resets per-bucket borrow cursors before preparing the next frame in the same `Render` cycle.
    pub fn begin_walk(&mut self) {
        for bucket in self.buckets.values_mut() {
            bucket.borrowed = 0;
        }
    }

    /// Borrows a texture view matching `key` for `owner`, allocating on a miss and returning `(view, generation)`.
    pub fn borrow(&mut self, device: &wgpu::Device, key: ScratchKey, owner: Frame) -> (wgpu::TextureView, u64) {
        let bucket = self.buckets.entry(key).or_default();
        let index = bucket.borrowed;
        bucket.borrowed += 1;
        if let Some(entry) = bucket.entries.get_mut(index) {
            entry.last_used_cycle = self.cycle;
            entry.last_owner = Some(owner);
            return (entry.view.clone(), entry.generation);
        }

        let view = allocate_target(device, key.size, key.kind, key.samples, key.transient && self.allow_transient);
        let bytes = texture_resident_bytes(view.texture(), self.transient_saves_memory);
        let generation = self.next_generation;
        self.next_generation = self.next_generation.saturating_add(1);
        self.resident_bytes = self.resident_bytes.saturating_add(bytes);
        bucket.entries.push(ScratchEntry {
            view: view.clone(),
            generation,
            bytes,
            last_used_cycle: self.cycle,
            last_owner: Some(owner),
        });

        (view, generation)
    }

    /// Evicts entries unused for at least `idle_cycles` and trims oldest idle entries exceeding `most_idle_bytes`,
    /// never evicting entries borrowed during the current cycle. Returns whether any entry was dropped.
    pub fn sweep(&mut self) -> bool {
        let mut evicted = false;
        let cycle = self.cycle;
        let idle_cycles = self.idle_cycles;
        let resident_bytes = &mut self.resident_bytes;

        self.buckets.retain(|_, bucket| {
            bucket.borrowed = 0;
            bucket.entries.retain(|entry| {
                let expired = cycle.saturating_sub(entry.last_used_cycle) >= idle_cycles;
                if expired {
                    *resident_bytes = resident_bytes.saturating_sub(entry.bytes);
                    evicted = true;
                }
                !expired
            });
            !bucket.entries.is_empty()
        });

        let mut idle_bytes: u64 = self
            .buckets
            .values()
            .flat_map(|bucket| bucket.entries.iter())
            .filter(|entry| entry.last_used_cycle < cycle)
            .map(|entry| entry.bytes)
            .sum();

        while idle_bytes > self.most_idle_bytes {
            let oldest = self
                .buckets
                .iter()
                .flat_map(|(key, bucket)| {
                    bucket
                        .entries
                        .iter()
                        .enumerate()
                        .filter(|(_, entry)| entry.last_used_cycle < cycle)
                        .map(move |(index, entry)| (*key, index, entry.last_used_cycle, entry.generation))
                })
                .min_by_key(|(_, _, last_used_cycle, generation)| (*last_used_cycle, *generation));

            let Some((key, index, _, _)) = oldest else {
                break;
            };
            if let Some(bucket) = self.buckets.get_mut(&key) {
                let removed = bucket.entries.remove(index);
                self.resident_bytes = self.resident_bytes.saturating_sub(removed.bytes);
                idle_bytes = idle_bytes.saturating_sub(removed.bytes);
                evicted = true;
                if bucket.entries.is_empty() {
                    self.buckets.remove(&key);
                }
            }
        }

        evicted
    }

    /// Advances the pool cycle on an undrawn `Render` cycle and sweeps expired idle entries. Returns whether any entry
    /// was dropped.
    pub fn advance_and_sweep(&mut self) -> bool {
        if self.buckets.is_empty() {
            return false;
        }
        self.begin_cycle();

        self.sweep()
    }

    /// Drops every pooled texture immediately (used when no frames or windows remain alive). Returns whether any entry
    /// was dropped.
    pub fn clear(&mut self) -> bool {
        if self.buckets.is_empty() {
            return false;
        }
        self.buckets.clear();
        self.resident_bytes = 0;

        true
    }

    /// Resident GPU memory held by pooled scratch targets, excluding memoryless transient attachments where the
    /// adapter reports `transient_saves_memory == Some(true)`.
    pub const fn resident_bytes(&self) -> u64 {
        self.resident_bytes
    }

    /// Returns the pooled texture for `generation` if it is still resident and was last written by `owner`.
    pub fn view_if_owned_by(&self, generation: u64, owner: Frame) -> Option<&wgpu::Texture> {
        self.buckets.values().flat_map(|bucket| bucket.entries.iter()).find_map(|entry| {
            (entry.generation == generation && entry.last_owner == Some(owner)).then(|| entry.view.texture())
        })
    }

    /// Overrides the idle cycle threshold for deterministic eviction tests.
    #[cfg(test)]
    pub const fn set_idle_cycles(&mut self, idle_cycles: u64) {
        self.idle_cycles = idle_cycles;
    }

    /// Overrides the idle byte ceiling for deterministic LRU cap tests.
    #[cfg(test)]
    pub const fn set_most_idle_bytes(&mut self, most_idle_bytes: u64) {
        self.most_idle_bytes = most_idle_bytes;
    }

    /// Total number of pooled textures currently resident across all buckets.
    #[cfg(test)]
    pub fn entry_count(&self) -> usize {
        self.buckets.values().map(|bucket| bucket.entries.len()).sum()
    }

    /// Returns the texture view for `generation` if currently resident in the pool.
    #[cfg(test)]
    pub fn view_by_generation(&self, generation: u64) -> Option<&wgpu::TextureView> {
        self.buckets
            .values()
            .flat_map(|bucket| bucket.entries.iter())
            .find_map(|entry| (entry.generation == generation).then_some(&entry.view))
    }

    /// Recounts resident bytes by walking every pooled texture, to verify `resident_bytes` never drifts.
    #[cfg(test)]
    pub fn resident_bytes_counted(&self) -> u64 {
        self.buckets
            .values()
            .flat_map(|bucket| bucket.entries.iter())
            .map(|entry| texture_resident_bytes(entry.view.texture(), self.transient_saves_memory))
            .sum()
    }
}

/// Allocates a render target texture at `size` of `kind` and `samples`, using `TRANSIENT_ATTACHMENT` for single-pass
/// 4x attachments when `use_transient` is true.
pub fn allocate_target(
    device: &wgpu::Device,
    size: Size,
    kind: TargetKind,
    samples: Samples,
    use_transient: bool,
) -> wgpu::TextureView {
    let format = match kind {
        TargetKind::Float => ColourFormat::Rgba16Float.wgpu(),
        TargetKind::Rgba8 => ColourFormat::Rgba8.wgpu(),
        TargetKind::Uint => ColourFormat::R32Uint.wgpu(),
        TargetKind::Depth => wgpu::TextureFormat::Depth32Float,
        TargetKind::Depth16 => wgpu::TextureFormat::Depth16Unorm,
    };
    let usage = match (samples, use_transient) {
        (Samples::One, _) => {
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
        }
        (Samples::Four, true) => wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TRANSIENT_ATTACHMENT,
        (Samples::Four, false) => wgpu::TextureUsages::RENDER_ATTACHMENT,
    };

    device
        .create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: size.width, height: size.height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: samples.count(),
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

/// Resident bytes of `texture`, counting `0` for `TRANSIENT_ATTACHMENT` when `transient_saves_memory` is true.
pub fn texture_resident_bytes(texture: &wgpu::Texture, transient_saves_memory: bool) -> u64 {
    if transient_saves_memory && texture.usage().contains(wgpu::TextureUsages::TRANSIENT_ATTACHMENT) {
        0
    } else {
        stats::texture_bytes(texture)
    }
}
