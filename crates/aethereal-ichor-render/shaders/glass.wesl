// Tinted glass, as the hand paints a lens: a wash laid on it that takes away light channel by channel, darker toward the
// top and along the wire, and on its face the shine of the key and its echo (ICDR-0004).
import package::pigment::{EXPOSED, toned, toned_from};
import package::relight::key_at;
import package::scene::scene;
import package::tooth::{clouds, flat_noise};

// A place on a round lens.
public struct Pane {
    // From its middle, in shares of its radius: along the cross of `normal` and `up`, and along `up`.
    at: vec2<f32>,
    // Out from her face, and up along the glass, in the world.
    normal: vec3<f32>,
    up: vec3<f32>,
    toward_eye: vec3<f32>,
    // How much of the radius a pixel covers.
    pixel: f32,
    // Where its wash is taken from, so that no two lenses have the same blots.
    blots: f32,
    // How high it is, in the canvas's metres.
    height: f32,
}

// What `glass` lets through where its wash is laid once, but over an eye, which has to stay itself.
const OVER_EYE: vec3<f32> = vec3(0.88, 0.78, 0.84);

// How much of the key's colour the haze in it has, which is half in light, as `relit` parts light from shade.
const HALF_LIT: f32 = 0.5933;

// What is seen of `shown`, finished paint, through a lens at `pane`.
public fn seen_through(pane: Pane, glass: vec3<f32>, shown: vec3<f32>, is_eye: bool) -> vec3<f32> {
    let far_out = length(pane.at);
    let deep = smoothstep(-0.92, 0.80, pane.at.y);
    let blot = pane.at + vec2(pane.blots, 1.3);
    let run = clouds(blot * 1.9, 787u) - 0.5;
    let grain = flat_noise(blot * 13.0, 797u) * 0.6 + flat_noise(blot * 27.0, 809u) * 0.4 - 0.5;
    let fine = 1.0 - smoothstep(0.02, 0.10, pane.pixel);
    // It dries darker along the wire, where the puddle stood.
    let pooled = smoothstep(0.70, 0.95, far_out + 0.10 * run);
    let settled = 0.34 * grain * fine * (0.5 + 0.8 * pooled);
    let load = max(0.62 + 0.55 * deep + 0.70 * run + 0.42 * pooled + settled, 0.15);
    let through = pow(max(select(glass, OVER_EYE, is_eye), vec3(0.0001)), vec3(load));

    let haze = vec3(0.030, 0.010, 0.016) * load * mix(scene.shade_tint.rgb, key_at(pane.height), HALF_LIT);
    let edge = smoothstep(0.80, 1.0, far_out);
    let behind = toned_from(shown) / EXPOSED;
    let tinted = behind * through * (1.0 - 0.22 * edge) + haze;

    // A long soft crescent toward the key, which is its own window, moon, or flame, and across from it what the fill throws
    // back. A key straight before the glass has no side to shine from, and both sink away.
    let across = cross(pane.normal, pane.up);
    let key = vec2(dot(scene.key.xyz, across), dot(scene.key.xyz, pane.up));
    let aside = smoothstep(0.12, 0.46, length(key));
    let toward = dot(pane.at / max(far_out, 0.0001), key / max(length(key), 0.001));
    let crescent = smoothstep(0.66, 0.76, far_out)
        * (1.0 - smoothstep(0.84, 0.90, far_out))
        * smoothstep(0.80, 0.97, toward);
    let echo = smoothstep(0.76, 0.82, far_out)
        * (1.0 - smoothstep(0.86, 0.91, far_out))
        * smoothstep(0.90, 0.99, -toward);
    let grazing = pow(clamp(1.0 - abs(dot(pane.toward_eye, pane.normal)), 0.0, 1.0), 4.0);
    let thrown = 0.20 + 0.22 * scene.fill.w;
    let glare = clamp((0.62 * crescent + thrown * echo) * aside + 0.45 * grazing, 0.0, 0.8);
    let shine = scene.key_tint.rgb / max(max(scene.key_tint.r, scene.key_tint.g), max(scene.key_tint.b, 0.01));
    let laid = mix(shine, shine * scene.fill_tint.rgb, echo);
    return toned(mix(tinted, laid, glare) * EXPOSED);
}

// `seen` in place of `behind`, as a veil: its colour by its optical depth, and that depth. It hides as much as the channel
// it takes most of, and its colour gives back what the others keep, so that one veil alone comes to `seen` exactly.
public fn as_veil(behind: vec3<f32>, seen: vec3<f32>) -> vec4<f32> {
    let kept = seen / max(behind, vec3(0.0001));
    let through = clamp(min(kept.r, min(kept.g, kept.b)), 1.0 / 1024.0, 0.98);
    let colour = max(seen - behind * through, vec3(0.0)) / (1.0 - through);
    let depth = -log(through);
    return vec4(colour * depth, depth);
}
