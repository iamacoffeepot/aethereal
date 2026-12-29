// The effect of `SoftenAcross` and `SoftenDown`: a blur one way, nine texels of a quarter-sized target wide.

@group(0) @binding(0) var sharp: texture_2d<f32>;
@group(1) @binding(0) var<uniform> way: vec4<f32>;
@group(1) @binding(1) var smoothly: sampler;

@fragment
fn soften_fragment(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    // A texel of the target, whatever the size of what is read.
    let step = way.xy * fwidth(uv);
    var sum = textureSampleLevel(sharp, smoothly, uv, 0.0).rgb * 0.2270270270;
    sum += textureSampleLevel(sharp, smoothly, uv + step * 1.3846153846, 0.0).rgb * 0.3162162162;
    sum += textureSampleLevel(sharp, smoothly, uv - step * 1.3846153846, 0.0).rgb * 0.3162162162;
    sum += textureSampleLevel(sharp, smoothly, uv + step * 3.2307692308, 0.0).rgb * 0.0702702703;
    sum += textureSampleLevel(sharp, smoothly, uv - step * 3.2307692308, 0.0).rgb * 0.0702702703;
    return vec4(sum, 1.0);
}
