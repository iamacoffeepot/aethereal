// Dyed cloth, matte and laid in one solid wash, with folds that stay readable in shade (ICDR-0004).
import package::pigment::laid;
import package::relight::{Holds, key_left, relit};
import package::scene::scene;
import package::sitter::{Sitter, parted};

public fn fibre(on: Sitter) -> vec3<f32> {
    let normal = normalize(mix(on.normal, on.mass, 0.50));
    let sun = max(dot(normal, scene.key.xyz), 0.0) * key_left(on.unshadowed);
    let part = parted(sun, (0.18 + 0.12 * (0.5 + 0.5 * normal.y)) * mix(0.42, 1.0, on.open), 0.48);
    let value = mix(part.x, part.y, part.z);
    let corner = smoothstep(0.14, 0.68, 1.0 - on.open);
    let lit = clamp(value - 0.20 * mix(0.30, 1.0, part.z) * value * corner, 0.06, 0.96);
    let lit_value = clamp(on.paint.x * 1.06 + 0.035, 0.18, 0.85);
    let shade = vec3(max(lit_value - 0.19, 0.10), mix(on.paint.yz, scene.shade_hues.zw, 0.48));
    let paint = laid(mix(shade, vec3(lit_value, on.paint.yz * 1.04), lit));
    return relit(on, normal, on.open, lit, paint, Holds(0.42, 0.0, 0.22));
}
