//! A compute program's check: what WebGPU would refuse as the pipeline is made is refused as the compute program is
//! asked for, and its workgroup size is read from its shader.

use super::*;
use crate::effect::Read;
use crate::host::asked::{Asked, blob};
use crate::program::Binding;
use crate::program::StorageTexture3dFormat;
use crate::program::{Access, BindingKind};
use aethereal_data::text;

/// A compute program that moves each particle of a field by its speed and a pull it reads, over a step of time, its
/// speed gathered in workgroup memory on the way.
const WGSL: &str = "
struct Particle { at: vec4<f32>, speed: vec4<f32> }
struct Field { count: u32, particles: array<Particle> }
struct Clock { seconds: f32 }

@group(0) @binding(0) var<uniform> clock: Clock;
@group(0) @binding(1) var<storage, read_write> field: Field;
@group(0) @binding(2) var<storage, read> pull: array<vec4<f32>>;

var<workgroup> speeds: array<vec4<f32>, 64>;

@compute @workgroup_size(64)
fn simulate(@builtin(global_invocation_id) at: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    if at.x >= arrayLength(&field.particles) {
        return;
    }
    speeds[local] = field.particles[at.x].speed + pull[0];
    field.particles[at.x].at += speeds[local] * clock.seconds;
}
";

/// The compute program [`WGSL`] is, with what it binds. The field's count, padded to the particles' alignment, is 16
/// bytes, and a particle 32.
fn compute() -> Asked<CreateCompute> {
    let bindings = vec![
        Binding { group: 0, binding: 0, kind: BindingKind::Uniform { bytes: 4 } },
        Binding { group: 0, binding: 1, kind: BindingKind::Storage { bytes: 48, access: Access::Write } },
        Binding { group: 0, binding: 2, kind: BindingKind::Storage { bytes: 16, access: Access::Read } },
    ];

    Asked::new(CreateCompute { wgsl: blob(), entry: text!("simulate"), bindings, reads: Vec::new() }, WGSL)
}

/// [`compute`] with its WGSL's `from` written as `to`.
fn rewritten(from: &str, to: &str) -> Asked<CreateCompute> {
    let mut compute = compute();
    assert!(compute.wgsl.contains(from), "the WGSL holds {from}");
    compute.wgsl = compute.wgsl.replace(from, to);

    compute
}

/// What the check answers `compute`, under the limits every WebGPU device has.
fn checked(compute: &Asked<CreateCompute>) -> Result<[u32; 3], ProgramRefused> {
    check(compute, &compute.wgsl, &wgpu::Limits::default()).map(|checked| checked.workgroup)
}

#[test]
fn a_compute_stage_is_made_with_the_workgroup_size_its_shader_declares() {
    // Catches a workgroup size taken as given rather than read, or read before its constants are worked out, which a
    // dispatch would count its workgroups by.
    let mut constant = rewritten("@workgroup_size(64)", "@workgroup_size(SIDE, SIDE)");
    constant.wgsl = format!("const SIDE = 8u;\n{}", constant.wgsl);

    assert_eq!(checked(&compute()), Ok([64, 1, 1]));
    assert_eq!(checked(&constant), Ok([8, 8, 1]));
}

#[test]
fn each_storage_ending_in_an_array_is_read_with_its_fixed_part_and_stride() {
    // Catches the elements of storage counted from its listed bytes or from the array's element size rather than its
    // stride, or the fixed part before the array left out: a dispatch of one invocation for each element would run
    // too few or too many. The field's count is padded to the particles' alignment of 16; the pull is all array.
    let Ok(checked) = check(&compute(), WGSL, &wgpu::Limits::default()) else {
        panic!("the compute program is made");
    };

    assert_eq!(
        checked.arrays,
        [Array { group: 0, binding: 1, fixed: 16, stride: 32 }, Array { group: 0, binding: 2, fixed: 0, stride: 16 }]
    );
    assert_eq!(checked.arrays[0].elements(16 + 32 * 100 + 8), 100);
}

#[test]
fn a_workgroup_size_a_pipeline_overrides_is_refused() {
    // Catches a size read from an override's default, which the pipeline could run at another.
    let mut overridden = rewritten("@workgroup_size(64)", "@workgroup_size(side)");
    overridden.wgsl = format!("override side: u32 = 64u;\n{}", overridden.wgsl);

    assert_eq!(checked(&overridden), Err(ProgramRefused::Overrides));
}

#[test]
fn an_entry_point_that_is_missing_or_not_a_compute_stage_is_refused() {
    // Catches an entry point found by its name alone: a fragment stage made into a compute pipeline.
    let mut missing = compute();
    missing.entry = text!("settle");
    let mut fragment = rewritten(
        "var<workgroup>",
        "@fragment\nfn shade() -> @location(0) vec4<f32> {\n    return vec4(1.0);\n}\n\nvar<workgroup>",
    );
    fragment.entry = text!("shade");

    assert_eq!(checked(&missing), Err(ProgramRefused::Entry { stage: Stage::Compute, name: text!("settle") }));
    assert_eq!(checked(&fragment), Err(ProgramRefused::Entry { stage: Stage::Compute, name: text!("shade") }));
}

