// The pass `Casts`: depth from the key light, written directly to the depth target with no fragment stage.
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
