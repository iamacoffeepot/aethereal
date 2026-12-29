// The line the hand draws along an edge, in the ink of the surface that has it, broken by the paper's tooth
// (ICDR-0004).
import package::pigment::{laid, to_oklab};
import package::scene::scene;
import package::sitter::Sitter;
import package::tooth::{grained, sides};

// `paint` with as much of `ink`, an Oklab colour, over it as its edge takes.
public fn lined(on: Sitter, paint: vec3<f32>, ink: vec3<f32>) -> vec3<f32> {
    if on.beside.ink <= 0.005 {
        return paint;
    }
    // An ink of no lightness is the mood's.
    var pen = ink;
    if ink.x <= 0.002 {
        pen = to_oklab(scene.ink.rgb);
    }
    let tooth = grained(on.at, sides(on.canvas_normal), 90.0, 619u);
    let nib = mix(0.84, 1.0, smoothstep(0.18, 0.78, tooth));
    return laid(mix(to_oklab(max(paint, vec3(0.001))), pen, clamp(on.beside.ink * nib, 0.0, 0.94)));
}