#[test]
fn storage_listed_with_another_access_than_its_shader_declares_is_refused() {
    // Catches access taken from the listing alone: storage the shader writes bound read-only, or storage it only
    // reads bound to write, each a layout WebGPU refuses as the pipeline is made. A binding the shader uses that is
    // not listed is refused as a program's is.
    let mut written_as_read = compute();
    written_as_read.bindings[1].kind = BindingKind::Storage { bytes: 48, access: Access::Read };
    let mut read_as_written = compute();
    read_as_written.bindings[2].kind = BindingKind::Storage { bytes: 16, access: Access::Write };
    let mut unlisted = compute();
    unlisted.bindings.remove(0);

    assert_eq!(checked(&written_as_read), Err(ProgramRefused::Mismatch { group: 0, binding: 1 }));
    assert_eq!(checked(&read_as_written), Err(ProgramRefused::Mismatch { group: 0, binding: 2 }));
    assert_eq!(checked(&unlisted), Err(ProgramRefused::Unbound { group: 0, binding: 0 }));
}

#[test]
fn a_workgroup_larger_than_the_gpu_runs_is_refused() {
    // Catches a workgroup checked against one limit of the four: along each dimension, then in all. WebGPU's least
    // device runs 256 along x and y, 64 along z, and 256 in all.
    let sized = |size: &str| checked(&rewritten("@workgroup_size(64)", &format!("@workgroup_size({size})")));

    assert_eq!(sized("16, 16, 1"), Ok([16, 16, 1]));
    assert_eq!(sized("512"), Err(ProgramRefused::Workgroup { size: [512, 1, 1] }));
    assert_eq!(sized("1, 1, 128"), Err(ProgramRefused::Workgroup { size: [1, 1, 128] }));
    assert_eq!(sized("16, 16, 2"), Err(ProgramRefused::Workgroup { size: [16, 16, 2] }));
}

#[test]
fn workgroup_memory_past_what_the_gpu_gives_is_refused_counted_as_webgpu_counts_it() {
    // Catches workgroup memory left unchecked, or counted without rounding each variable up to sixteen bytes, which
    // lets through what WebGPU refuses. WebGPU's least device gives a workgroup 16384 bytes.
    let held = |speeds: u32| {
        let wgsl = WGSL.replace("vec4<f32>, 64>", &format!("vec4<f32>, {speeds}>")).replace(
            "var<workgroup> speeds",
            "var<workgroup> first: u32;\nvar<workgroup> second: u32;\nvar<workgroup> speeds",
        );
        let wgsl = wgsl.replace("speeds[local] = ", "first = 1u;\n    second = 1u;\n    speeds[local] = ");
        checked(&Asked { wgsl, ..compute() })
    };

    assert_eq!(held(1022), Ok([64, 1, 1]));
    assert_eq!(held(1023), Err(ProgramRefused::WorkgroupMemory { bytes: 16_400 }));
}

#[test]
fn more_storage_than_a_stage_binds_is_refused() {
    // Catches a compute program's bindings left unchecked against what the GPU binds in a stage, as a program's are.
    let mut many = compute();
    let more = (3..=10).map(|binding| Binding {
        group: 0,
        binding,
        kind: BindingKind::Storage { bytes: 4, access: Access::Read },
    });
    many.bindings.extend(more);

    assert_eq!(
        checked(&many),
        Err(ProgramRefused::Many { kind: BindingKind::Storage { bytes: 0, access: Access::Read } })
    );
}

/// A compute program that tells whether a box is hidden from the depth of its frame and a target of whole numbers.
const HIDDEN: &str = "
@group(0) @binding(0) var depth: texture_depth_2d;
@group(0) @binding(1) var ids: texture_2d<u32>;
@group(1) @binding(0) var<storage, read_write> hidden: array<u32>;

@compute @workgroup_size(1)
fn cull(@builtin(global_invocation_id) at: vec3<u32>) {
    let nearer = textureLoad(depth, at.xy, 0) < 0.5;
    hidden[0] = select(textureLoad(ids, at.xy, 0).x, 0u, nearer);
}
";

