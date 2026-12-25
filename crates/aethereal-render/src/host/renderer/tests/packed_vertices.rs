//! Real-GPU verification of packed vertex attribute formats (`Snorm16x2`, `Snorm8x4`, `Unorm8x4`, `Unorm16x2`,
//! `Float16x2`, `Float16x4`) unpacked in WGSL vertex shaders (ADR-0021).

use super::lists::{adapter_device, frame_pixels, main_list};
use super::*;
use crate::host::check::mesh;

/// Reads `Float32x3`, `Snorm16x2`, `Snorm8x4`, and `Unorm8x4` and writes their unpacked channels to the colour target.
const UNPACK_NORMALS_AND_BYTES: &str = "
struct PackedOut {
    @builtin(position) at: vec4<f32>,
    @location(0) values: vec4<f32>,
}

@vertex
fn place(
    @location(0) position: vec3<f32>,
    @location(1) oct_normal: vec2<f32>,
    @location(2) signed_pack: vec4<f32>,
    @location(3) colour: vec4<f32>,
) -> PackedOut {
    return PackedOut(vec4(position, 1.0), vec4(oct_normal.x, oct_normal.y, signed_pack.x, colour.g));
}

@fragment
fn shade(in: PackedOut) -> @location(0) vec4<f32> {
    return in.values;
}
";

/// Reads negative `Snorm8x4`, `Unorm16x2`, `Float16x2`, and `Float16x4` and writes their unpacked channels.
const UNPACK_SIGNED_AND_HALVES: &str = "
struct PackedOut {
    @builtin(position) at: vec4<f32>,
    @location(0) values: vec4<f32>,
}

@vertex
fn place(
    @location(0) position: vec3<f32>,
    @location(2) signed_pack: vec4<f32>,
    @location(4) uv: vec2<f32>,
    @location(5) half_pair: vec2<f32>,
    @location(6) half_quad: vec4<f32>,
) -> PackedOut {
    return PackedOut(vec4(position, 1.0), vec4(-signed_pack.y, uv.y, half_pair.y, half_quad.z));
}

@fragment
fn shade(in: PackedOut) -> @location(0) vec4<f32> {
    return in.values;
}
";

/// A 40-byte vertex layout holding `Float32x3` plus every packed vertex format.
fn packed_layout() -> VertexLayout {
    VertexLayout {
        stride: 40,
        attributes: vec![
            Attribute { location: 0, format: VertexFormat::Float32x3, offset: 0 },
            Attribute { location: 1, format: VertexFormat::Snorm16x2, offset: 12 },
            Attribute { location: 2, format: VertexFormat::Snorm8x4, offset: 16 },
            Attribute { location: 3, format: VertexFormat::Unorm8x4, offset: 20 },
            Attribute { location: 4, format: VertexFormat::Unorm16x2, offset: 24 },
            Attribute { location: 5, format: VertexFormat::Float16x2, offset: 28 },
            Attribute { location: 6, format: VertexFormat::Float16x4, offset: 32 },
        ],
    }
}

/// Appends one full-screen quad vertex encoded with known packed attribute values into `bytes`.
fn push_packed_vertex(bytes: &mut Vec<u8>, x: f32, y: f32) {
    // IEEE 754 binary16 bit patterns: 1.0 = 0x3C00, 0.5 = 0x3800, 0.25 = 0x3400.
    let f16_one: u16 = 0x3C00;
    let f16_half: u16 = 0x3800;
    let f16_quarter: u16 = 0x3400;

    for coord in [x, y, 0.5_f32] {
        bytes.extend_from_slice(&coord.to_ne_bytes());
    }
    for component in [i16::MAX, 0_i16] {
        bytes.extend_from_slice(&component.to_ne_bytes());
    }
    for component in [i8::MAX, -i8::MAX, 0_i8, i8::MAX] {
        bytes.extend_from_slice(&component.to_ne_bytes());
    }
    bytes.extend_from_slice(&[64_u8, 192, 128, 255]);
    for component in [u16::MAX, 32_768_u16] {
        bytes.extend_from_slice(&component.to_ne_bytes());
    }
    for component in [f16_one, f16_half] {
        bytes.extend_from_slice(&component.to_ne_bytes());
    }
    for component in [f16_one, f16_half, f16_quarter, f16_one] {
        bytes.extend_from_slice(&component.to_ne_bytes());
    }
}

