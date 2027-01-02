//! The mark program (ADR-0061): valid WGSL whose layout is the one its placements are made with, on the device that
//! draws nothing; marks gathered into layers by their document; and, where the machine has a GPU adapter, a field's edge
//! drawn a pixel wide where it falls, to a fraction of a pixel, turned about its pivot, and cut at its `viewBox`.

use super::{buffer, buffer_layout, rect, rendered, texture};
use crate::draw::{Binding, Content, FRAME_BYTES, MARK_BYTES, MSDF_PROGRAM, PLACE, SHADE, frame_bytes, layered, mark};
use crate::draw::{corner_layout, mark_layout};
use crate::svg::{SvgId, SvgSource};
use crate::widget::{MarkDraw, Piece};
use aethereal_math::{Rect2, Vec2};
use aethereal_render::harness::gpu;
use aethereal_render::text::Colour;
use core::f32::consts::PI;
use std::borrow::Cow;

/// The mark program's pipeline on `device`, drawing into Rgba8 by alpha, binding the frame's size, the field, and its
/// sampler.
fn mark_pipeline(device: &wgpu::Device) -> wgpu::RenderPipeline {
    let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
        ty,
        count: None,
    };
    let uniform = wgpu::BindingType::Buffer {
        ty: wgpu::BufferBindingType::Uniform,
        has_dynamic_offset: false,
        min_binding_size: wgpu::BufferSize::new(u64::from(FRAME_BYTES)),
    };
    let field = wgpu::BindingType::Texture {
        sample_type: wgpu::TextureSampleType::Float { filterable: true },
        view_dimension: wgpu::TextureViewDimension::D2,
        multisampled: false,
    };
    let own = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[
            entry(0, uniform),
            entry(1, field),
            entry(2, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)),
        ],
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(&own)],
        immediate_size: 0,
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(MSDF_PROGRAM)),
    });
    let (corner_stride, corner_attributes) = buffer_layout(&corner_layout());
    let (mark_stride, mark_attributes) = buffer_layout(&mark_layout());
    let buffers = [
        Some(wgpu::VertexBufferLayout {
            array_stride: corner_stride,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &corner_attributes,
        }),
        Some(wgpu::VertexBufferLayout {
            array_stride: mark_stride,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &mark_attributes,
        }),
    ];
    let target = wgpu::ColorTargetState {
        format: wgpu::TextureFormat::Rgba8Unorm,
        blend: Some(wgpu::BlendState::ALPHA_BLENDING),
        write_mask: wgpu::ColorWrites::ALL,
    };

    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some(PLACE),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &buffers,
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some(SHADE),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(target)],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// The id of a document of `text`.
fn svg(text: &str) -> SvgId {
    SvgSource::new(text).id()
}

/// A white mark of `svg` whose field's quad is `quad` and whose `viewBox` is `view_box` of it, not turned, reaching
/// from 0 to 1 across 8 texels, cut to a clip far past it.
fn white(svg: SvgId, quad: Rect2, view_box: Rect2) -> MarkDraw {
    MarkDraw {
        svg,
        rect: quad,
        view_box,
        pivot: quad.center(),
        angle: 0.0,
        span: 8.0,
        clip: rect([-100.0, -100.0], [100.0, 100.0]),
        colour: Colour::WHITE,
    }
}

#[test]
fn the_mark_program_is_valid_and_reads_what_its_placements_give_it() {
    // Catches mark WGSL the renderer would refuse, and a mark record layout that does not match what it reads, on
    // every machine, as the library's program's test does.
    let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);

    let _ = mark_pipeline(&device);

    assert_eq!(pollster::block_on(scope.pop()).map(|error| error.to_string()), None);
}

#[test]
fn marks_of_one_document_in_a_row_are_one_layer_and_another_document_starts_another() {
    // Catches marks of two documents drawn in one layer, which binds one field for both, and a run of one document's
    // marks split into a layer each, a placement for each icon of a list.
    let (star, ring) = (svg("<svg>star</svg>"), svg("<svg>ring</svg>"));
    let whole = rect([0.0, 0.0], [1.0, 1.0]);
    let mut pieces = vec![
        Piece::Mark(white(star, rect([0.0, 0.0], [8.0, 8.0]), whole)),
        Piece::Mark(white(star, rect([8.0, 0.0], [16.0, 8.0]), whole)),
        Piece::Mark(white(ring, rect([16.0, 0.0], [24.0, 8.0]), whole)),
    ];

    let layers = layered(&mut pieces);

    let shape: Vec<(Binding, usize)> = layers
        .iter()
        .filter_map(|layer| match layer {
            Content::Quads { binding, records } => Some((*binding, records.len() / MARK_BYTES as usize)),
            Content::Text { .. } => None,
        })
        .collect();
    assert_eq!(shape, vec![(Binding::Mark(star), 2), (Binding::Mark(ring), 1)]);
}

