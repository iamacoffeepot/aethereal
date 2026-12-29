// The effect `Compose`: the veils over what is inked, the glare, and the halo of what the hand painted.
import aethereal_render::colour::encode;
import package::glaze::glazed;
import package::pigment::{decode, screened};
import package::scene::Scene;

@group(0) @binding(0) var inked: texture_2d<f32>;
@group(0) @binding(1) var veils: texture_2d<f32>;
@group(0) @binding(2) var softened: texture_2d<f32>;
@group(0) @binding(3) var halo: texture_2d<f32>;
@group(1) @binding(0) var<uniform> scene: Scene;
@group(1) @binding(1) var smoothly: sampler;

// What is up to 0.96 as it was mixed, which paper is, and what is brighter eased toward white.
fn eased(light: vec3<f32>) -> vec3<f32> {
    let over = max(light - vec3(0.96), vec3(0.0));
    return min(light, vec3(0.96)) + 0.04 * (vec3(1.0) - exp(-over / 0.04));
}

@fragment
fn compose_fragment(@builtin(position) at: vec4<f32>, @location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(at.xy);
    let behind = textureLoad(inked, pixel, 0).rgb;
    let shown = glazed(behind, textureLoad(veils, pixel, 0));
    let glare = textureSampleLevel(softened, smoothly, uv, 0.0).rgb;
    let light = eased(shown + glare);
    let seen = screened(encode(light), textureSampleLevel(halo, smoothly, uv, 0.0).rgb);
    return vec4(select(decode(seen), seen, scene.viewport.z > 0.5), 1.0);
}
