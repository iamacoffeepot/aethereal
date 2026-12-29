// What tells one sitter from another, as `Likeness` lays it out: numbers, and never whose they are (ICDR-0004).

// One transparent wash of a tattoo, in eye widths out and up from the middle of either eye.
public struct Wash {
    at: vec2<f32>,
    // The way its length runs.
    along: vec2<f32>,
    radii: vec2<f32>,
    // Where along its length it begins to run out, and where it has.
    ends: vec2<f32>,
    // How far it bends off its length.
    bend: f32,
    strength: f32,
    // How far it gives way to the washes before it.
    yields: f32,
    heart: f32,
    // Oklab, added to the skin's: of the whole, and of its middle, as far as `heart`.
    pigment: vec4<f32>,
    heart_pigment: vec4<f32>,
}

public struct Likeness {
    // Where at rest the canvas has its foot, and how many metres one of the canvas's metres is.
    canvas: vec4<f32>,
    // The middle of her left eye, out and up, and its width, and how high the groove of her lip is.
    eye: vec4<f32>,
    // How far her vertices say where she is made up, how far her shadows are blushes, how much light the groove of her
    // lip is given, and how much her washes bloom.
    skin: vec4<f32>,
    // How far her three moles are moved, and how dark they are.
    moles: vec4<f32>,
    // How high the round of her cheek is, the hollow under her lip, the tip of her nose, and the pearl of light on it.
    flush: vec4<f32>,
    // How far her locks, and her brows, keep their own hue in shade; and how far her hair is painted in dove-grey
    // washes, or as snow.
    hair: vec4<f32>,
    tattoo: array<Wash, 3>,
}
