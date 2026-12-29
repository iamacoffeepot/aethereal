// Brushwork: what of a surface is the hand's. Each reads only a place in rest space, so it moves as the surface does.
import aethereal_render::hash::hash;
import package::points::RestPoint;

// Value noise in space, from 0 to 1.
fn noise(at: vec3<f32>, seed: i32) -> f32 {
    let cell = vec3<i32>(floor(at));
    let part = fract(at);
    let t = part * part * (3.0 - 2.0 * part);
    let near = mix(
        mix(hash(cell.x, cell.y, cell.z, seed), hash(cell.x + 1, cell.y, cell.z, seed), t.x),
        mix(hash(cell.x, cell.y + 1, cell.z, seed), hash(cell.x + 1, cell.y + 1, cell.z, seed), t.x),
        t.y,
    );
    let far = mix(
        mix(hash(cell.x, cell.y, cell.z + 1, seed), hash(cell.x + 1, cell.y, cell.z + 1, seed), t.x),
        mix(hash(cell.x, cell.y + 1, cell.z + 1, seed), hash(cell.x + 1, cell.y + 1, cell.z + 1, seed), t.x),
        t.y,
    );
    return mix(near, far, t.z);
}

// How much of a mark `size` metres across is left where a pixel covers `footprint` metres: far off, brushwork settles
// into flat paint and does not shimmer.
public fn kept(size: f32, footprint: f32) -> f32 {
    return 1.0 - smoothstep(0.25, 0.6, footprint / size);
}

// Broad pools of a wash, from -1 to 1, some 40 millimetres across.
public fn pools(on: RestPoint, footprint: f32) -> f32 {
    let broad = noise(on.at * 24.0, 11) + 0.5 * noise(on.at * 53.0 + 7.3, 12);
    return (broad / 0.75 - 1.0) * kept(0.04, footprint);
}

// The grain pigment settles into, from -1 to 1, some 4 millimetres across.
public fn grain(on: RestPoint, footprint: f32) -> f32 {
    return (noise(on.at * 260.0, 21) * 2.0 - 1.0) * kept(0.004, footprint);
}

// Streaks drawn out along `flow`, from -1 to 1: dry brush and bark.
public fn streaks(on: RestPoint, flow: vec3<f32>, footprint: f32) -> f32 {
    let squeezed = on.at - flow * dot(on.at, flow) * 0.85;
    return (noise(squeezed * 120.0, 41) * 2.0 - 1.0) * kept(0.008, footprint);
}