/// An 8 by 8 field whose left half is inside, its edge midway across, reaching from 0 to 1 across 8 texels: each
/// texel's value its signed distance from the edge, in red, green, and blue alike.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a value from 0 to 1 as a byte")]
fn half_field() -> Vec<[u8; 4]> {
    (0..8_u8)
        .flat_map(|_| {
            (0..8_u8).map(|column| {
                let value = 0.5 + (4.0 - (f32::from(column) + 0.5)) / 8.0;
                let byte = (value * 255.0).round() as u8;
                [byte, byte, byte, u8::MAX]
            })
        })
        .collect()
}

/// The alpha of each pixel of the middle row of a frame 16 pixels square once `marks` are drawn into it, cleared to
/// nothing, from [`half_field`], sampled smoothly, on `device`.
fn drawn_alpha(device: &wgpu::Device, queue: &wgpu::Queue, marks: &[MarkDraw]) -> Vec<u8> {
    let pipeline = mark_pipeline(device);
    let field = texture(device, queue, (8, 8), &half_field());
    let view = field.create_view(&wgpu::TextureViewDescriptor::default());
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let frame = buffer(device, &frame_bytes(16, 16), wgpu::BufferUsages::UNIFORM);
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: frame.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&view) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&sampler) },
        ],
    });
    let mut records = Vec::new();
    for drawn in marks {
        mark(drawn, &mut records);
    }
    let count = u32::try_from(marks.len()).unwrap_or(0);

    let rows = rendered(device, queue, (16, 16), &records, count, |pass| {
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
    });

    rows[8].iter().map(|pixel| pixel[3]).collect()
}

// A field drawn over a frame 16 pixels across, its edge midway, two pixels to a texel. Catches a mark snapped to whole
// pixels, which would leave the edge where it was when its quad moves half a pixel; an edge eased over more or less
// than a pixel, which the span and the texels a pixel covers set; a turn about another point than the pivot, or the
// other way; and a field drawn past its `viewBox`. A machine with no adapter, as CI's, skips it and says so.
#[test]
fn on_a_gpu_a_mark_s_edge_is_a_pixel_wide_where_it_falls_and_it_turns_about_its_pivot() {
    let Some((device, queue, adapter)) = gpu::primary("to draw the mark program on") else {
        return;
    };
    let document = svg("<svg>half</svg>");
    let whole = rect([0.0, 0.0], [1.0, 1.0]);
    let square = rect([0.0, 0.0], [16.0, 16.0]);
    let placed = white(document, square, whole);
    let nudged = white(document, square.translate(Vec2::new(0.5, 0.0)), whole);
    let turned = MarkDraw { angle: PI, ..placed };
    let cut = white(document, square, rect([0.0, 0.0], [0.25, 1.0]));

    let [placed, nudged, turned, cut] =
        [placed, nudged, turned, cut].map(|drawn| drawn_alpha(&device, &queue, &[drawn]));

    // A field's bytes and a sampler's weights are rounded, so a pixel whole within the edge's pixel reads nearly so.
    let full = |alpha: &u8| *alpha >= 240;
    let clear = |alpha: &u8| *alpha <= 15;
    assert!(full(&placed[7]) && clear(&placed[8]), "the edge falls between two pixels: {placed:?}, on {adapter}");
    assert!(placed[..8].iter().all(full), "inside is whole: {placed:?}, on {adapter}");
    assert!(placed[8..].iter().all(clear), "outside is clear: {placed:?}, on {adapter}");
    assert!((100..=155).contains(&nudged[8]), "half a pixel on, the edge halves its pixel: {nudged:?}, on {adapter}");
    assert!(clear(&turned[7]) && turned[8..].iter().all(full), "turned about its middle: {turned:?}, on {adapter}");
    assert!(cut[..4].iter().all(full), "inside its viewBox is drawn: {cut:?}, on {adapter}");
    assert!(cut[4..].iter().all(clear), "past its viewBox nothing is: {cut:?}, on {adapter}");
}
