// What a placement of one entity binds in group 1, and its skinning, which every pass of the stage shares, so that a
// shadow, a line, and a surface never part (ICDR-0001).
import package::air::swayed;
import package::lens::Lens;
import package::likeness::Likeness;
import package::skin::{Move, blend, carry, turn, unpack_direction};

public struct Entity {
    number: u32,
    // How many bones one instance has: the next instance's moves lie after them in the palette.
    bones: u32,
    kept_one: u32,
    kept_two: u32,
    likeness: Likeness,
    // What it sees through.
    lenses: array<Lens, 2>,
}

// A material as its author wrote it.
public struct Row {
    base: vec3<f32>,
    roughness: f32,
    emission: vec3<f32>,
    granulation: f32,
    medium: u32,
    cover: f32,
    rim: f32,
    // How far across the air carries the tips of its ribbons at most, in metres.
    sway: f32,
}

// How far an expression moves a vertex, and the normal it turns it to.
public struct Delta {
    position: vec3<f32>,
    normal: u32,
}

// The runs of vertices that the expressions which show move: each its first vertex, how many, its first delta, and its
// weight's bits. An expression has a run for each solid it moves.
public struct Shown {
    count: vec4<u32>,
    spans: array<vec4<u32>>,
}

@group(1) @binding(0) public var<uniform> entity: Entity;
@group(1) @binding(1) public var<storage, read> palette: array<Move>;
@group(1) @binding(2) public var<storage, read> rows: array<Row>;
@group(1) @binding(3) public var<storage, read> deltas: array<Delta>;
@group(1) @binding(4) public var<storage, read> shown: Shown;

const NOTHING: u32 = 0xffffu;

// The medium of what `Census` saw as `whose`, where that is of this entity.
public fn medium_of(whose: u32) -> u32 {
    let is_own = whose >> 16u == entity.number && whose != 0u;
    if is_own {
        return rows[((whose >> 8u) & 0xffu) - 1u].medium;
    }
    return NOTHING;
}

public struct Skinned {
    at: vec3<f32>,
    normal: vec3<f32>,
    mass_normal: vec3<f32>,
    flow: vec3<f32>,
    // How its bones have turned it.
    turned: vec4<f32>,
}

// A vertex as it was baked, by its packed parts, moved by its expressions, then its bones, and then the air. Its
// material is the low half of `marks`, and `along` is how far along its ribbon it is.
public fn skin(
    vertex: u32,
    instance: u32,
    position: vec3<f32>,
    directions: vec3<u32>,
    bones: vec2<u32>,
    weights: vec2<u32>,
    marks: u32,
    along: f32,
) -> Skinned {
    var at = position;
    let still = unpack_direction(directions.x);
    var normal = still;
    for (var each = 0u; each < shown.count.x; each += 1u) {
        let span = shown.spans[each];
        if vertex >= span.x && vertex - span.x < span.y {
            let delta = deltas[span.z + vertex - span.x];
            let weight = bitcast<f32>(span.w);
            at += delta.position * weight;
            normal += (unpack_direction(delta.normal) - still) * weight;
        }
    }

    let first = instance * entity.bones;
    let by = blend(
        palette[first + (bones.x & 0xffffu)],
        palette[first + (bones.x >> 16u)],
        palette[first + (bones.y & 0xffffu)],
        palette[first + (bones.y >> 16u)],
        vec4(unpack2x16unorm(weights.x), unpack2x16unorm(weights.y)),
    );
    // Expressions that pull a normal opposite ways may leave it no length.
    let turned = select(still, normal, dot(normal, normal) > 0.0001);
    let carried = carry(by, at);
    let flow = turn(by.real, unpack_direction(directions.z));
    return Skinned(
        carried + swayed(carried, flow, along, rows[marks & 0xffffu].sway),
        turn(by.real, normalize(turned)),
        turn(by.real, unpack_direction(directions.y)),
        flow,
        by.real,
    );
}
