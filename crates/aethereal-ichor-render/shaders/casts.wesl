// The pass `Casts`: how near the key light its nearest surface is, in two halves, as a half float holds eleven bits.
import package::entity::skin;
import package::scene::scene;
import package::vertex::Rest;

@vertex
fn cast_vertex(rest: Rest) -> @builtin(position) vec4<f32> {
    let skinned = skin(
        rest.vertex,
        rest.instance,
        rest.position,
        vec3(rest.normal, rest.mass_normal, rest.flow),
        vec2(rest.bones_low, rest.bones_high),
        vec2(rest.weights_low, rest.weights_high),
        rest.material_marks,
        rest.wash.w,
    );
    return scene.casts_from_world * vec4(skinned.at, 1.0);
}

@fragment
fn cast_fragment(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let near = 1.0 - at.z;
    let coarse = floor(near * 1024.0) / 1024.0;
    return vec4(coarse, near - coarse, 0.0, 1.0);
}
