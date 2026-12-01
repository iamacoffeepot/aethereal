//! The GPU the chassis opens and hands the renderer: a device and its queue. The windows it draws to, each in the
//! format of its own surface, which the chassis keeps, the render root learns through its config (ADR-0010, ADR-0021,
//! ADR-0024).

use aethereal_actor::Resource;
use crossbeam_queue::SegQueue;
use std::sync::Arc;

/// The most uncaptured GPU errors buffered between renderer turns before newer ones are dropped.
const MOST_QUEUED_GPU_ERRORS: usize = 64;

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
    /// The limits a chassis asks of an adapter that offers `offered`: WebGPU's defaults, but for the two that size what
    /// a program may make, a storage binding and a buffer, which are the adapter's own. A program written against one
    /// device then needs no more than most devices have of anything else, and the renderer refuses what this device
    /// cannot hold by the limits it was given, naming the limit. They are never more than the adapter offers, so asking
    /// cannot fail where the defaults would not.
    #[must_use]
    pub fn limits(offered: &wgpu::Limits) -> wgpu::Limits {
        wgpu::Limits {
            max_storage_buffer_binding_size: offered.max_storage_buffer_binding_size,
            max_buffer_size: offered.max_buffer_size,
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
