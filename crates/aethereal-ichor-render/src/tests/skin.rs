//! The shader's `skin` run on a GPU, against `DualQuat` and `unpack_direction` on one table of cases (ICDR-0001).

use super::compute::computed;
use crate::desk::draws;
use aethereal_ichor_mesh::unpack_direction;
use aethereal_ichor_rig::DualQuat;
use aethereal_ichor_sdf::RigidPose;
use aethereal_math::{Quat, Vec3};
use core::iter;

/// `shaders/skin.wesl` imports nothing, so without its visibility it is WGSL, and it is run here as the stage runs it.
const SKIN: &str = include_str!("../../shaders/skin.wesl");

const EVALUATE: &str = "
struct Case { moves: array<Move, 4>, weights: vec4<f32>, at: vec3<f32>, direction: u32 }
struct Answer { at: vec3<f32>, kept_one: f32, direction: vec3<f32>, kept_two: f32 }

@group(0) @binding(0) var<storage, read> cases: array<Case>;
@group(0) @binding(1) var<storage, read_write> answers: array<Answer>;

@compute @workgroup_size(64)
fn evaluate(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x < arrayLength(&cases) {
        let asked = cases[id.x];
        let by = blend(asked.moves[0], asked.moves[1], asked.moves[2], asked.moves[3], asked.weights);
        answers[id.x] = Answer(carry(by, asked.at), 0.0, unpack_direction(asked.direction), 0.0);
    }
}
";

const CASES: usize = 4096;

/// How far a point may land from where the rig says, in metres: the bound for a hair's root is a thousandth
/// of a millimetre, and these bones lie metres out, where an `f32` is coarser.
const POINT_METERS: f32 = 0.000_01;

/// How far apart two unit directions may be: a step of the 16 bits they are packed in is 0.00003, and WGSL leaves the
/// last places of a root and a division to the GPU.
const DIRECTION: f32 = 0.0001;

struct Case {
    moves: [DualQuat; 4],
    weights: [f32; 4],
    at: Vec3,
    direction: u32,
}

/// Numbers from -1 to 1, the same in each run.
struct Draw(u64);

impl Draw {
    #[expect(clippy::cast_precision_loss, reason = "24 bits, which an f32 holds")]
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 40) as f32 / (1_u32 << 23) as f32) - 1.0
    }

    fn vector(&mut self) -> Vec3 {
        Vec3::new(self.next(), self.next(), self.next())
    }

    /// Four bones that turn within some 60 degrees of each other, any of them written on either side of the sphere of
    /// quaternions.
    fn case(&mut self) -> Case {
        let first = Quat::new(self.next(), self.next(), self.next(), self.next()).normalize();
        let moves = [0.0, 0.5, 0.5, 0.5].map(|spread| {
            let Quat { x, y, z, w } = first;
            let near = [x, y, z, w].map(|part| self.next().mul_add(spread, part));
            let side = if self.next() * spread < 0.0 {
                -1.0
            } else {
                1.0
            };
            let [x, y, z, w] = near.map(|part| part * side);
            let rotation = Quat::new(x, y, z, w).normalize();
            DualQuat::from_pose(RigidPose { rotation, translation: self.vector() * 3.0 })
        });
        let pulls = [1.0, self.next().abs(), self.next().abs(), self.next().abs()];
        let sum: f32 = pulls.iter().sum();
        let direction = self.next().to_bits().rotate_left(9) ^ self.next().to_bits();
        Case { moves, weights: pulls.map(|pull| pull / sum), at: self.vector() * 2.0, direction }
    }
}

impl Case {
    fn write(&self) -> Vec<u8> {
        let moves = self.moves.iter().flat_map(|each| [each.real.to_array(), each.dual.to_array()]).flatten();
        let floats = moves.chain(self.weights).chain(self.at.to_array());
        floats.flat_map(f32::to_ne_bytes).chain(self.direction.to_ne_bytes()).collect()
    }
}

/// The point and the direction the GPU answers for each of `cases`.
fn answered(cases: &[Case]) -> Vec<(Vec3, Vec3)> {
    let asked: Vec<u8> = cases.iter().flat_map(Case::write).collect();
    let answers = computed(&format!("{}{EVALUATE}", SKIN.replace("public ", "")), &asked, &[], cases.len());
    answers.into_iter().map(Into::into).collect()
}

#[test]
fn a_vertex_is_moved_as_the_rig_blends_its_bones() {
    // Catches a bone taken the long way round, a blend that is not made unit, and a normal unpacked otherwise than it
    // was packed: a limb that thins, or a palm that turns inside out.
    if !draws() {
        return;
    }
    let mut draw = Draw(1);
    let cases: Vec<Case> = iter::repeat_with(|| draw.case()).take(CASES).collect();
    let answers = answered(&cases);
    assert_eq!(answers.len(), CASES);
    for (place, (case, (at, direction))) in cases.iter().zip(answers).enumerate() {
        let off = (at - DualQuat::blend(&case.moves, case.weights).point(case.at)).length();
        assert!(off < POINT_METERS, "case {place}: {off} metres off");
        let off = (direction - unpack_direction(case.direction)).length();
        assert!(off < DIRECTION, "case {place}: a direction {off} off");
    }
}
