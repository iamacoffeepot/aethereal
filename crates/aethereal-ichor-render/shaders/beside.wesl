// What a place takes from what `Census` saw about it: the hair over it, the open paper toward the rim light, and the
// line its edge asks for. Only `Surfaces` reads this, as a veil is drawn over a finished picture (ICDR-0004).
import package::entity::{entity, medium_of};
import package::media::{Dab, HAIR, SKIN, IRIS, CLOTH, BRASS, ENAMEL};
import package::scene::scene;
import package::sitter::{Beside, on_canvas};
import package::tooth::flat_noise;

@group(0) @binding(1) var census: texture_2d<u32>;
@group(0) @binding(2) var depths: texture_depth_2d;

// A pixel of a sitter, as her own edges are looked for from it.
struct Look {
    pixel: vec2<i32>,
    most: vec2<i32>,
    // How far it is, in her canvas's metres, and what is left of its depth to a place without end.
    away: f32,
    left: f32,
    medium: u32,
    // How far off a thing has to be to lie behind her there.
    gap: f32,
}

fn seen(look: Look, off: vec2<i32>) -> vec2<i32> {
    return clamp(look.pixel + off, vec2(0), look.most);
}

// How far what is at `pixel` is, by the canvas's metres, along the same way as the place looked from.
fn far_off(look: Look, pixel: vec2<i32>) -> f32 {
    return look.away * look.left / max(scene.viewport.w - textureLoad(depths, pixel, 0), 0.0000001);
}

// How much of a line the pixel at `off` asks for: where nothing is, or what is there lies well behind.
fn edge(look: Look, off: vec2<i32>) -> f32 {
    let pixel = seen(look, off);
    let whose = textureLoad(census, pixel, 0).x;
    if whose == 0u {
        return 1.0;
    }
    let behind = far_off(look, pixel) - look.away;
    let falls = smoothstep(look.gap, look.gap * 2.1, behind);
    let other = medium_of(whose);
    // A collar on a neck, and hair on a collar, are lined where they touch. Fine hair on a forehead is not.
    let is_hem = look.medium == CLOTH && other != CLOTH;
    let is_over_cloth = look.medium == HAIR && other == CLOTH;
    let is_over_skin = look.medium == HAIR && other == SKIN && behind > look.gap * 0.55;
    let is_seam = (is_hem || is_over_cloth || is_over_skin) && abs(behind) < look.gap * 2.6;
    return select(falls, max(falls, 0.82), is_seam);
}

fn edge_both(look: Look, off: vec2<i32>) -> f32 {
    return max(edge(look, off), edge(look, -off));
}

// How much ink the edge takes: a line a pixel wide at the thinnest, and three at the thickest.
fn inked(look: Look, dab: Dab) -> f32 {
    let thick = dab.traits.x;
    if thick <= 0.008 || look.medium == IRIS {
        return 0.0;
    }
    let first = max(
        max(edge_both(look, vec2(1, 0)), edge_both(look, vec2(0, 1))),
        max(edge_both(look, vec2(1, 1)), edge_both(look, vec2(1, -1))),
    );
    var line = first * smoothstep(0.03, 0.34, thick);
    if thick > 0.34 {
        let second = max(
            max(edge_both(look, vec2(2, 0)), edge_both(look, vec2(0, 2))),
            max(edge_both(look, vec2(2, 1)), edge_both(look, vec2(1, -2))),
        );
        line = max(line, second * smoothstep(0.34, 0.72, thick) * 0.94);
    }
    if thick > 0.70 {
        let third = max(edge_both(look, vec2(3, 0)), edge_both(look, vec2(0, 3)));
        line = max(line, third * smoothstep(0.70, 1.00, thick) * 0.88);
    }
    // An edge is lost where the sun is on it, and found on the shaded side, but for a hard thing's.
    if look.medium != BRASS && look.medium != ENAMEL {
        let shaded = smoothstep(0.62, 0.02, dot(dab.normal, scene.key.xyz));
        line *= mix(0.18, 1.0, shaded);
    }
    return line * mix(0.72, 0.94, smoothstep(0.15, 0.85, thick));
}

