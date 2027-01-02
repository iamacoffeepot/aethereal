//! The GPU the chassis opens and hands the renderer: a device and its queue. The windows it draws to, each in the
//! format of its own surface, which the chassis keeps, the render root learns through its config (ADR-0010, ADR-0021,
//! ADR-0024).

use aethereal_actor::Resource;
use crossbeam_queue::SegQueue;
use std::sync::Arc;

/// The most uncaptured GPU errors buffered between renderer turns before newer ones are dropped.
const MOST_QUEUED_GPU_ERRORS: usize = 64;

/// Cloneable bootstrap provision exposing the host's shared `wgpu::Device` and `wgpu::Queue` to sibling host roots
/// (such as `Environments`, ADR-0077 Phase C).
#[derive(Clone)]
pub struct SharedGpuHandle {
    device: wgpu::Device,
    queue: wgpu::Queue,
}

impl SharedGpuHandle {
    /// Creates a shared GPU provision handle for sibling host roots.
    #[must_use]
    pub const fn new(device: wgpu::Device, queue: wgpu::Queue) -> Self {
        Self { device, queue }
    }

    /// Borrowed shared `wgpu::Device`.
    #[must_use]
    pub const fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// Borrowed shared `wgpu::Queue`.
    #[must_use]
    pub const fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }
}

/// A device and its queue, with a sink for uncaptured GPU validation/runtime errors logged by the renderer. Each
/// window's surface is the chassis's ([`WindowSurface`](crate::surface::WindowSurface)), which hands the renderer each
/// frame's texture.
pub struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    errors: Arc<SegQueue<String>>,
}

impl Resource for Gpu {}

impl Gpu {
    /// The limits a chassis asks of an adapter that offers `offered`: WebGPU's defaults, but for the adapter's own
    /// storage binding size and buffer size, which size what a program may make, and its own count of storage buffers a
    /// stage binds, which a compute pass over paged geometry needs past the default of eight. wgpu also counts a
    /// stage's buffers of every kind together, twenty-eight by default, so that count is the adapter's own too, or it
    /// would hold the storage buffers below what the device says it binds.
    ///
    /// The count has a cost: a program that binds more than eight storage buffers in a stage may be refused on a device
    /// that offers fewer than it binds, as WebGPU promises only eight. The renderer refuses it as it is made, by the
    /// limits this device was given, naming storage as the kind it lists too many of.
    ///
    /// The limits are never more than the adapter offers, so asking cannot fail where the defaults would not.
    #[must_use]
    pub fn limits(offered: &wgpu::Limits) -> wgpu::Limits {
        wgpu::Limits {
            max_storage_buffer_binding_size: offered.max_storage_buffer_binding_size,
            max_buffer_size: offered.max_buffer_size,
            max_storage_buffers_per_shader_stage: offered.max_storage_buffers_per_shader_stage,
            max_buffers_and_acceleration_structures_per_shader_stage: offered
                .max_buffers_and_acceleration_structures_per_shader_stage,
            ..wgpu::Limits::default()
        }
    }

    /// The GPU of `device` and `queue`, routing uncaptured GPU errors into a bounded queue that the renderer drains
    /// and logs at `Error` instead of panicking inside a turn.
    #[must_use]
    pub fn new(device: wgpu::Device, queue: wgpu::Queue) -> Self {
        let errors = Arc::new(SegQueue::new());
        let sink = Arc::clone(&errors);
        device.on_uncaptured_error(Arc::new(move |error| {
            if sink.len() < MOST_QUEUED_GPU_ERRORS {
                sink.push(error.to_string());
            }
        }));

        Self { device, queue, errors }
    }

    /// The device.
    #[must_use]
    pub const fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// The device's queue.
    #[must_use]
    pub const fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// Drains any uncaptured GPU errors queued since the last drain.
    pub(crate) fn drain_errors(&self) -> Vec<String> {
        let mut drained = Vec::new();
        while let Some(error) = self.errors.pop() {
            drained.push(error);
        }

        drained
    }
}
