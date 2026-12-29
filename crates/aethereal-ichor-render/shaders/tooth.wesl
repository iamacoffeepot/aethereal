// The paper's tooth and the way a wash wanders on it: value noise in planes, laid on a surface from three sides, by the
// whole-number mixing, so that each bloom lies in the same place on every GPU (ICDR-0004).

fn mixed(seed: u32) -> u32 {
    var x = seed;
    x = (x ^ (x >> 16u)) * 0x7feb352du;
    x = (x ^ (x >> 15u)) * 0x846ca68bu;
    return x ^ (x >> 16u);
}

// A part of 1 for a cell and a seed.
public fn cell(at: vec2<i32>, seed: u32) -> f32 {
    let key = (bitcast<u32>(at.x) * 0x8da6b343u) ^ (bitcast<u32>(at.y) * 0xd8163841u);
    return f32(mixed(key ^ (seed * 0x9e3779b9u)) >> 8u) / 16777216.0;
}

public fn flat_noise(at: vec2<f32>, seed: u32) -> f32 {
    let corner = floor(at);
    let part = at - corner;
    let t = part * part * (3.0 - 2.0 * part);
    let first = vec2<i32>(corner);
    let near = mix(cell(first, seed), cell(first + vec2(1, 0), seed), t.x);
    let far = mix(cell(first + vec2(0, 1), seed), cell(first + vec2(1, 1), seed), t.x);
    return mix(near, far, t.y);
}

// Four octaves of it.
public fn clouds(at: vec2<f32>, seed: u32) -> f32 {
    var place = at;
    var part = 0.5;
    var sum = 0.0;
    for (var octave = 0u; octave < 4u; octave += 1u) {
        sum += part * flat_noise(place, seed + octave * 17u);
        place = place * 2.03 + vec2(7.1, -3.7);
        part *= 0.5;
    }
    return sum / 0.9375;
}

// How much of a surface that faces `normal` is laid on first each of three sides. A side that has next to no part in it
// is left out, as most of a surface faces one.
public fn sides(normal: vec3<f32>) -> vec3<f32> {
    let squared = normal * normal;
    let weight = squared * squared;
    let shares = weight / max(weight.x + weight.y + weight.z, 0.0001);
    let kept = select(vec3(0.0), shares, shares > vec3(0.02));
    return kept / max(kept.x + kept.y + kept.z, 0.0001);
}

public fn grained(at: vec3<f32>, sides: vec3<f32>, fineness: f32, seed: u32) -> f32 {
    var sum = 0.0;
    if sides.x > 0.0 {
        sum += sides.x * flat_noise(at.zy * fineness, seed);
    }
    if sides.y > 0.0 {
        sum += sides.y * flat_noise(at.xz * fineness, seed + 17u);
    }
    if sides.z > 0.0 {
        sum += sides.z * flat_noise(at.xy * fineness, seed + 37u);
    }
    return sum;
}

// Three octaves of it: a wash that blooms.
public fn bloomed(at: vec3<f32>, sides: vec3<f32>, fineness: f32, seed: u32) -> f32 {
    return grained(at, sides, fineness, seed) * 0.56
        + grained(at + vec3(1.7, -2.3, 0.9), sides, fineness * 2.13, seed + 53u) * 0.29
        + grained(at + vec3(-3.1, 1.4, 2.7), sides, fineness * 4.37, seed + 97u) * 0.15;
}
