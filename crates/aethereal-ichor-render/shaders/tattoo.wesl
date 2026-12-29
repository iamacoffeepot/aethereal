// The marks a sitter wears in her skin: a tattoo of a few transparent washes, and three moles (ICDR-0004).
import package::entity::entity;
import package::likeness::Wash;
import package::sitter::Sitter;
import package::tooth::{bloomed, grained};

// How much of `wash` lies at `at`, and how much of that is its heart's pigment.
fn lying(wash: Wash, at: vec2<f32>) -> vec2<f32> {
    let off = at - wash.at;
    let along = dot(off, wash.along);
    let across = dot(off, vec2(-wash.along.y, wash.along.x)) + wash.bend * along * along;
    let apart = vec2(along, across) / wash.radii;
    let runs_out = 1.0 - smoothstep(wash.ends.x, wash.ends.y, abs(along));
    return vec2(exp(-dot(apart, apart)) * runs_out, exp(-dot(off, off) / (wash.heart * wash.heart)));
}

// `lab` with the washes laid wet into it, so that they lie in the same light and have no drawn edge.
public fn tattooed(on: Sitter, lab: vec3<f32>, sides: vec3<f32>, tooth: f32, bare: f32) -> vec3<f32> {
    let eye = entity.likeness.eye;
    let place = vec2(abs(on.at.x) - eye.x, on.at.y - eye.y) / eye.z;
    let front = smoothstep(0.02, -0.03, on.at.z);
    if front * bare <= 0.01 || abs(place.y) > 3.0 || entity.likeness.tattoo[0].strength <= 0.0 {
        return lab;
    }

    // The pigment has wandered in the wet paper: the drawing itself is bent, and its strength blooms.
    let run = vec2(grained(on.at, sides, 17.0, 911u), grained(on.at + vec3(2.7, -1.3, 0.8), sides, 17.0, 917u)) - 0.5;
    let bloom = 0.84 + 0.32 * bloomed(on.at + vec3(0.6, 1.9, -2.2), sides, 15.0, 929u);
    let kept = bloom * front * bare * (1.0 - 0.7 * tooth);
    var pigment = vec3(0.0);
    var before = 0.0;
    for (var each = 0; each < 3; each += 1) {
        let wash = entity.likeness.tattoo[each];
        let lies = lying(wash, place + 0.035 * run);
        let much = lies.x * (1.0 - wash.yields * before) * wash.strength * kept;
        pigment += mix(wash.pigment.xyz, wash.heart_pigment.xyz, lies.y) * clamp(much, 0.0, 1.0);
        before = max(before, lies.x);
    }
    // Pigment darkens lit paper most, and shadow little.
    let lit = smoothstep(0.35, 0.80, lab.x);
    return vec3(max(lab.x + pigment.x * mix(0.45, 1.0, lit), 0.12), lab.yz + pigment.yz);
}

// `lab` with the three moles on it: one mark, which keeps its distances and sizes on whoever wears it.
public fn moled(on: Sitter, lab: vec3<f32>, bare: f32) -> vec3<f32> {
    let moles = entity.likeness.moles;
    let at = on.at.xy - moles.xy;
    if moles.z <= 0.0 || on.at.z >= -0.16 || any(at < vec2(0.04, 1.09)) || any(at > vec2(0.13, 1.19)) {
        return lab;
    }
    let lowest = (1.0 - smoothstep(0.0014, 0.0034, distance(at, vec2(0.072, 1.126)))) * 0.78;
    let inner = (1.0 - smoothstep(0.0012, 0.0029, distance(at, vec2(0.065, 1.142)))) * 0.68;
    let outer = (1.0 - smoothstep(0.0011, 0.0027, distance(at, vec2(0.090, 1.140)))) * 0.62;
    let much = clamp(max(max(lowest, inner), outer), 0.0, 0.84) * bare * moles.z;
    return mix(lab, vec3(max(lab.x - 0.34, 0.20), lab.y + 0.012, lab.z + 0.006), much);
}
