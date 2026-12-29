// What a sitter wears that is metal, enamel, or leatherette: painted planes and a small glint, and no mirror (ICDR-0004).
// Its grain is as fine as the thing is, so it is asked for by the metre and not by the canvas's.
import package::entity::entity;
import package::pigment::laid;
import package::relight::{Holds, key_left, relit};
import package::scene::scene;
import package::sitter::Sitter;
import package::tooth::{grained, sides};

// How open a place is, with what a cast shadow closes.
fn opened(on: Sitter) -> f32 {
    return on.open * mix(0.80, 1.0, on.unshadowed);
}

fn relit_trinket(on: Sitter, paint: vec3<f32>, own: f32) -> vec3<f32> {
    let lit = smoothstep(-0.25, 0.75, dot(on.normal, scene.key.xyz)) * key_left(on.unshadowed);
    return relit(on, on.normal, on.open, lit, paint, Holds(own, 0.0, 0.65));
}

// Antique brass: a warm body, one soft dark band where it mirrors the horizon, honey light from the key, and a small cream
// glint. Patina stands in its grooves.
public fn brass(on: Sitter) -> vec3<f32> {
    let grain = grained(on.at * entity.likeness.canvas.w, sides(on.canvas_normal), 95.0, 733u);
    let patina = (grain - 0.5) * 0.060;
    let base = on.paint + vec3(patina, 0.0, 0.3 * patina);
    let lit = smoothstep(-0.25, 0.85, dot(on.normal, scene.key.xyz));
    let mirrored = reflect(-on.toward_eye, on.normal);
    let off_horizon = (mirrored.y + 0.08) / 0.20;
    let band = exp(-off_horizon * off_horizon);
    let worn = smoothstep(0.18, 0.72, opened(on));
    let sky = smoothstep(0.05, 0.62, mirrored.y);
    let value = clamp(0.62 * lit + 0.30 * sky - 0.24 * band - 0.22 * (1.0 - worn), 0.0, 1.0);
    let planes = 0.10 + 0.42 * smoothstep(0.18, 0.34, value) + 0.42 * smoothstep(0.52, 0.70, value);
    let plane = mix(value, planes, 0.50);
    let dark = vec3(max(base.x - 0.27, 0.22), 0.036, 0.040);
    let light = vec3(min(base.x + 0.15, 0.86), base.y * 0.72, base.z * 1.02);
    var lab = mix(dark, base, smoothstep(0.0, 0.46, plane));
    lab = mix(lab, light, smoothstep(0.46, 0.92, plane));
    let half_way = normalize(on.toward_eye + scene.key.xyz);
    let glint = smoothstep(0.965, 0.992, max(dot(on.normal, half_way), 0.0)) * worn;
    return relit_trinket(on, laid(mix(lab, vec3(0.93, 0.004, 0.062), 0.80 * glint)), 0.0);
}

// Enamel, leatherette, and a painted lens, told apart by their pigment: enamel has colour, and leatherette is near black
// and has grain.
public fn enamel(on: Sitter) -> vec3<f32> {
    let base = on.paint;
    let meters = entity.likeness.canvas.w;
    let colour = smoothstep(0.030, 0.055, length(base.yz));
    let lit = smoothstep(-0.30, 0.90, dot(on.normal, scene.key.xyz));
    let sky = smoothstep(0.10, 0.70, reflect(-on.toward_eye, on.normal).y);
    let near = 1.0 - smoothstep(1.6, 4.2, on.away * meters);
    let grain = (grained(on.at * meters, sides(on.canvas_normal), 330.0, 877u) - 0.5) * (1.0 - colour) * near;
    let shaded = base.x * (0.66 + 0.50 * lit) * mix(0.72, 1.0, smoothstep(0.15, 0.65, opened(on)));
    let value = shaded + 0.045 * sky + 0.034 * grain;
    var lab = vec3(value, base.yz + vec2(0.010, -0.022) * 0.6 * (1.0 - lit));
    let half_dot = max(dot(on.normal, normalize(on.toward_eye + scene.key.xyz)), 0.0);
    let gloss = mix(0.10 * smoothstep(0.72, 0.98, half_dot), 0.42 * smoothstep(0.955, 0.988, half_dot), colour);
    lab = mix(lab, vec3(0.90, -0.008, -0.004), gloss);
    return relit_trinket(on, laid(vec3(clamp(lab.x, 0.13, 0.92), lab.yz)), 0.42);
}
