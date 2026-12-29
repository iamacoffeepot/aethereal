// What the hand paints of a sitter, at one place. Places, and all that is told by where on her a place is, are of the
// canvas: the frame and the metres a likeness is written in, so that a wash is the same numbers at any size.
// Light comes to a place by the world's directions, so it stays where it is when she turns (ICDR-0004).
public struct Sitter {
    at: vec3<f32>,
    // How far the eye is, in the canvas's metres.
    away: f32,
    // Its normals and the way a strand runs, in the world, and then on the canvas.
    normal: vec3<f32>,
    mass: vec3<f32>,
    flow: vec3<f32>,
    canvas_normal: vec3<f32>,
    canvas_mass: vec3<f32>,
    canvas_flow: vec3<f32>,
    // Whether a strand runs there at all.
    has_flow: bool,
    // From the middle of her head, in the world and on the canvas.
    ball: vec3<f32>,
    canvas_ball: vec3<f32>,
    world: vec3<f32>,
    toward_eye: vec3<f32>,
    // Oklab, before any light, and the same as light.
    paint: vec3<f32>,
    own: vec3<f32>,
    open: f32,
    // How far shade gathers there, 1 as it falls, and how far it is made up, or on hair what it is.
    gather: f32,
    over: f32,
    // How much of the key light reaches it past what stands between.
    unshadowed: f32,
    beside: Beside,
}

// What a place takes from what is seen about it.
public struct Beside {
    // How far hair lies over it.
    beneath: f32,
    // How near it is to an edge that turns toward the rim light.
    rim: f32,
    // How much ink its edge takes.
    ink: f32,
}

// Where nothing about it is known: a veil, which is drawn apart.
public const ALONE: Beside = Beside(0.0, 0.0, 0.0);

// Half a turn about the vertical: the canvas's sitter looks down -Z, and ours down +Z.
public fn about(at: vec3<f32>) -> vec3<f32> {
    return vec3(-at.x, at.y, -at.z);
}

// Where on her canvas, `foot` and metres, a place at rest is. All that the hand lays by where on her a place is asks by
// this, and never by the place at rest.
public fn on_canvas(rest: vec3<f32>, canvas: vec4<f32>) -> vec3<f32> {
    return about(rest - canvas.xyz) / canvas.w;
}

// How `sun` and what comes from all around part a surface into shade and light: the value of each, and how far it is
// in light.
public fn parted(sun: f32, rest: f32, mean: f32) -> vec3<f32> {
    let light = sun + rest + 0.002;
    let value = log2(light / mean);
    let lit = smoothstep(0.08, 0.34, sun / light);
    let in_shade = smoothstep(-0.26, 0.26, value + 0.90);
    let in_light = smoothstep(-0.30, 0.30, value - 0.28);
    let eased = 1.0 / (1.0 + exp2(-1.15 * (value + 0.25)));
    let held = clamp(
        vec4(0.14, 0.34, 0.58, 0.84) * 0.68 + 0.32 * eased,
        vec4(0.02, 0.24, 0.46, 0.70),
        vec4(0.26, 0.42, 0.70, 1.0),
    );
    return vec3(mix(held.x, held.y, in_shade), mix(held.z, held.w, in_light), lit);
}
