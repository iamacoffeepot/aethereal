// The effect `Halo`: the glow of what the hand painted, as it spreads: as it was given off, and blurred twice over
// (ICDR-0004). The reference is a sum of five blurs, each of half the size of the last. These three, with these
// weights, come to the same within a tenth of 255 in the mean of a picture.

@group(0) @binding(0) var glow: texture_2d<f32>;
@group(0) @binding(1) var near: texture_2d<f32>;
@group(0) @binding(2) var wide_across: texture_2d<f32>;
@group(1) @binding(0) var<uniform> way: vec4<f32>;
@group(1) @binding(1) var smoothly: sampler;

const GIVEN: f32 = 1.120;
const NEAR: f32 = 1.114;
const WIDE: f32 = 0.639;

@fragment
fn halo_fragment(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    let texel = 1.0 / vec2<f32>(textureDimensions(glow));
    var given = textureSampleLevel(glow, smoothly, uv, 0.0).rgb * 0.5;
    given += textureSampleLevel(glow, smoothly, uv + vec2(texel.x, 0.0), 0.0).rgb * 0.125;
    given += textureSampleLevel(glow, smoothly, uv - vec2(texel.x, 0.0), 0.0).rgb * 0.125;
    given += textureSampleLevel(glow, smoothly, uv + vec2(0.0, texel.y), 0.0).rgb * 0.125;
    given += textureSampleLevel(glow, smoothly, uv - vec2(0.0, texel.y), 0.0).rgb * 0.125;

    // The last way of the wide blur, by the weights of `soften`.
    let step = way.xy / vec2<f32>(textureDimensions(wide_across));
    var wide = textureSampleLevel(wide_across, smoothly, uv, 0.0).rgb * 0.2270270270;
    wide += textureSampleLevel(wide_across, smoothly, uv + step * 1.3846153846, 0.0).rgb * 0.3162162162;
    wide += textureSampleLevel(wide_across, smoothly, uv - step * 1.3846153846, 0.0).rgb * 0.3162162162;
    wide += textureSampleLevel(wide_across, smoothly, uv + step * 3.2307692308, 0.0).rgb * 0.0702702703;
    wide += textureSampleLevel(wide_across, smoothly, uv - step * 3.2307692308, 0.0).rgb * 0.0702702703;

    let near = textureSampleLevel(near, smoothly, uv, 0.0).rgb;
    return vec4(given * GIVEN + near * NEAR + wide * WIDE, 1.0);
}