#[test]
fn a_compute_program_reads_its_targets_in_group_0_as_it_says_and_lists_nothing_there() {
    // Catches a compute stage's reads left unchecked, or its group 0 taken for listed bindings: a target of another
    // kind than the shader declares, one it reads past those it names, or a binding listed where the pass binds what it
    // reads, each a layout WebGPU refuses as the pipeline is made or the dispatch recorded.
    let hidden = Binding { group: 1, binding: 0, kind: BindingKind::Storage { bytes: 4, access: Access::Write } };
    let reading = |reads: Vec<Read>, bindings: Vec<Binding>| {
        checked(&Asked::new(CreateCompute { wgsl: blob(), entry: text!("cull"), bindings, reads }, HIDDEN))
    };
    let listed_there = Binding { group: 0, binding: 2, kind: BindingKind::Texture };

    assert_eq!(reading(vec![Read::Depth, Read::Uint], vec![hidden]), Ok([1, 1, 1]));
    assert_eq!(
        reading(vec![Read::Float, Read::Uint], vec![hidden]),
        Err(ProgramRefused::Mismatch { group: 0, binding: 0 })
    );
    assert_eq!(reading(vec![Read::Depth], vec![hidden]), Err(ProgramRefused::Unbound { group: 0, binding: 1 }));
    assert_eq!(
        reading(vec![Read::Depth, Read::Uint], vec![hidden, listed_there]),
        Err(ProgramRefused::Reserved { binding: 2 })
    );
}

#[test]
fn a_compute_program_validates_3d_storage_and_sampled_texture_bindings() {
    // Catches compute reflection mismatching `texture_storage_3d` format/dimension or `texture_3d<f32>`, or allowing
    // more storage textures than the device's per-stage limit.
    const VOLUME_WRITE: &str = "
@group(0) @binding(0) var src: texture_3d<f32>;
@group(0) @binding(1) var dst: texture_storage_3d<rgba16float, write>;

@compute @workgroup_size(1, 1, 1)
fn copy(@builtin(global_invocation_id) id: vec3<u32>) {
    let val = textureLoad(src, vec3<i32>(id), 0);
    textureStore(dst, vec3<i32>(id), val);
}
";
    const STORAGE_2D: &str = "
@group(0) @binding(0) var dst: texture_storage_2d<rgba8unorm, write>;

@compute @workgroup_size(1, 1, 1)
fn write2d(@builtin(global_invocation_id) id: vec3<u32>) {
    textureStore(dst, vec2<i32>(id.xy), vec4(1.0));
}
";
    let valid_bindings = vec![
        Binding { group: 0, binding: 0, kind: BindingKind::Texture3d },
        Binding {
            group: 0,
            binding: 1,
            kind: BindingKind::StorageTexture3d { format: StorageTexture3dFormat::Rgba16Float },
        },
    ];
    let wrong_format = vec![
        Binding { group: 0, binding: 0, kind: BindingKind::Texture3d },
        Binding { group: 0, binding: 1, kind: BindingKind::StorageTexture3d { format: StorageTexture3dFormat::Rgba8 } },
    ];
    let two_d_for_src = vec![
        Binding { group: 0, binding: 0, kind: BindingKind::Texture },
        Binding {
            group: 0,
            binding: 1,
            kind: BindingKind::StorageTexture3d { format: StorageTexture3dFormat::Rgba16Float },
        },
    ];
    let too_many_storage: Vec<Binding> = (0..5)
        .map(|binding| Binding {
            group: 0,
            binding,
            kind: BindingKind::StorageTexture3d { format: StorageTexture3dFormat::Rgba8 },
        })
        .collect();

    assert_eq!(
        checked(&Asked::new(
            CreateCompute { wgsl: blob(), entry: text!("copy"), bindings: valid_bindings, reads: Vec::new() },
            VOLUME_WRITE
        )),
        Ok([1, 1, 1])
    );
    assert_eq!(
        checked(&Asked::new(
            CreateCompute { wgsl: blob(), entry: text!("copy"), bindings: wrong_format, reads: Vec::new() },
            VOLUME_WRITE
        )),
        Err(ProgramRefused::Mismatch { group: 0, binding: 1 })
    );
    assert_eq!(
        checked(&Asked::new(
            CreateCompute { wgsl: blob(), entry: text!("copy"), bindings: two_d_for_src, reads: Vec::new() },
            VOLUME_WRITE
        )),
        Err(ProgramRefused::Mismatch { group: 0, binding: 0 })
    );
    assert_eq!(
        checked(&Asked::new(
            CreateCompute {
                wgsl: blob(),
                entry: text!("write2d"),
                bindings: vec![Binding {
                    group: 0,
                    binding: 0,
                    kind: BindingKind::StorageTexture3d { format: StorageTexture3dFormat::Rgba8 },
                }],
                reads: Vec::new(),
            },
            STORAGE_2D
        )),
        Err(ProgramRefused::Mismatch { group: 0, binding: 0 })
    );
    assert_eq!(
        checked(&Asked::new(
            CreateCompute { wgsl: blob(), entry: text!("copy"), bindings: too_many_storage, reads: Vec::new() },
            VOLUME_WRITE
        )),
        Err(ProgramRefused::Many { kind: BindingKind::StorageTexture3d { format: StorageTexture3dFormat::Rgba8 } })
    );
}
