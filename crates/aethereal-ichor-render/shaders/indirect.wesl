// The light that comes from all around, in the first band of spherical harmonics. This one function is all that a
// medium asks of it. Here the whole world has one set of coefficients, the mood's; a field of probes is another body
// of this function, which finds its coefficients by `on`, and no medium changes (ICDR-0004).
import package::points::WorldPoint;
import package::scene::scene;

public fn indirect(on: WorldPoint, normal: vec3<f32>) -> vec3<f32> {
    let facing = vec4(normal, 1.0);
    let around = vec3(dot(scene.around_red, facing), dot(scene.around_green, facing), dot(scene.around_blue, facing));
    return max(around, vec3(0.0));
}
