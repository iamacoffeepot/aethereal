// Moving a vertex by its bones: held to `DualQuat::blend`, `DualQuat::point`, and `unpack_direction` (ICDR-0001).

// A rigid move as a unit dual quaternion, each part with its scalar last.
public struct Move {
    real: vec4<f32>,
    dual: vec4<f32>,
}

// The moves summed by weight, each turned to the first's side, and made unit.
public fn blend(first: Move, second: Move, third: Move, fourth: Move, weights: vec4<f32>) -> Move {
    let sided = weights * vec4(
        1.0,
        select(1.0, -1.0, dot(second.real, first.real) < 0.0),
        select(1.0, -1.0, dot(third.real, first.real) < 0.0),
        select(1.0, -1.0, dot(fourth.real, first.real) < 0.0),
    );
    let real = first.real * sided.x + second.real * sided.y + third.real * sided.z + fourth.real * sided.w;
    let dual = first.dual * sided.x + second.dual * sided.y + third.dual * sided.z + fourth.dual * sided.w;
    let size = length(real);
    let turned = real / size;
    let moved = dual / size;
    return Move(turned, moved - turned * dot(turned, moved));
}

// `at` turned by the unit quaternion `by`.
public fn turn(by: vec4<f32>, at: vec3<f32>) -> vec3<f32> {
    return at + 2.0 * cross(by.xyz, cross(by.xyz, at) + by.w * at);
}

// Where `by` takes `at`.
public fn carry(by: Move, at: vec3<f32>) -> vec3<f32> {
    let along = by.real.w * by.dual.xyz - by.dual.w * by.real.xyz + cross(by.real.xyz, by.dual.xyz);
    return turn(by.real, at) + 2.0 * along;
}

// A unit direction from an octahedron's two coordinates, each a signed 16-bit fraction.
public fn unpack_direction(bits: u32) -> vec3<f32> {
    let flat_part = unpack2x16snorm(bits);
    let height = 1.0 - abs(flat_part.x) - abs(flat_part.y);
    let side = select(vec2(-1.0), vec2(1.0), flat_part >= vec2(0.0));
    let folded = (vec2(1.0) - abs(flat_part.yx)) * side;
    return normalize(vec3(select(flat_part, folded, height < 0.0), height));
}
