// An eye: its own painted light, a little of the paper's tooth, and a glint of the key (ICDR-0004).
import package::pigment::laid;
import package::relight::{Holds, key_left, relit};
import package::scene::scene;
import package::sitter::Sitter;
import package::tooth::{grained, sides};

public fn iris(on: Sitter) -> vec3<f32> {
    let falls = clamp(dot(on.mass, scene.key.xyz), 0.0, 1.0) * key_left(on.unshadowed);
    let laid_on = sides(on.canvas_mass);
    let tooth = grained(on.at, laid_on, 72.0, 503u) * 0.64 + grained(on.at, laid_on, 165.0, 607u) * 0.36 - 0.5;
    let catches = smoothstep(0.86, 0.94, on.paint.x);
    let settled = tooth * (1.0 - catches);
    let value = on.paint.x * mix(mix(0.86, 1.04, falls), 1.02, catches) + settled * 0.022;
    var paint = laid(vec3(clamp(value, 0.04, 0.96), on.paint.y - settled * 0.005, on.paint.z + settled * 0.008));
    let half_way = normalize(on.toward_eye + scene.key.xyz);
    let glint = smoothstep(0.988, 0.997, max(dot(on.mass, half_way), 0.0));
    paint += vec3(0.34, 0.33, 0.31) * glint * smoothstep(0.18, 0.52, on.paint.x);
    // Eyes stay awake in every light: they take half the shade the skin does, and the catchlight none.
    let lit = max(0.45 + 0.55 * smoothstep(0.05, 0.50, falls), catches);
    return relit(on, on.mass, 1.0, lit, paint, Holds(0.50, 0.0, 0.65));
}
