// The effect `Inked`: paper where nothing is drawn, and a line along each edge, laid by its nearest side (ICDR-0001).
import package::paper::{chink, paper};
import package::scene::Scene;
import package::whose::line_of;

@group(0) @binding(0) var surfaces: texture_2d<f32>;
@group(0) @binding(1) var census: texture_2d<u32>;
@group(0) @binding(2) var depths: texture_depth_2d;
@group(1) @binding(0) var<uniform> scene: Scene;

// How far the depth breaks from one pixel to the next, as a part of how far off it is, before a line is drawn there: a
// sleeve before a waist, or a jaw before a throat, a centimetre and more at arm's length and further from farther off.
const LEAST_BREAK: f32 = 0.010;

// How far open paper at `pixel` is painted over, for being walled in near a portrait's shoulders. Nobody leaves white
// chinks there, but beside a material that asks for it.
fn among_tips(pixel: vec2<i32>, most: vec2<i32>) -> f32 {
    let clip = scene.clip_from_world * vec4(scene.mount.xyz, 1.0);
    let up = length(vec3(scene.clip_from_world[0].y, scene.clip_from_world[1].y, scene.clip_from_world[2].y));
    let pixels_per_meter = scene.viewport.y * 0.5 * up * scene.mount.w / clip.w;
    // How high the pixel is on her canvas, as far off as her head is: 1.19 metres up.
    let above = (scene.viewport.y * 0.5 * (1.0 - clip.y / clip.w) - f32(pixel.y)) / pixels_per_meter;
    let tips = 1.0 - smoothstep(0.90, 0.96, 1.19 + above);
    if tips <= 0.0 {
        return 0.0;
    }
    var walls = 0.0;
    var is_left = false;
    for (var each = 0; each < 8; each += 1) {
        let angle = (f32(each) + 0.5) * 0.78539816;
        let off = vec2<i32>(round(vec2(cos(angle), sin(angle)) * 0.030 * pixels_per_meter));
        let beside = textureLoad(census, clamp(pixel + off, vec2(0), most), 0).x;
        walls += select(0.125, 0.0, beside == 0u);
        is_left = is_left || (beside != 0u && any(vec2((beside >> 8u) & 0xffu) == vec2<u32>(scene.foot.yz)));
    }
    return select(0.88 * smoothstep(0.80, 0.90, walls) * tips, 0.0, is_left);
}

@fragment
fn ink_fragment(@builtin(position) at: vec4<f32>, @location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(at.xy);
    let most = vec2<i32>(textureDimensions(census)) - 1;
    let own = textureLoad(census, pixel, 0).x;
    var owner = own;
    let here = textureLoad(depths, pixel, 0);
    var nearest = here;
    var is_edge = false;
    var beside = array(vec2(1, 0), vec2(-1, 0), vec2(0, 1), vec2(0, -1));
    for (var each = 0; each < 4; each += 1) {
        let place = clamp(pixel + beside[each], vec2(0), most);
        let other = textureLoad(census, place, 0).x;
        let depth = textureLoad(depths, place, 0);
        // On a flat surface depth runs evenly across the picture, however aslant it is seen, so what is left of it past
        // an even run is a break.
        let opposite = textureLoad(depths, clamp(pixel - beside[each], vec2(0), most), 0);
        let broken = abs(depth + opposite - 2.0 * here) > LEAST_BREAK * (scene.viewport.w - here);
        is_edge = is_edge || broken || (other >> 8u) != (own >> 8u);
        if depth < nearest {
            nearest = depth;
            owner = other;
        }
    }

    let painted = textureLoad(surfaces, pixel, 0);
    if painted.a <= 0.0 {
        let line = select(0.0, line_of(owner) * scene.ink.a, is_edge);
        return vec4(mix(painted.rgb, scene.ink.rgb, line), 1.0);
    }
    var sheet = paper(scene, at.xy);
    if own == 0u && scene.mount.w > 0.0 {
        sheet = mix(sheet, chink(scene), among_tips(pixel, most));
    }
    let shown = painted.rgb + sheet * painted.a;
    let line = select(0.0, line_of(owner) * scene.ink.a, is_edge);
    return vec4(mix(shown, scene.ink.rgb, line), 1.0);
}
