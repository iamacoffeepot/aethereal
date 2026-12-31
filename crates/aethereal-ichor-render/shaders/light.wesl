// Light and shadow, which read only places in the world.
import package::points::WorldPoint;
import package::scene::{scene, lights};

@group(0) @binding(0) var casts: texture_depth_2d;

const CASTS_SIDE: i32 = 2048;

// How near the key light a pixel of `casts` is: 0 where nothing was drawn (depth cleared to 1.0), which is as far as can be.
fn nearness(pixel: vec2<i32>) -> f32 {
    return 1.0 - textureLoad(casts, clamp(pixel, vec2(0), vec2(CASTS_SIDE - 1)), 0);
}

// What of the key light reaches `on`, whose surface faces `normal`, past whatever stands between: 0 to 1.
public fn unshadowed(on: WorldPoint, normal: vec3<f32>) -> f32 {
    let texel = scene.key_toward.w;
    let leaning = 1.0 - max(dot(normal, scene.key_toward.xyz), 0.0);
    // Moved off the surface by what a texel's own slope hides.
    let lifted = on.at + normal * texel * (1.0 + 2.0 * leaning) + scene.key_toward.xyz * texel;
    let clip = scene.casts_from_world * vec4(lifted, 1.0);
    let uv = vec2(clip.x, -clip.y) * 0.5 + 0.5;
    let outside = any(uv < vec2(0.0)) || any(uv > vec2(1.0)) || clip.z < 0.0 || clip.z > 1.0;
    if outside {
        return 1.0;
    }

    let place = uv * f32(CASTS_SIDE) - 0.5;
    let corner = vec2<i32>(floor(place));
    let part = fract(place);
    let near = 1.0 - clip.z;
    // Nine texels each side weighed by how much of them the place's own square covers.
    var open = 0.0;
    for (var down = -1; down <= 2; down += 1) {
        for (var across = -1; across <= 2; across += 1) {
            let weight_across = select(select(1.0, part.x, across == 2), 1.0 - part.x, across == -1);
            let weight_down = select(select(1.0, part.y, down == 2), 1.0 - part.y, down == -1);
            open += select(0.0, weight_across * weight_down, nearness(corner + vec2(across, down)) <= near);
        }
    }
    return open / 9.0;
}

// How far toward the light a sitter is asked about, in her canvas's metres, whatever the mood: a facet that the light
// grazes would else shade its neighbours in ripples.
const TOWARD_LIGHT: f32 = 0.0048;

// What of the key light reaches `on`, whose shadows' edge is `wide` of the metres of a canvas, each `meters` long: twenty
// places on a spiral, so that the shadow of a nose bleeds out as wet paint does.
public fn softly_unshadowed(on: WorldPoint, normal: vec3<f32>, wide: f32, meters: f32) -> f32 {
    let texel = scene.key_toward.w;
    let slope = 1.0 + 2.0 * clamp(1.0 - abs(dot(normal, scene.key_toward.xyz)), 0.0, 1.0);
    let off = normal * (1.5 * texel * slope + 0.20 * wide * meters) + scene.key_toward.xyz * TOWARD_LIGHT * meters;
    let lifted = on.at + off;
    let clip = scene.casts_from_world * vec4(lifted, 1.0);
    let uv = vec2(clip.x, -clip.y) * 0.5 + 0.5;
    if any(uv < vec2(0.0)) || any(uv > vec2(1.0)) || clip.z < 0.0 || clip.z > 1.0 {
        return 1.0;
    }

    let place = uv * f32(CASTS_SIDE) - 0.5;
    let near = 1.0 - clip.z;
    var open = 0.0;
    for (var each = 0; each < 20; each += 1) {
        let angle = f32(each) * 2.39996323;
        let reach = wide * meters / texel * sqrt((f32(each) + 0.5) / 20.0);
        let spot = place + vec2(cos(angle), sin(angle)) * reach;
        open += select(0.0, 1.0, nearness(vec2<i32>(round(spot))) <= near);
    }
    return open / 20.0;
}

// How the key light falls on a surface that faces `normal`, as a wash turns: 0 on the shadow side, 1 full.
public fn turned(normal: vec3<f32>) -> f32 {
    return smoothstep(-0.05, 0.45, dot(normal, scene.key_toward.xyz));
}

// What the glows near `on` add.
public fn glows(on: WorldPoint, normal: vec3<f32>) -> vec3<f32> {
    var sum = vec3(0.0);
    for (var each = 0u; each < lights.count; each += 1u) {
        let light = lights.local[each];
        let away = light.at - on.at;
        let distance = length(away);
        let falls = clamp(1.0 - distance / light.reach, 0.0, 1.0);
        // A glow is a soft thing of some size, so it wraps past the edge.
        let faces = 0.35 + 0.65 * clamp(dot(normal, away / max(distance, 0.0001)), 0.0, 1.0);
        sum += light.colour * falls * falls * faces;
    }
    return sum;
}

// The mood's light along the edges that turn from the eye, strongest from above.
public fn grazing(on: WorldPoint, normal: vec3<f32>) -> vec3<f32> {
    let toward_eye = normalize(scene.eye.xyz - on.at);
    let edge = pow(max(1.0 - max(dot(normal, toward_eye), 0.0), 0.0), scene.rim.w);
    return scene.rim.rgb * edge * (0.55 + 0.45 * normal.y);
}

// How much light the soles standing by leave to ground at `on`, from 0 to 1. A planted sole draws a tight dark rim,
// and one whose heel has lifted a wide faint one. They darken what lies under them and beside them, and nothing above:
// a foot sheds no shade on the shoulders over it.
public fn beside_soles(on: WorldPoint, normal: vec3<f32>) -> f32 {
    var left = 1.0;
    for (var each = 0u; each < lights.soles; each += 1u) {
        let sole = lights.standing[each];
        let along = sole.toe - sole.heel;
        let size = max(dot(along, along), 0.000001);
        let part = clamp(dot(on.at - sole.heel, along) / size, 0.0, 1.0);
        let nearest = sole.heel + along * part;
        let long = sqrt(size);
        let gap = max(nearest.y - on.at.y, 0.0);
        let over = max(on.at.y - nearest.y, 0.0);
        let away = max(length((nearest - on.at).xz) - 0.15 * long, 0.0);
        let width = long * mix(0.45, 0.09, sole.load) + gap;
        let dark = mix(0.22, 0.72, sole.load) * exp(-away * away / (width * width)) * exp(-gap / (0.4 * long));
        let beneath = 1.0 - smoothstep(0.1 * long, 0.3 * long, over);
        left *= 1.0 - dark * beneath * smoothstep(0.2, 0.7, normal.y);
    }
    return left;
}
