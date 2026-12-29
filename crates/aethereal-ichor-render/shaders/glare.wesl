// The effect `Glare`: what is brighter than paper, at half the size.
import package::glaze::glazed;

@group(0) @binding(0) var inked: texture_2d<f32>;
@group(0) @binding(1) var veils: texture_2d<f32>;

@fragment
fn glare_fragment(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let corner = vec2<i32>(at.xy) * 2;
    let most = vec2<i32>(textureDimensions(inked)) - 1;
    var sum = vec3(0.0);
    for (var each = 0; each < 4; each += 1) {
        let place = min(corner + vec2(each & 1, each >> 1u), most);
        let shown = glazed(textureLoad(inked, place, 0).rgb, textureLoad(veils, place, 0));
        sum += max(shown - vec3(1.0), vec3(0.0));
    }
    return vec4(sum * 0.25, 1.0);
}
