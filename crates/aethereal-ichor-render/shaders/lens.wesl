// A lens that an entity wears, at rest, as `Lens` lays it out.
public struct Lens {
    // And its radius, which is 0 where there is no lens.
    middle: vec4<f32>,
    // Out from her face, and the number of the bone it hangs from.
    normal: vec4<f32>,
    // What the glass lets through where its wash is laid once.
    glass: vec4<f32>,
}