// How far hair lies over hair within three pixels.
fn beneath(look: Look) -> f32 {
    var offs = array(
        vec2(2, 0), vec2(-2, 0), vec2(0, 2), vec2(0, -2), vec2(3, 3), vec2(-3, -3), vec2(3, -3), vec2(-3, 3),
    );
    let gap = max(0.032, 0.015 * look.away);
    var sum = 0.0;
    for (var each = 0; each < 8; each += 1) {
        let pixel = seen(look, offs[each]);
        if medium_of(textureLoad(census, pixel, 0).x) == HAIR {
            sum += smoothstep(gap, gap * 2.8, look.away - far_off(look, pixel));
        }
    }
    return smoothstep(0.18, 0.62, sum / 8.0);
}

fn is_open(pixel: vec2<i32>) -> bool {
    return textureLoad(census, pixel, 0).x == 0u;
}

// The band a painter leaves along an edge that turns toward the rim light: hair and cloth lie in flat ribbons whose
// normals seldom turn away, so it is found by the paper beside them. `at` is on her canvas, and says how wide it is there.
fn rimmed(look: Look, at: vec3<f32>) -> f32 {
    let across = vec3(scene.clip_from_world[0].x, scene.clip_from_world[1].x, scene.clip_from_world[2].x);
    let up = vec3(scene.clip_from_world[0].y, scene.clip_from_world[1].y, scene.clip_from_world[2].y);
    let toward = vec2(dot(scene.rim_toward.xyz, normalize(across)), -dot(scene.rim_toward.xyz, normalize(up)));
    let reach = length(toward);
    if reach < 0.15 {
        return 0.0;
    }
    let pixels_per_meter = scene.viewport.y * 0.5 * length(up) / look.away;
    let uneven = mix(0.45, 1.25, flat_noise(at.yz * 26.0 + at.x * 17.0, 641u));
    let width = mix(0.008, 0.017, smoothstep(1.7, 3.0, look.away)) * uneven * pixels_per_meter;
    let way = toward / reach * width;
    var band = 0.0;
    for (var each = 1; each <= 5; each += 1) {
        let near = f32(each) / 5.0;
        let pixel = look.pixel + vec2<i32>(round(way * near));
        if any(pixel < vec2(0)) || any(pixel > look.most) {
            break;
        }
        // One clear pixel may be a chink between two strands: the light needs open paper beyond it too.
        if is_open(pixel) && is_open(clamp(pixel + vec2<i32>(round(way * 0.7)), vec2(0), look.most)) {
            band = 1.0 - 0.80 * (near - 0.2);
            break;
        }
    }
    if band <= 0.0 {
        return 0.0;
    }
    // A loose strand has no far side to stay dark: lit whole, it would read as a scratch.
    var body = 1.0;
    for (var each = 1; each <= 3; each += 1) {
        body -= select(0.0, 0.30, is_open(seen(look, -vec2<i32>(round(way * 0.9 * f32(each))))));
    }
    return band * body * smoothstep(0.15, 0.55, reach);
}

// Whether what is at `clip` lies behind all that `Census` saw at its pixel and the eight about it. Few samples of the
// pixel can then show it, but some do: one that falls in a chink between two strands, where `Census` has no sample.
public fn is_hidden(clip: vec4<f32>) -> bool {
    let pixel = vec2<i32>(clip.xy);
    let most = vec2<i32>(textureDimensions(depths)) - 1;
    var farthest = 0.0;
    for (var each = 0; each < 9; each += 1) {
        let off = vec2(each % 3, each / 3) - 1;
        farthest = max(farthest, textureLoad(depths, clamp(pixel + off, vec2(0), most), 0));
    }
    // Two millimetres in a metre are let pass, as a slope's own samples differ.
    return (scene.viewport.w - clip.z) * 1.002 < scene.viewport.w - farthest;
}

// What `dab` takes from about it, seen at `clip` as `medium`.
public fn beside(dab: Dab, medium: u32, clip: vec4<f32>) -> Beside {
    let toward_eye = scene.eye.xyz - dab.world.at;
    let away = length(toward_eye) / entity.likeness.canvas.w;
    let graze = 1.0 - abs(dot(dab.normal, normalize(toward_eye)));
    let gap = max(0.022, 0.010 * away) * (1.0 + 1.8 * graze * graze);
    let most = vec2<i32>(textureDimensions(census)) - 1;
    let look = Look(vec2<i32>(clip.xy), most, away, scene.viewport.w - clip.z, medium, gap);
    var found = Beside(0.0, 0.0, inked(look, dab));
    if medium == HAIR {
        found.beneath = beneath(look);
    }
    if medium == HAIR || medium == CLOTH {
        found.rim = rimmed(look, on_canvas(dab.rest.at, entity.likeness.canvas));
    }
    return found;
}
