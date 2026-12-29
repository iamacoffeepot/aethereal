// The effect `Glow`: how much light what the hand painted gives off, at a quarter of the size (ICDR-0004).
import package::pigment::{given_off, toned_from};
import package::whose::is_glowing;

@group(0) @binding(0) var inked: texture_2d<f32>;
@group(0) @binding(1) var census: texture_2d<u32>;

@fragment
fn glow_fragment(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let corner = vec2<i32>(at.xy) * 4;
    let size = vec2<i32>(textureDimensions(census));
    var sum = vec3(0.0);
    for (var each = 0; each < 16; each += 1) {
        let place = corner + vec2(each & 3, each >> 2u);
        if all(place < size) && is_glowing(textureLoad(census, place, 0).x) {
            sum += given_off(toned_from(textureLoad(inked, place, 0).rgb));
        }
    }
    return vec4(sum / 16.0, 1.0);
}
