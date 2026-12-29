//! A shader's functions run on a GPU by themselves, to be held against the Rust that works out the same.

use crate::desk::device;
use aethereal_math::Vec3;

/// The two vectors that `evaluate` of `wgsl` answers for each of `count` cases, 64 to a workgroup. It reads `asked` at
/// binding 0 of group 0 as storage, writes 32 bytes a case at binding 1, and reads `held` at binding 2 as a uniform,
/// where there is any.
pub fn computed(wgsl: &str, asked: &[u8], held: &[u8], count: usize) -> Vec<[Vec3; 2]> {
    let (device, queue) = device();
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(wgsl.into()),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &module,
        entry_point: Some("evaluate"),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    });
    let buffer = |size: usize, usage| {
        let size = size as u64;
        device.create_buffer(&wgpu::BufferDescriptor { label: None, size, usage, mapped_at_creation: false })
    };
    let given = buffer(asked.len(), wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST);
    let made = buffer(count * 32, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
    let uniform = buffer(held.len().max(16), wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST);
    let readable = buffer(count * 32, wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
    queue.write_buffer(&given, 0, asked);
    queue.write_buffer(&uniform, 0, held);
    let mut entries = vec![
        wgpu::BindGroupEntry { binding: 0, resource: given.as_entire_binding() },
        wgpu::BindGroupEntry { binding: 1, resource: made.as_entire_binding() },
    ];
    if !held.is_empty() {
        entries.push(wgpu::BindGroupEntry { binding: 2, resource: uniform.as_entire_binding() });
    }
    let layout = pipeline.get_bind_group_layout(0);
    let group =
        device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &layout, entries: &entries });

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(u32::try_from(count.div_ceil(64)).unwrap_or(0), 1, 1);
    }
    encoder.copy_buffer_to_buffer(&made, 0, &readable, 0, None);
    queue.submit([encoder.finish()]);
    readable.map_async(wgpu::MapMode::Read, .., |mapped| {
        mapped.unwrap_or_else(|error| panic!("the answers are read: {error}"));
    });
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap_or_else(|error| panic!("the GPU goes on: {error}"));

    let view = readable.get_mapped_range(..).unwrap_or_else(|error| panic!("the answers are read: {error}"));
    let floats: Vec<f32> = view.as_chunks::<4>().0.iter().map(|bytes| f32::from_ne_bytes(*bytes)).collect();
    let vector = |at: &[f32]| Vec3::new(at[0], at[1], at[2]);
    floats.as_chunks::<8>().0.iter().map(|answer| [vector(&answer[..4]), vector(&answer[4..])]).collect()
}
