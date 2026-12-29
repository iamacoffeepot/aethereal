// The one vertex stage of what is shaded: `Census`, `Surfaces`, and `Veils` draw a vertex at the same place to the bit.
import package::entity::{entity, skin};
import package::media::Dab;
import package::points::{RestPoint, WorldPoint};
import package::scene::scene;
import package::sitter::{about, on_canvas};
import package::skin::{turn, unpack_direction};

// The flow of what has no strands, as the baker writes it.
const NO_FLOW: u32 = 0x80008000u;

public struct Rest {
    @builtin(vertex_index) vertex: u32,
    @builtin(instance_index) instance: u32,
    @location(0) position: vec3<f32>,
    @location(1) normal: u32,
    @location(2) mass_normal: u32,
    @location(3) flow: u32,
    @location(4) bones_low: u32,
    @location(5) bones_high: u32,
    @location(6) weights_low: u32,
    @location(7) weights_high: u32,
    // Its material in the low half, then its crest and how much of the material's own colour the paint covers.
    @location(8) material_marks: u32,
    @location(9) paint: vec4<f32>,
    @location(10) line: vec4<f32>,
    @location(11) wash: vec4<f32>,
}

public struct Between {
    @invariant @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    // Its place at rest, and how far across its ribbon it is: 0 on a solid.
    @location(1) rest: vec4<f32>,
    @location(2) normal: vec3<f32>,
    @location(3) mass_normal: vec3<f32>,
    @location(4) flow: vec3<f32>,
    @location(5) rest_normal: vec3<f32>,
    @location(6) rest_flow: vec3<f32>,
    @location(7) traits_along: vec4<f32>,
    // Oklab, and how much of the material's own colour it covers.
    @location(8) pigment: vec4<f32>,
    @location(9) @interpolate(flat) material: u32,
    // From the middle of a sitter's head, stretched to the ball it is taken for, turned as her bones turn her.
    @location(10) ball: vec3<f32>,
    // How far shade gathers there, and how far it is made up.
    @location(11) wash: vec2<f32>,
    // Its ink, in Oklab.
    @location(12) ink: vec3<f32>,
    @location(13) rest_mass: vec3<f32>,
}

// How far a place on the canvas is from the middle of a head, with the head taken for a ball.
public fn balled(at: vec3<f32>) -> vec3<f32> {
    return (at - vec3(0.0, 1.22, 0.0)) * vec3(1.15, 0.85, 0.90);
}

public fn between(rest: Rest) -> Between {
    let skinned = skin(
        rest.vertex,
        rest.instance,
        rest.position,
        vec3(rest.normal, rest.mass_normal, rest.flow),
        vec2(rest.bones_low, rest.bones_high),
        vec2(rest.weights_low, rest.weights_high),
        rest.material_marks,
        rest.wash.w,
    );
    var out: Between;
    out.clip = scene.clip_from_world * vec4(skinned.at, 1.0);
    out.world = skinned.at;
    out.rest = vec4(rest.position, rest.wash.z);
    out.normal = skinned.normal;
    out.mass_normal = skinned.mass_normal;
    out.flow = skinned.flow;
    out.rest_normal = unpack_direction(rest.normal);
    out.rest_mass = unpack_direction(rest.mass_normal);
    // What has no strands says so by a flow of no length.
    out.rest_flow = select(unpack_direction(rest.flow), vec3(0.0), rest.flow == NO_FLOW);
    let marks = unpack4x8unorm(rest.material_marks);
    out.traits_along = vec4(rest.line.x, marks.z, 1.0 - rest.paint.w, rest.wash.w);
    // `a` and `b` are kept from -0.25 to 0.25.
    out.pigment = vec4(rest.paint.x, (rest.paint.yz - 0.5) * 0.5, marks.w);
    let canvas = entity.likeness.canvas;
    out.ball = turn(skinned.turned, about(balled(on_canvas(rest.position, canvas))));
    out.wash = rest.wash.xy;
    out.ink = vec3(rest.line.y, (rest.line.zw - 0.5) * 0.5);
    out.material = rest.material_marks & 0xffffu;
    return out;
}

// The dab a fragment paints. A sheet is one surface seen from both sides, so its normals are turned to the eye.
public fn dabbed(in: Between, is_front: bool, footprint: f32) -> Dab {
    let side = select(-1.0, 1.0, is_front);
    return Dab(
        RestPoint(in.rest.xyz),
        WorldPoint(in.world),
        normalize(in.normal) * side,
        normalize(in.mass_normal) * side,
        normalize(in.flow),
        normalize(in.rest_normal) * side,
        in.rest_flow,
        in.traits_along.xyz,
        in.pigment,
        vec2(in.rest.w, in.traits_along.w),
        footprint,
        normalize(in.ball),
        in.wash,
        in.ink,
        normalize(in.rest_mass) * side,
    );
}
