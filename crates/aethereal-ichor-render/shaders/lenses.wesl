// The light a worn lens throws on the skin behind it: its own colour through the glass, and the thin shade of its wire,
// both along the key (ICDR-0004). Each lens is where its bone has taken it.
import package::entity::{entity, palette};
import package::lens::Lens;
import package::scene::scene;
import package::skin::{carry, turn};

// How far from a lens its light still has a shape, and how near is on the lens itself, in the canvas's metres.
const FARTHEST: f32 = 0.16;
const NEAREST: f32 = 0.002;

// How much of the light at `at`, in the world, is left by `lens`, a channel each. `faces` is how far the skin there
// faces the key, from 0 to 1.
public fn thrown(lens: Lens, at: vec3<f32>, faces: f32) -> vec3<f32> {
    if lens.middle.w <= 0.0 {
        return vec3(1.0);
    }
    let by = palette[u32(lens.normal.w)];
    let normal = turn(by.real, lens.normal.xyz);
    let slope = dot(scene.key.xyz, normal);
    if abs(slope) < 0.001 {
        return vec3(1.0);
    }
    let from_middle = at - carry(by, lens.middle.xyz);
    let meters = entity.likeness.canvas.w;
    let away = -dot(from_middle, normal) / slope / meters;
    if away <= NEAREST || away > FARTHEST {
        return vec3(1.0);
    }
    let far_out = length(from_middle + scene.key.xyz * away * meters) / lens.middle.w;
    // The farther the glass, the softer the edge of what it throws.
    let soft = 0.05 + 0.9 * away;
    let through = 1.0 - smoothstep(1.0 - soft, 1.0 + 0.4 * soft, far_out);
    let wire = 1.0 - smoothstep(0.02, 0.05 + 0.5 * soft, abs(far_out - 1.0));
    // A thinner wash than the glass itself has, warmed a little.
    let tint = 1.03 * sqrt(max(lens.glass.rgb, vec3(0.0)));
    return mix(vec3(1.0), tint, 0.55 * through * faces) * mix(vec3(1.0), 0.78 * tint, 0.30 * wire * faces);
}
