// Pigment as the hand mixes it: in Oklab, where a wash laid over another keeps its hue, and shown as a print of the
// finished sheet shows it (ICDR-0004).
import aethereal_render::colour::{encode, from_oklab, tone};

public fn luminance(colour: vec3<f32>) -> f32 {
    return dot(colour, vec3(0.2126, 0.7152, 0.0722));
}

// The Oklab of a linear sRGB colour with no channel below 0: what `from_oklab` is undone by.
public fn to_oklab(colour: vec3<f32>) -> vec3<f32> {
    let cone = pow(
        max(
            vec3(
                dot(colour, vec3(0.4122214708, 0.5363325363, 0.0514459929)),
                dot(colour, vec3(0.2119034982, 0.6806995451, 0.1073969566)),
                dot(colour, vec3(0.0883024619, 0.2817188376, 0.6299787005)),
            ),
            vec3(0.0),
        ),
        vec3(1.0 / 3.0),
    );
    return vec3(
        dot(cone, vec3(0.2104542553, 0.7936177850, -0.0040720468)),
        dot(cone, vec3(1.9779984951, -2.4285922050, 0.4505937099)),
        dot(cone, vec3(0.0259040371, 0.7827717662, -0.8086757660)),
    );
}

// A mixed pigment as light, with no channel at nothing.
public fn laid(lab: vec3<f32>) -> vec3<f32> {
    return max(from_oklab(lab), vec3(0.004));
}

// Linear sRGB of what `encode` made: a colour as it is seen, brought back to light.
public fn decode(seen: vec3<f32>) -> vec3<f32> {
    return select(pow(max((seen + 0.055) / 1.055, vec3(0.0)), vec3(2.4)), seen / 12.92, seen <= vec3(0.04045));
}

// The darkest a crevice may read: below it paint is lifted, and tinted by itself, so that it stays a deep colour.
const DARKEST: f32 = 0.015;

// How much of its chroma paint is given back after the filmic curve.
const FULLER: f32 = 1.08;

// How much of the light of finished paint the filmic curve is given.
public const EXPOSED: f32 = 0.92;

// `light` as the picture shows it: eased by the filmic curve, and the chroma that the curve takes given back.
public fn toned(light: vec3<f32>) -> vec3<f32> {
    let lab = to_oklab(tone(light));
    return clamp(from_oklab(vec3(lab.x, lab.yz * FULLER)), vec3(0.0), vec3(1.0));
}

// Finished paint as the picture shows it: its darks lifted, and then toned.
public fn finished(paint: vec3<f32>, own: vec3<f32>) -> vec3<f32> {
    var light = max(paint * 0.94, vec3(0.0));
    let bright = luminance(light);
    if bright < DARKEST {
        let tint = mix(own / max(luminance(own), 0.001), vec3(0.80, 0.95, 1.45), 0.35);
        light += tint / luminance(tint) * (DARKEST - bright);
    }
    return toned(light * EXPOSED);
}

// The light that is `toned` to `shown`.
public fn toned_from(shown: vec3<f32>) -> vec3<f32> {
    let lab = to_oklab(shown);
    let toned = clamp(from_oklab(vec3(lab.x, lab.yz / FULLER)), vec3(0.0), vec3(1.0));
    // `tone` is a quotient of two squares, so it is undone by the root of a third.
    let square = 2.51 - 2.43 * toned;
    let line = 0.59 * toned - 0.03;
    return (line + sqrt(line * line + 0.56 * square * toned)) / (2.0 * square);
}

// How much of `light` is given off as a glow: from half of full light up.
public fn given_off(light: vec3<f32>) -> vec3<f32> {
    let most = max(light.r, max(light.g, light.b));
    let over = clamp(most - 0.43, 0.0, 0.90);
    return light * max(over * over / 1.80, most - 0.88) / max(most, 0.0001);
}

// `seen` with `halo` screened over it, both as they are seen and not as light.
public fn screened(seen: vec3<f32>, halo: vec3<f32>) -> vec3<f32> {
    return vec3(1.0) - (vec3(1.0) - seen) * (vec3(1.0) - encode(tone(halo * 0.24)));
}