/// Draws the packed-vertex quad through `wgsl` on `gpu` and returns the middle pixel as `[r, g, b, a]`.
fn draw_packed_quad(gpu: &Gpu, wgsl: &str) -> [u8; 4] {
    let device = gpu.device();
    let limits = device.limits();
    let mut kept = kept(device);
    let layout = packed_layout();

    let mut vertices = Vec::with_capacity(4 * layout.stride as usize);
    for (x, y) in [(-1.0_f32, -1.0_f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
        push_packed_vertex(&mut vertices, x, y);
    }
    let indices: Vec<u8> = [0_u32, 1, 2, 0, 2, 3].iter().flat_map(|index| index.to_ne_bytes()).collect();
    let Ok(counted) = mesh::check(&layout, &vertices, &indices, &limits) else {
        panic!("the packed mesh layout passes mesh::check");
    };
    let mesh_id = kept.ids.next();
    kept.meshes.keep(
        mesh_id,
        MAKER,
        Mesh {
            vertices: upload(gpu, &vertices, wgpu::BufferUsages::VERTEX),
            indices: upload(gpu, &indices, wgpu::BufferUsages::INDEX),
            counted,
            layout: layout.clone(),
        },
    );

    let create = CreateProgram {
        wgsl: blob(),
        vertex: text!("place"),
        fragment: text!("shade"),
        layout,
        instances: PerInstance::None,
        bindings: Vec::new(),
        reads: Vec::new(),
        state: Fixed { blend: Blend::Opaque, depth: Depth::Off, cull: Cull::None, coverage: Coverage::Off },
        shape: Shape::with_depth(ColourFormat::Bgra8),
    };
    let Ok(checked) = program::check(&create, wgsl, &limits) else {
        panic!("the packed vertex shader passes program::check");
    };
    let program_id = kept.ids.next();
    kept.programs.keep(program_id, MAKER, pipeline(gpu, &create, &checked, kept.picker.layout()));

    let join = Join::to::<Main>(Frame::Main(window()), ProgramId { id: program_id }, Vec::new());
    let place = Place { mesh: MeshId { id: mesh_id }, instances: Drawn::Count(1), joins: vec![join] };
    assert_eq!(placement::check(&place, &kept), Ok(()));
    let Ok(made) = kept.placement(device, &place) else {
        panic!("the packed placement is built");
    };
    let placement_id = kept.ids.next();
    kept.placements.keep(placement_id, MAKER, made);
    assert_eq!(kept.listed(main_list(&[PlacementId { id: placement_id }]), MAKER), Ok(()));

    let pixels = frame_pixels(gpu, &mut kept);
    pixels[5]
}

#[test]
fn on_a_gpu_packed_vertex_formats_unpack_to_expected_float_values() {
    // Catches a wrong wgpu::VertexFormat mapping or byte size for packed formats: the GPU would unpack shifted or
    // wrongly scaled floats when drawing a quad whose vertices use Snorm16x2, Snorm8x4, Unorm8x4, Unorm16x2,
    // Float16x2, and Float16x4.
    let Some((device, queue, adapter)) = adapter_device("to verify packed vertex formats on") else {
        return;
    };
    let gpu = Gpu::new(device, queue);

    let first = draw_packed_quad(&gpu, UNPACK_NORMALS_AND_BYTES);
    let second = draw_packed_quad(&gpu, UNPACK_SIGNED_AND_HALVES);

    assert_eq!(first, [255, 0, 255, 192], "Snorm16x2/Snorm8x4/Unorm8x4 unpacked pixel on {adapter}");
    assert_eq!(second[0], 255, "negative Snorm8x4 (-1.0) on {adapter}: {second:?}");
    assert!((127..=128).contains(&second[1]), "Unorm16x2 (0.5) on {adapter}: {second:?}");
    assert!((127..=128).contains(&second[2]), "Float16x2 (0.5) on {adapter}: {second:?}");
    assert!((63..=64).contains(&second[3]), "Float16x4 (0.25) on {adapter}: {second:?}");
}
