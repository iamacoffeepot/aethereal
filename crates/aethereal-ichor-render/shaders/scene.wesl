// What every program of the stage binds in group 2, and a program of the world's own binds to be lit as the stage is:
// the ids `Share` is answered with, in this order (ICDR-0001). Group 0 is what a program reads of its frame's targets.

public struct Scene {
    clip_from_world: mat4x4<f32>,
    // The key light's own view, by which its shadow is drawn and read.
    casts_from_world: mat4x4<f32>,
    eye: vec4<f32>,
    // Toward the key light, and how many metres a texel of its shadow covers.
    key_toward: vec4<f32>,
    key_colour: vec4<f32>,
    // The light from all around, a channel each: how it leans along x, y, and z, and its mean (`indirect`).
    around_red: vec4<f32>,
    around_green: vec4<f32>,
    around_blue: vec4<f32>,
    // The grazing light, and how close to the edge it keeps.
    rim: vec4<f32>,
    // The least light the world's media show.
    floor: vec4<f32>,
    // The colour of a line, and how much of it is laid at the heaviest.
    ink: vec4<f32>,
    // How many pixels across and down, whether the picture is still to be encoded as sRGB, and what the depth of a place
    // would come to without end: from there down to its depth is as one over how far it is.
    viewport: vec4<f32>,
    // What the hand paints a sitter by, each colour linear (ICDR-0004). Toward the key, and what is left of it inside a
    // cast shadow.
    key: vec4<f32>,
    // And how wide its shadows' edge is, in the canvas's metres.
    key_tint: vec4<f32>,
    // And how deep shade is.
    shade_tint: vec4<f32>,
    // The `a` and `b` shade leans to: on skin, and on hair and cloth.
    shade_hues: vec4<f32>,
    // Toward the fill, and how strong it is.
    fill: vec4<f32>,
    fill_tint: vec4<f32>,
    // Toward the rim, and how strong it is.
    rim_toward: vec4<f32>,
    // And how fast the key dies away with height, as a candle's does.
    rim_tint: vec4<f32>,
    // Bare paper, and how strong its tooth is.
    paper: vec4<f32>,
    // The sheet's wash where it is thin, and how dense it is.
    wash_thin: vec4<f32>,
    // Where it pools, and how it settles in the tooth.
    wash_pool: vec4<f32>,
    // The patch of light in it, and how wide that is, in heights of the picture.
    glow: vec4<f32>,
    // Where that is from the middle, how much paler the wash is behind a head, and how many stars are left white in it.
    glow_place: vec4<f32>,
    // How much of the picture each of four sheets has: one of them all, but while a mood turns.
    sheets: vec4<f32>,
    // The middle of a sitter's head in the world, and how many metres one of her canvas's is, or 0 for an open scene.
    mount: vec4<f32>,
    // How high in the world the paint runs out into bare paper, and the two materials, as `Census` numbers them, beside
    // which white chinks among the tips of her hair are left, or 0 where all are painted over.
    foot: vec4<f32>,
}

public struct LocalLight {
    at: vec3<f32>,
    reach: f32,
    colour: vec3<f32>,
    flags: u32,
}

// A sole near the ground: `load` is 1 planted and 0 in the air.
public struct Sole {
    heel: vec3<f32>,
    load: f32,
    toe: vec3<f32>,
    kept: f32,
}

public struct Lights {
    count: u32,
    soles: u32,
    kept_one: u32,
    kept_two: u32,
    local: array<LocalLight, 32>,
    standing: array<Sole, 32>,
}

@group(2) @binding(0) public var<uniform> scene: Scene;
@group(2) @binding(1) public var<storage, read> lights: Lights;
@group(2) @binding(2) public var casts: texture_depth_2d;
