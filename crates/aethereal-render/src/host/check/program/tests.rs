//! A program's check: what WebGPU would refuse as the pipeline is made is refused as the program is asked for.

use super::*;
use crate::host::asked::{Asked, blob};
use crate::mesh::Attribute;
use crate::mesh::MeshRefused;
use crate::program::{Cull, Depth, DepthBias, Fixed};
use crate::shape::{ColourFormat, Colours};
use aethereal_data::text;

/// A program that lifts each vertex by a camera and shades it from a texture through a sampler.
const WGSL: &str = "
struct Camera { view: mat4x4<f32> }

@group(0) @binding(0) var<uniform> camera: Camera;
@group(1) @binding(0) var image: texture_2d<f32>;
@group(1) @binding(1) var soft: sampler;

struct Between {
    @builtin(position) at: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn lift(@location(0) position: vec3<f32>, @location(1) uv: vec2<f32>) -> Between {
    return Between(camera.view * vec4(position, 1.0), uv);
}

@fragment
fn shade(between: Between) -> @location(0) vec4<f32> {
    return textureSample(image, soft, between.uv);
}
";

/// The program [`WGSL`] is, with a layout of a position and a texture coordinate, and what it binds.
fn program() -> Asked<CreateProgram> {
    let position = Attribute { location: 0, format: VertexFormat::Float32x3, offset: 0 };
    let uv = Attribute { location: 1, format: VertexFormat::Float32x2, offset: 12 };
    let bindings = vec![
        Binding { group: 0, binding: 0, kind: BindingKind::Uniform { bytes: 64 } },
        Binding { group: 1, binding: 0, kind: BindingKind::Texture },
        Binding { group: 1, binding: 1, kind: BindingKind::Sampler },
    ];
    let create = CreateProgram {
        wgsl: blob(),
        vertex: text!("lift"),
        fragment: text!("shade"),
        layout: VertexLayout { stride: 20, attributes: vec![position, uv] },
        instances: PerInstance::None,
        bindings,
        reads: Vec::new(),
        state: Fixed::uniform(Blend::Opaque, Depth::TestWrite, Cull::Back, Coverage::Off),
        shape: Shape::with_depth(ColourFormat::Bgra8),
    };

    Asked::new(create, WGSL)
}

/// [`program`] with its WGSL's `from` written as `to`.
fn rewritten(from: &str, to: &str) -> Asked<CreateProgram> {
    let mut program = program();
    assert!(program.wgsl.contains(from), "the WGSL holds {from}");
    program.wgsl = program.wgsl.replace(from, to);

    program
}

/// What the check answers `program`, under the limits every WebGPU device has: whether it lets it through, without
/// the WGSL it would make it from.
fn checked(program: &Asked<CreateProgram>) -> Result<(), ProgramRefused> {
    check(program, &program.wgsl, &wgpu::Limits::default()).map(drop)
}

#[test]
fn a_stride_or_inter_stage_location_past_device_limits_is_refused() {
    // Catches a vertex or instance stride above `max_vertex_buffer_array_stride` or an inter-stage `@location(n)` at
    // or above `max_inter_stage_shader_variables` slipping past `program::check` into `create_render_pipeline`.
    let limits = wgpu::Limits::default();
    let too_wide = limits.max_vertex_buffer_array_stride + 4;

    let mut wide_vertex = program();
    wide_vertex.layout.stride = too_wide;
    assert_eq!(checked(&wide_vertex), Err(ProgramRefused::Layout { why: MeshRefused::Stride { stride: too_wide } }));

    let mut wide_instance = program();
    let offset = Attribute { location: 2, format: VertexFormat::Float32x3, offset: 0 };
    wide_instance.instances = PerInstance::Records(VertexLayout { stride: too_wide, attributes: vec![offset] });
    assert_eq!(
        checked(&wide_instance),
        Err(ProgramRefused::InstanceLayout { why: MeshRefused::Stride { stride: too_wide } })
    );

    let high_location = rewritten("@location(0) uv: vec2<f32>,", "@location(16) uv: vec2<f32>,");
    assert_eq!(checked(&high_location), Err(ProgramRefused::Stages { location: 16 }));
}

#[test]
fn wgsl_whose_bytes_are_not_utf8_is_refused_with_how_many_are() {
    // Catches a blob's bytes taken as text unchecked, which would fail the renderer's turn or hand the GPU what it
    // cannot read, and a refusal that does not say where the text stops.
    let mut bytes = WGSL.as_bytes().to_vec();
    bytes.insert(5, 0xff);

    assert_eq!(source(WGSL.as_bytes()), Ok(WGSL));
    assert_eq!(source(&bytes), Err(ProgramRefused::Utf8 { valid: 5 }));
}

#[test]
fn a_program_whose_stages_read_what_is_given_them_is_made() {
    // Catches a check that refuses what WebGPU makes: a struct passed between the stages, a builtin beside the
    // locations, a vertex read with more components than its format gives, a binding listed that the shader leaves
    // unused, and one the shader declares and does not use, left unlisted.
    let mut wider = program();
    wider.layout.attributes[0].format = VertexFormat::Float32x2;
    let mut more = program();
    more.bindings.push(Binding { group: 2, binding: 0, kind: BindingKind::Sampler });
    let spare = rewritten("struct Camera", "@group(3) @binding(0) var spare: sampler;\nstruct Camera");

    assert_eq!([program(), wider, more, spare].map(|program| checked(&program)), [Ok(()), Ok(()), Ok(()), Ok(())]);
}

#[test]
fn wgsl_that_does_not_parse_or_is_not_valid_is_refused_with_why() {
    // Catches WGSL handed to the GPU unchecked: WebGPU would make an invalid pipeline, and wgpu natively stops.
    let unparsed = checked(&rewritten("fn lift", "fn lift("));
    let invalid = checked(&rewritten("return textureSample(image, soft, between.uv);", "return between.uv;"));
    let overridden = checked(&rewritten("struct Camera", "override scale: f32;\nstruct Camera"));

    assert!(matches!(unparsed, Err(ProgramRefused::Parse { message }) if message.contains("lift")));
    assert!(matches!(invalid, Err(ProgramRefused::Invalid { .. })));
    assert_eq!(overridden, Err(ProgramRefused::Overrides));
}

#[test]
fn an_entry_point_that_is_missing_or_of_the_other_stage_is_refused() {
    // Catches an entry point found by its name alone: the fragment stage named as the vertex stage.
    let mut missing = program();
    missing.fragment = text!("paint");
    let mut swapped = program();
    swapped.vertex = text!("shade");

    assert_eq!(checked(&missing), Err(ProgramRefused::Entry { stage: Stage::Fragment, name: text!("paint") }));
    assert_eq!(checked(&swapped), Err(ProgramRefused::Entry { stage: Stage::Vertex, name: text!("shade") }));
}

#[test]
fn a_vertex_stage_that_reads_what_the_layout_does_not_give_is_refused() {
    // Catches an input checked against no attribute, or against an attribute of another kind of number.
    let mut missing = program();
    missing.layout.attributes.pop();
    let mut integer = program();
    integer.layout.attributes[1].format = VertexFormat::Uint32;
    let mut bad_layout = program();
    bad_layout.layout.stride = 18;

    assert_eq!(checked(&missing), Err(ProgramRefused::Input { location: 1 }));
    assert_eq!(checked(&integer), Err(ProgramRefused::InputFormat { location: 1 }));
    assert_eq!(checked(&bad_layout), Err(ProgramRefused::Layout { why: MeshRefused::Stride { stride: 18 } }));
}

#[test]
fn packed_vertex_formats_match_float_inputs_and_refuse_integer_inputs() {
    // Catches a packed format mapped to the wrong WGSL scalar kind: all five packed formats unpack to f32 vectors
    // in WebGPU and must be refused when a vertex stage declares an integer input at that location.
    let packed = [
        (VertexFormat::Snorm16x2, "vec2<f32>", "vec2<u32>"),
        (VertexFormat::Unorm16x2, "vec2<f32>", "vec2<u32>"),
        (VertexFormat::Float16x2, "vec2<f32>", "u32"),
        (VertexFormat::Snorm8x4, "vec4<f32>", "vec4<i32>"),
        (VertexFormat::Float16x4, "vec4<f32>", "vec4<u32>"),
    ];

    for (format, float_ty, int_ty) in packed {
        let mut accepted = rewritten("@location(1) uv: vec2<f32>)", &format!("@location(1) uv: {float_ty})"));
        accepted.wgsl = accepted.wgsl.replace(", uv);", ", uv.xy);");
        accepted.layout.stride = 12 + format.bytes();
        accepted.layout.attributes[1].format = format;

        let mut refused = rewritten("@location(1) uv: vec2<f32>)", &format!("@location(1) uv: {int_ty})"));
        refused.wgsl = refused.wgsl.replace(", uv);", ", vec2<f32>(0.0, 0.0));");
        refused.layout.stride = 12 + format.bytes();
        refused.layout.attributes[1].format = format;

        assert_eq!(checked(&accepted), Ok(()), "packed format {format:?} accepts {float_ty}");
        assert_eq!(
            checked(&refused),
            Err(ProgramRefused::InputFormat { location: 1 }),
            "packed format {format:?} refuses {int_ty}",
        );
    }
}

#[test]
fn a_vertex_stage_reads_per_instance_what_the_instance_layout_gives_at_locations_of_its_own() {
    // Catches inputs checked against the vertex layout alone, which refuses every program drawn per instance, or
    // instance attributes left unchecked, or two layouts read at one location, which WebGPU refuses as the pipeline
    // is made.
    let mut lifted =
        rewritten("@location(1) uv: vec2<f32>)", "@location(1) uv: vec2<f32>, @location(2) offset: vec3<f32>)");
    let offset = Attribute { location: 2, format: VertexFormat::Float32x3, offset: 0 };
    lifted.instances = PerInstance::Records(VertexLayout { stride: 12, attributes: vec![offset] });
    let mut unread = lifted.clone();
    unread.instances = PerInstance::None;
    let mut shared = program();
    let over = Attribute { location: 1, format: VertexFormat::Float32x2, offset: 0 };
    shared.instances = PerInstance::Records(VertexLayout { stride: 8, attributes: vec![over] });
    let mut bad_layout = lifted.clone();
    bad_layout.instances = PerInstance::Records(VertexLayout { stride: 6, attributes: vec![offset] });

    assert_eq!(checked(&lifted), Ok(()));
    assert_eq!(checked(&unread), Err(ProgramRefused::Input { location: 2 }));
    assert_eq!(checked(&shared), Err(ProgramRefused::Shared { location: 1 }));
    assert_eq!(checked(&bad_layout), Err(ProgramRefused::InstanceLayout { why: MeshRefused::Stride { stride: 6 } }));
}

#[test]
fn a_fragment_stage_that_reads_what_the_vertex_stage_does_not_write_is_refused() {
    // Catches stages checked apart: each valid alone, and the pipeline refused for what passes between them.
    let read = |input: &str| {
        let mut split = rewritten("fn shade(between: Between)", &format!("fn shade({input})"));
        split.wgsl = split.wgsl.replace("between.uv);", "uv);");
        checked(&split)
    };

    assert_eq!(read("@location(0) uv: vec2<f32>"), Ok(()));
    assert_eq!(read("@location(0) @interpolate(flat) uv: vec2<f32>"), Err(ProgramRefused::Stages { location: 0 }));
    assert_eq!(read("@location(1) uv: vec2<f32>"), Err(ProgramRefused::Stages { location: 1 }));
}

#[test]
fn a_fragment_stage_that_does_not_write_four_floats_of_colour_is_refused() {
    // Catches a colour of fewer channels than the target has, which WebGPU refuses.
    let three = rewritten(
        "-> @location(0) vec4<f32> {\n    return textureSample(image, soft, between.uv);",
        "-> @location(0) vec3<f32> {\n    return textureSample(image, soft, between.uv).rgb;",
    );

    assert_eq!(checked(&three), Err(ProgramRefused::Output));
}

#[test]
fn a_binding_the_shader_uses_unlisted_or_as_another_kind_is_refused() {
    // Catches a binding found by its place alone, a uniform block smaller than what the shader reads, and a storage
    // buffer, a texture that is not two-dimensional, and a comparing sampler let through as bindings a program makes.
    let mut unlisted = program();
    unlisted.bindings.remove(1);
    let mut small = program();
    small.bindings[0].kind = BindingKind::Uniform { bytes: 32 };
    let mut swapped = program();
    swapped.bindings[2].kind = BindingKind::Texture;
    let mut storage = rewritten("var<uniform> camera", "var<storage> camera");
    storage.bindings[0].kind = BindingKind::Uniform { bytes: 64 };
    let mut deep = rewritten("var image: texture_2d<f32>", "var image: texture_3d<f32>");
    deep.wgsl = deep.wgsl.replace("between.uv);", "vec3(between.uv, 0.0));");
    let mut comparing = rewritten(
        "@group(1) @binding(0) var image: texture_2d<f32>;\n@group(1) @binding(1) var soft: sampler;",
        "@group(1) @binding(1) var soft: sampler_comparison;\n@group(1) @binding(0) var image: texture_depth_2d;",
    );
    comparing.wgsl = comparing
        .wgsl
        .replace("textureSample(image, soft, between.uv)", "vec4(textureSampleCompare(image, soft, between.uv, 0.5))");

    assert_eq!(checked(&unlisted), Err(ProgramRefused::Unbound { group: 1, binding: 0 }));
    assert_eq!(checked(&small), Err(ProgramRefused::Mismatch { group: 0, binding: 0 }));
    assert_eq!(checked(&swapped), Err(ProgramRefused::Mismatch { group: 1, binding: 1 }));
    assert_eq!(checked(&storage), Err(ProgramRefused::Mismatch { group: 0, binding: 0 }));
    assert_eq!(checked(&deep), Err(ProgramRefused::Mismatch { group: 1, binding: 0 }));
    assert_eq!(checked(&comparing), Err(ProgramRefused::Mismatch { group: 1, binding: 1 }));
}

#[test]
fn bindings_the_gpu_would_not_bind_are_refused() {
    // Catches a layout WebGPU refuses: two bindings at one place, a group past the last, or the last, which the
    // picking step binds, a uniform block of no bytes or past what the GPU binds, and more textures than a stage
    // binds.
    let mut repeated = program();
    repeated.bindings.push(Binding { group: 1, binding: 1, kind: BindingKind::Sampler });
    let mut past = program();
    past.bindings.push(Binding { group: 4, binding: 0, kind: BindingKind::Sampler });
    let mut picking = program();
    picking.bindings.push(Binding { group: 3, binding: 0, kind: BindingKind::Sampler });
    let mut empty = program();
    empty.bindings[0].kind = BindingKind::Uniform { bytes: 0 };
    let mut large = program();
    large.bindings[0].kind = BindingKind::Uniform { bytes: 65_537 };
    let mut many = program();
    many.bindings.extend((2..=17).map(|binding| Binding { group: 1, binding, kind: BindingKind::Texture }));

    assert_eq!(checked(&repeated), Err(ProgramRefused::Repeated { group: 1, binding: 1 }));
    assert_eq!(checked(&past), Err(ProgramRefused::Group { group: 4 }));
    assert_eq!(
        checked(&picking),
        Err(ProgramRefused::Group { group: 3 }),
        "the GPU's last group is the picking step's"
    );
    assert_eq!(checked(&empty), Err(ProgramRefused::Size { group: 0, binding: 0 }));
    assert_eq!(checked(&large), Err(ProgramRefused::Size { group: 0, binding: 0 }));
    assert_eq!(checked(&many), Err(ProgramRefused::Many { kind: BindingKind::Texture }));
}

/// A program that places each vertex at a splat it reads from storage, in its vertex stage, by its instance, and
/// shades it the splat's colour, read again in its fragment stage.
const SPLATS: &str = "
struct Splat { at: vec4<f32>, colour: vec4<f32> }
struct Field { count: u32, splats: array<Splat> }

@group(0) @binding(0) var<storage, read> field: Field;

struct Between {
    @builtin(position) at: vec4<f32>,
    @location(0) @interpolate(flat) splat: u32,
}

@vertex
fn lift(@location(0) position: vec3<f32>, @builtin(instance_index) splat: u32) -> Between {
    return Between(vec4(position, 1.0) + field.splats[splat].at, splat);
}

@fragment
fn shade(between: Between) -> @location(0) vec4<f32> {
    return field.splats[between.splat].colour * f32(field.count);
}
";

/// The program [`SPLATS`] is, binding storage of `bytes`.
fn splats(bytes: u32) -> Asked<CreateProgram> {
    let mut program = program();
    program.wgsl = String::from(SPLATS);
    program.layout.attributes.pop();
    program.bindings =
        vec![Binding { group: 0, binding: 0, kind: BindingKind::Storage { bytes, access: Access::Read } }];

    program
}

#[test]
fn storage_both_stages_only_read_is_bound_at_least_its_fixed_part_and_one_element() {
    // Catches storage refused as every storage buffer was, a runtime-sized array counted as nothing, which lets a
    // binding too small for one splat through, and the least size counted past one element, which refuses storage
    // WebGPU binds. The field's count, padded to the splats' alignment, is 16 bytes, and a splat 32.
    assert_eq!(checked(&splats(48)), Ok(()));
    assert_eq!(checked(&splats(1 << 20)), Ok(()));
    assert_eq!(checked(&splats(44)), Err(ProgramRefused::Mismatch { group: 0, binding: 0 }));
}

#[test]
fn storage_the_shader_writes_or_binds_as_another_kind_is_refused() {
    // Catches storage let through whatever the shader does with it: WebGPU binds a buffer a stage writes only as
    // writable storage, which a program does not bind, and storage and uniforms are bound apart.
    let mut written = splats(48);
    written.wgsl = written.wgsl.replace("var<storage, read>", "var<storage, read_write>").replace(
        "return field.splats[between.splat].colour",
        "field.count = 1u;\n    return field.splats[between.splat].colour",
    );
    let mut as_uniform = splats(48);
    as_uniform.bindings[0].kind = BindingKind::Uniform { bytes: 48 };
    let mut as_storage = program();
    as_storage.bindings[0].kind = BindingKind::Storage { bytes: 64, access: Access::Read };

    assert_eq!(checked(&written), Err(ProgramRefused::Mismatch { group: 0, binding: 0 }));
    assert_eq!(checked(&as_uniform), Err(ProgramRefused::Mismatch { group: 0, binding: 0 }));
    assert_eq!(checked(&as_storage), Err(ProgramRefused::Mismatch { group: 0, binding: 0 }));
}

#[test]
fn a_draw_program_listing_storage_to_write_is_refused_whatever_its_shader_declares() {
    // Catches a draw program let write storage, which WebGPU never binds for writing in a vertex stage, whether its
    // shader declares it written or only read (ADR-0026).
    let mut listed = splats(48);
    listed.bindings[0].kind = BindingKind::Storage { bytes: 48, access: Access::Write };
    let mut declared = listed.clone();
    declared.wgsl = declared.wgsl.replace("var<storage, read>", "var<storage, read_write>");

    assert_eq!(checked(&listed), Err(ProgramRefused::Writes { group: 0, binding: 0 }));
    assert_eq!(checked(&declared), Err(ProgramRefused::Writes { group: 0, binding: 0 }));
}

#[test]
fn storage_the_gpu_would_not_bind_is_refused() {
    // Catches storage sized against the uniform limit, or not at all, and storage buffers counted with uniforms or
    // not counted: WebGPU refuses the layout as the pipeline is made.
    let limits = wgpu::Limits::default();
    let most = u32::try_from(limits.max_storage_buffer_binding_size).expect("the default limit is under 4 GiB");
    let mut many = splats(48);
    let more = (1..=8).map(|binding| Binding {
        group: 1,
        binding,
        kind: BindingKind::Storage { bytes: 4, access: Access::Read },
    });
    many.bindings.extend(more);
    let mut uniforms_beside = splats(48);
    let uniforms = (1..=8).map(|binding| Binding { group: 1, binding, kind: BindingKind::Uniform { bytes: 4 } });
    uniforms_beside.bindings.extend(uniforms);

    assert_eq!(checked(&splats(0)), Err(ProgramRefused::Size { group: 0, binding: 0 }));
    assert_eq!(checked(&splats(most)), Ok(()));
    assert_eq!(checked(&splats(most + 4)), Err(ProgramRefused::Size { group: 0, binding: 0 }));
    assert_eq!(
        checked(&many),
        Err(ProgramRefused::Many { kind: BindingKind::Storage { bytes: 0, access: Access::Read } })
    );
    assert_eq!(checked(&uniforms_beside), Ok(()));
}

#[test]
fn a_program_into_whole_numbers_writes_them_and_blends_nothing() {
    // Catches a target of whole numbers drawn as colour, or blended into: WebGPU refuses each as the pipeline is made.
    let whole = Shape::with_depth(ColourFormat::R32Uint);
    let mut ids = rewritten(
        "-> @location(0) vec4<f32> {\n    return textureSample(image, soft, between.uv);",
        "-> @location(0) u32 {\n    return u32(textureSample(image, soft, between.uv).x * 255.0);",
    );
    ids.shape = whole;
    let mut floats = program();
    floats.shape = whole;
    let mut blended = ids.clone();
    blended.state.targets = TargetStates::uniform(Blend::Alpha);

    assert_eq!(checked(&ids), Ok(()));
    assert_eq!(checked(&floats), Err(ProgramRefused::Output));
    assert_eq!(checked(&blended), Err(ProgramRefused::Blend));
}

#[test]
fn a_program_testing_depth_in_a_shape_that_holds_none_is_refused() {
    // Catches a pipeline made with depth for a pass without it, which WebGPU refuses as the pass draws it.
    let mut depthless = program();
    depthless.shape = Shape::flat(ColourFormat::Bgra8);
    let mut untested = depthless.clone();
    untested.state.depth = Depth::Off;

    assert_eq!(checked(&depthless), Err(ProgramRefused::Depthless));
    assert_eq!(checked(&untested), Ok(()));
}

/// A program that draws a rim over what a floor drew: it reads the floor's depth at group 0 and drops each fragment the
/// floor is in front of, and binds its tint in group 1.
const RIM: &str = "
@group(0) @binding(0) var floor: texture_depth_2d;
@group(1) @binding(0) var<uniform> tint: vec4<f32>;

@vertex
fn place(@location(0) corner: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4(corner, 0.5, 1.0);
}

@fragment
fn shade(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    if (textureLoad(floor, vec2<i32>(at.xy), 0) < at.z) {
        discard;
    }
    return tint;
}
";

/// The program [`RIM`] is, reading a depth, drawn into four samples of floats with a depth of its own, its alpha its
/// coverage.
fn rim() -> Asked<CreateProgram> {
    let corner = Attribute { location: 0, format: VertexFormat::Float32x2, offset: 0 };
    let create = CreateProgram {
        wgsl: blob(),
        vertex: text!("place"),
        fragment: text!("shade"),
        layout: VertexLayout { stride: 8, attributes: vec![corner] },
        instances: PerInstance::None,
        bindings: vec![Binding { group: 1, binding: 0, kind: BindingKind::Uniform { bytes: 16 } }],
        reads: vec![Read::Depth],
        state: Fixed::uniform(Blend::Opaque, Depth::TestWrite, Cull::None, Coverage::Alpha),
        shape: Shape::with_depth(ColourFormat::Rgba16Float).with_samples(Samples::Four),
    };

    Asked::new(create, RIM)
}

#[test]
fn a_program_reading_targets_binds_them_in_group_0_and_lists_nothing_there() {
    // Catches a program's reads checked as its listed bindings are, or not at all: a group 0 listed beside what it
    // reads, which would bind two layouts at one group; a read of another kind than the shader declares, or none, which
    // WebGPU refuses as the pipeline is made; and a read used by the vertex stage, which the group the pass binds is not
    // seen by.
    let mut listed = rim();
    listed.bindings.push(Binding { group: 0, binding: 5, kind: BindingKind::Sampler });
    let mut floats = rim();
    floats.reads = vec![Read::Float];
    let mut unread = rim();
    unread.reads = Vec::new();
    let mut vertex = rim();
    vertex.wgsl = vertex.wgsl.replace("vec4(corner, 0.5, 1.0)", "vec4(corner, f32(textureDimensions(floor).x), 1.0)");

    assert_eq!(checked(&rim()), Ok(()));
    assert_eq!(checked(&listed), Err(ProgramRefused::Reserved { binding: 5 }));
    assert_eq!(checked(&floats), Err(ProgramRefused::Mismatch { group: 0, binding: 0 }));
    assert_eq!(checked(&unread), Err(ProgramRefused::Unbound { group: 0, binding: 0 }));
    assert_eq!(checked(&vertex), Err(ProgramRefused::Unbound { group: 0, binding: 0 }));
}

#[test]
fn a_program_turning_its_alpha_into_coverage_on_one_sample_is_refused() {
    // Catches alpha to coverage asked of a pipeline of one sample, which WebGPU refuses as it is made.
    let mut single = rim();
    single.shape.samples = Samples::One;
    let mut uncovered = single.clone();
    uncovered.state.coverage = Coverage::Off;

    assert_eq!(checked(&single), Err(ProgramRefused::Coverage));
    assert_eq!(checked(&uncovered), Ok(()));
}

#[test]
fn a_draw_program_checks_3d_sampled_textures_and_refuses_storage_3d_textures() {
    // Catches a 2D `Texture` binding accepted for WGSL `texture_3d<f32>`, a 3D `Texture3d` binding accepted for
    // `texture_2d<f32>`, or a `StorageTexture3d` binding allowed on a fragment draw program.
    const VOLUME_DRAW: &str = "
@group(0) @binding(0) var vol: texture_3d<f32>;
@group(0) @binding(1) var samp: sampler;

@vertex
fn place(@location(0) pos: vec3<f32>) -> @builtin(position) vec4<f32> {
    return vec4(pos, 1.0);
}

@fragment
fn shade() -> @location(0) vec4<f32> {
    return textureSampleLevel(vol, samp, vec3(0.5, 0.5, 0.5), 0.0);
}
";
    let mut valid = program();
    valid.wgsl = VOLUME_DRAW.into();
    valid.vertex = text!("place");
    valid.layout = VertexLayout {
        stride: 12,
        attributes: vec![Attribute { location: 0, format: VertexFormat::Float32x3, offset: 0 }],
    };
    valid.bindings = vec![
        Binding { group: 0, binding: 0, kind: BindingKind::Texture3d },
        Binding { group: 0, binding: 1, kind: BindingKind::Sampler },
    ];
    let mut two_d_for_three_d = valid.clone();
    two_d_for_three_d.bindings[0].kind = BindingKind::Texture;
    let mut storage_on_draw = valid.clone();
    storage_on_draw.bindings[0].kind = BindingKind::StorageTexture3d { format: StorageTexture3dFormat::Rgba16Float };

    assert_eq!(checked(&valid), Ok(()));
    assert_eq!(checked(&two_d_for_three_d), Err(ProgramRefused::Mismatch { group: 0, binding: 0 }));
    assert_eq!(checked(&storage_on_draw), Err(ProgramRefused::Writes { group: 0, binding: 0 }));
}

#[test]
fn comparison_sampler_matches_wgsl_sampler_comparison_and_refuses_mismatches() {
    // Catches binding `BindingKind::Sampler` where WGSL declares `sampler_comparison`, or
    // `BindingKind::ComparisonSampler` where WGSL declares `sampler`, and ensures comparison samplers count toward the
    // stage's sampler limit.
    let shadow_wgsl = "
@group(0) @binding(0) var shadow_map: texture_depth_2d;
@group(1) @binding(0) var shadow_sampler: sampler_comparison;

@vertex
fn place(@location(0) corner: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4(corner, 0.0, 1.0);
}

@fragment
fn shade(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let lit = textureSampleCompare(shadow_map, shadow_sampler, at.xy * 0.01, 0.5);
    return vec4(lit, lit, lit, 1.0);
}
";
    let corner = Attribute { location: 0, format: VertexFormat::Float32x2, offset: 0 };
    let valid = Asked::new(
        CreateProgram {
            wgsl: blob(),
            vertex: text!("place"),
            fragment: text!("shade"),
            layout: VertexLayout { stride: 8, attributes: vec![corner] },
            instances: PerInstance::None,
            bindings: vec![Binding { group: 1, binding: 0, kind: BindingKind::ComparisonSampler }],
            reads: vec![Read::Depth],
            state: Fixed::uniform(Blend::Opaque, Depth::Off, Cull::None, Coverage::Off),
            shape: Shape::flat(ColourFormat::Rgba8),
        },
        shadow_wgsl,
    );
    let mut regular_binding = valid.clone();
    regular_binding.bindings[0].kind = BindingKind::Sampler;

    let mut comparison_for_regular_wgsl = valid.clone();
    comparison_for_regular_wgsl.wgsl = "
@group(0) @binding(0) var colour_map: texture_2d<f32>;
@group(1) @binding(0) var linear_sampler: sampler;

@vertex
fn place(@location(0) corner: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4(corner, 0.0, 1.0);
}

@fragment
fn shade(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    return textureSample(colour_map, linear_sampler, at.xy * 0.01);
}
"
    .to_owned();
    comparison_for_regular_wgsl.reads = vec![Read::Float];

    assert_eq!(checked(&valid), Ok(()));
    assert_eq!(checked(&regular_binding), Err(ProgramRefused::Mismatch { group: 1, binding: 0 }));
    assert_eq!(checked(&comparison_for_regular_wgsl), Err(ProgramRefused::Mismatch { group: 1, binding: 0 }));
}

#[test]
fn depth_only_programs_accept_vertex_only_and_alpha_discard_and_refuse_colour_outputs_or_depthless() {
    // Catches depth-only pipelines missing a depth target, accepting fragment `@location(0)` colour outputs against
    // zero colour attachments, injecting picking into depth-only shaders, or refusing valid vertex-only and
    // alpha-discard depth-only shadow casters.
    let vertex_only_wgsl = "
@vertex
fn vs_shadow(@location(0) pos: vec3<f32>) -> @builtin(position) vec4<f32> {
    return vec4(pos, 1.0);
}
";
    let alpha_discard_wgsl = "
struct Out {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_shadow(@location(0) pos: vec3<f32>) -> Out {
    return Out(vec4(pos, 1.0), pos.xy * 0.5 + vec2(0.5));
}

@fragment
fn fs_discard(input: Out) {
    if (input.uv.y > 0.5) {
        discard;
    }
}
";
    let writes_colour_wgsl = "
@vertex
fn vs_shadow(@location(0) pos: vec3<f32>) -> @builtin(position) vec4<f32> {
    return vec4(pos, 1.0);
}

@fragment
fn fs_colour() -> @location(0) vec4<f32> {
    return vec4(1.0);
}
";
    let pos = Attribute { location: 0, format: VertexFormat::Float32x3, offset: 0 };
    let base = CreateProgram {
        wgsl: blob(),
        vertex: text!("vs_shadow"),
        fragment: text!(""),
        layout: VertexLayout { stride: 12, attributes: vec![pos] },
        instances: PerInstance::None,
        bindings: Vec::new(),
        reads: Vec::new(),
        state: Fixed::uniform(Blend::Opaque, Depth::TestWriteBiased(DepthBias::SHADOW), Cull::Back, Coverage::Off),
        shape: Shape::depth_only(DepthFormat::Depth16Unorm),
    };

    let device_limits = wgpu::Limits::default();
    let vertex_only_out = check(&base, vertex_only_wgsl, &device_limits);
    let Ok(emitted_vertex_only) = vertex_only_out else {
        panic!("vertex-only depth pass should validate: {vertex_only_out:?}");
    };
    assert!(!emitted_vertex_only.contains("aethereal_pick"));

    let mut discard = base.clone();
    discard.fragment = text!("fs_discard");
    discard.shape = Shape::depth_only(DepthFormat::Depth32Float);
    let discard_out = check(&discard, alpha_discard_wgsl, &device_limits);
    let Ok(emitted_discard) = discard_out else {
        panic!("alpha-discard depth pass should validate: {discard_out:?}");
    };
    assert!(!emitted_discard.contains("aethereal_pick"));

    let mut writes_colour = base.clone();
    writes_colour.fragment = text!("fs_colour");
    assert_eq!(check(&writes_colour, writes_colour_wgsl, &device_limits), Err(ProgramRefused::Output));

    let mut no_depth = base.clone();
    no_depth.shape = Shape::depth_only(DepthFormat::None);
    no_depth.state.depth = Depth::Off;
    assert_eq!(check(&no_depth, vertex_only_wgsl, &device_limits), Err(ProgramRefused::Depthless));

    let mut blended = base.clone();
    blended.state.targets = TargetStates::Uniform(TargetState::ALPHA);
    assert_eq!(check(&blended, vertex_only_wgsl, &device_limits), Err(ProgramRefused::Blend));

    let mut biased_on_flat = base;
    biased_on_flat.fragment = text!("fs_colour");
    biased_on_flat.shape = Shape::flat(ColourFormat::Bgra8);
    assert_eq!(check(&biased_on_flat, writes_colour_wgsl, &device_limits), Err(ProgramRefused::Depthless));
}

/// A 3-target MRT fragment shader outputting float, normalised byte, and uint targets.
const MRT_WGSL: &str = "
struct Out {
    @location(0) a: vec4<f32>,
    @location(1) b: vec4<f32>,
    @location(2) c: u32,
}

@vertex
fn place(@location(0) corner: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4(corner, 0.5, 1.0);
}

@fragment
fn shade() -> Out {
    return Out(vec4(1.0), vec4(0.5), 7u);
}
";

fn mrt_program(wgsl: &str, shape: Shape, state: Fixed) -> Asked<CreateProgram> {
    let corner = Attribute { location: 0, format: VertexFormat::Float32x2, offset: 0 };
    let create = CreateProgram {
        wgsl: blob(),
        vertex: text!("place"),
        fragment: text!("shade"),
        layout: VertexLayout { stride: 8, attributes: vec![corner] },
        instances: PerInstance::None,
        bindings: Vec::new(),
        reads: Vec::new(),
        state,
        shape,
    };

    Asked::new(create, wgsl)
}

#[test]
fn mrt_fragment_outputs_must_match_shape_count_and_format_and_refuse_blending_on_uint() {
    // Catches fragment output count mismatches (too few or too many locations), float/uint format mismatches on
    // secondary MRT targets, blending enabled on a whole-number MRT slot, and per-target state count mismatches.
    let gbuf = Shape::mrt(
        Colours::Three([ColourFormat::Rgba16Float, ColourFormat::Rgba8, ColourFormat::R32Uint]),
        DepthFormat::Depth32Float,
    );
    let opaque = Fixed::uniform(Blend::Opaque, Depth::TestWrite, Cull::None, Coverage::Off);
    assert_eq!(checked(&mrt_program(MRT_WGSL, gbuf, opaque)), Ok(()));

    // Too many fragment outputs for a 2-target shape.
    let two = Shape::mrt(Colours::Two([ColourFormat::Rgba16Float, ColourFormat::Rgba8]), DepthFormat::Depth32Float);
    assert_eq!(checked(&mrt_program(MRT_WGSL, two, opaque)), Err(ProgramRefused::Output));

    // Too few fragment outputs for a 3-target shape.
    let one_out = "
@vertex
fn place(@location(0) corner: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4(corner, 0.5, 1.0);
}

@fragment
fn shade() -> @location(0) vec4<f32> {
    return vec4(1.0);
}
";
    assert_eq!(checked(&mrt_program(one_out, gbuf, opaque)), Err(ProgramRefused::Output));

    // Type mismatch on @location(2): float target given u32 output.
    let all_float = Shape::mrt(
        Colours::Three([ColourFormat::Rgba16Float, ColourFormat::Rgba8, ColourFormat::Rgba8]),
        DepthFormat::Depth32Float,
    );
    assert_eq!(checked(&mrt_program(MRT_WGSL, all_float, opaque)), Err(ProgramRefused::Output));

    // Blending on R32Uint target (uniform and per-target) is refused; blending only float targets is allowed.
    let uniform_add = Fixed::uniform(Blend::Additive, Depth::TestWrite, Cull::None, Coverage::Off);
    assert_eq!(checked(&mrt_program(MRT_WGSL, gbuf, uniform_add)), Err(ProgramRefused::Blend));

    let bad_per_target = Fixed {
        targets: TargetStates::Three([TargetState::ADDITIVE, TargetState::REVEAL, TargetState::ALPHA]),
        depth: Depth::TestWrite,
        cull: Cull::None,
        coverage: Coverage::Off,
    };
    assert_eq!(checked(&mrt_program(MRT_WGSL, gbuf, bad_per_target)), Err(ProgramRefused::Blend));

    let ok_per_target = Fixed {
        targets: TargetStates::Three([TargetState::ADDITIVE, TargetState::REVEAL, TargetState::OPAQUE]),
        depth: Depth::TestWrite,
        cull: Cull::None,
        coverage: Coverage::Off,
    };
    assert_eq!(checked(&mrt_program(MRT_WGSL, gbuf, ok_per_target)), Ok(()));

    // Per-target states count mismatch with shape.
    let wrong_states = Fixed {
        targets: TargetStates::Two([TargetState::ADDITIVE, TargetState::REVEAL]),
        depth: Depth::TestWrite,
        cull: Cull::None,
        coverage: Coverage::Off,
    };
    assert_eq!(checked(&mrt_program(MRT_WGSL, gbuf, wrong_states)), Err(ProgramRefused::TargetStates));
}

#[test]
fn mrt_targets_past_device_limits_are_refused_and_depth_prepass_accepts_empty_fragment_output() {
    // Catches MRT shapes exceeding max_color_attachments or max_color_attachment_bytes_per_sample, depth-equal
    // testing on depthless shapes, and depth-only pre-passes (ColourWriteMask::None) rejecting empty fragment outputs.
    let gbuf = Shape::mrt(
        Colours::Three([ColourFormat::Rgba16Float, ColourFormat::Rgba8, ColourFormat::Rgba8]),
        DepthFormat::Depth32Float,
    );
    let opaque = Fixed::uniform(Blend::Opaque, Depth::EQUAL, Cull::None, Coverage::Off);
    let empty_frag = "
@vertex
fn place(@location(0) corner: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4(corner, 0.5, 1.0);
}

@fragment
fn shade() {}
";

    let prepass = mrt_program(empty_frag, gbuf, Fixed::depth_prepass(Cull::Back));
    assert_eq!(checked(&prepass), Ok(()));

    // Depth::EQUAL on a depthless shape is refused.
    let flat_mrt = Shape::mrt(Colours::Two([ColourFormat::Rgba16Float, ColourFormat::Rgba8]), DepthFormat::None);
    assert_eq!(checked(&mrt_program(empty_frag, flat_mrt, opaque)), Err(ProgramRefused::Depthless));

    // Adapter limit max_color_attachments = 2 refuses a 3-target shape.
    let low_count = wgpu::Limits { max_color_attachments: 2, ..wgpu::Limits::default() };
    assert_eq!(check(&prepass, &prepass.wgsl, &low_count), Err(ProgramRefused::Targets));

    // Adapter limit max_color_attachment_bytes_per_sample = 12 refuses [Rgba16Float (8), Rgba8 (4), Rgba8 (4)] = 16.
    let low_bytes = wgpu::Limits { max_color_attachment_bytes_per_sample: 12, ..wgpu::Limits::default() };
    assert_eq!(check(&prepass, &prepass.wgsl, &low_bytes), Err(ProgramRefused::Targets));
}

#[test]
fn depth_texture_binding_matches_only_texture_depth_2d_and_counts_toward_sampled_limit() {
    // Catches `BindingKind::DepthTexture` accepting a colour `texture_2d<f32>`, `BindingKind::Texture` accepting a
    // `texture_depth_2d`, or depth texture bindings bypassing the per-stage sampled-texture limit.
    let depth_wgsl = "
@group(0) @binding(0) var shadow: texture_depth_2d;

@vertex
fn place(@location(0) corner: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4(corner, 0.0, 1.0);
}

@fragment
fn shade(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let d = textureLoad(shadow, vec2<i32>(pos.xy), 0);
    return vec4(d, d, d, 1.0);
}
";
    let colour_wgsl = "
@group(0) @binding(0) var albedo: texture_2d<f32>;

@vertex
fn place(@location(0) corner: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4(corner, 0.0, 1.0);
}

@fragment
fn shade(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(albedo, vec2<i32>(pos.xy), 0);
}
";
    let with_kind = |wgsl: &str, kind: BindingKind| {
        let create = CreateProgram {
            wgsl: blob(),
            vertex: text!("place"),
            fragment: text!("shade"),
            layout: VertexLayout {
                stride: 8,
                attributes: vec![Attribute { location: 0, format: VertexFormat::Float32x2, offset: 0 }],
            },
            instances: PerInstance::None,
            bindings: vec![Binding { group: 0, binding: 0, kind }],
            reads: Vec::new(),
            state: Fixed::uniform(Blend::Opaque, Depth::Off, Cull::None, Coverage::Off),
            shape: Shape::flat(ColourFormat::Rgba8),
        };

        Asked::new(create, wgsl)
    };

    let depth_ok = with_kind(depth_wgsl, BindingKind::DepthTexture);
    assert_eq!(checked(&depth_ok), Ok(()));
    assert_eq!(
        checked(&with_kind(depth_wgsl, BindingKind::Texture)),
        Err(ProgramRefused::Mismatch { group: 0, binding: 0 })
    );
    assert_eq!(
        checked(&with_kind(colour_wgsl, BindingKind::DepthTexture)),
        Err(ProgramRefused::Mismatch { group: 0, binding: 0 })
    );

    let tight = wgpu::Limits { max_sampled_textures_per_shader_stage: 0, ..wgpu::Limits::default() };
    assert_eq!(check(&depth_ok, &depth_ok.wgsl, &tight), Err(ProgramRefused::Many { kind: BindingKind::Texture }));
}
