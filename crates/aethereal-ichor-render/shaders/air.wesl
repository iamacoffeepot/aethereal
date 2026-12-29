// The moving air: the field that `Air::at` and `Wake` of the rig work out, summed here alike, and how far it carries
// what grows or hangs in it (ICDR-0007). It imports nothing, so that a test can run it by itself.

struct Wave {
    // How many radians it turns through over a metre of `x` and of `z`, how far it has gone, and its share of the gust.
    turns: vec2<f32>,
    phase: f32,
    share: f32,
}

// The line behind a body that goes, how far from that the air is moved, and how fast it goes close by.
struct Wake {
    head: vec3<f32>,
    reach: f32,
    tail: vec3<f32>,
    kept_one: f32,
    velocity: vec3<f32>,
    kept_two: f32,
}

struct Air {
    wind: vec3<f32>,
    gusts: f32,
    waves: array<Wave, 4>,
    count: u32,
    kept_one: u32,
    kept_two: u32,
    kept_three: u32,
    wakes: array<Wake, 8>,
}

@group(2) @binding(3) var<uniform> air: Air;

// The wind that lays a blade halfway over, in metres a second.
const BOWING: f32 = 4.0;

// How the air moves at a place in the world, in metres a second.
public fn blowing(at: vec3<f32>) -> vec3<f32> {
    var along = 0.0;
    var aside = 0.0;
    for (var each = 0u; each < 4u; each += 1u) {
        let wave = air.waves[each];
        let angle = dot(wave.turns, at.xz) - wave.phase;
        along += wave.share * sin(angle);
        aside += wave.share * cos(angle);
    }
    let across = vec3(-air.wind.z, 0.0, air.wind.x);
    var sum = air.wind * (1.0 + air.gusts * along) + across * (0.5 * air.gusts * aside);
    for (var each = 0u; each < air.count; each += 1u) {
        let wake = air.wakes[each];
        let line = wake.head.xz - wake.tail.xz;
        let away = at.xz - wake.tail.xz;
        let part = clamp(dot(away, line) / max(dot(line, line), 1.0e-6), 0.0, 1.0);
        let out = (away - line * part) / wake.reach;
        let near = max(1.0 - dot(out, out), 0.0);
        let push = wake.velocity * 0.7 + vec3(out.x, 0.0, out.y) * (length(wake.velocity) * 1.4);
        sum += push * (near * near * (0.2 + 0.8 * part));
    }
    return sum;
}

// How far the air carries a place `along` a ribbon, from 0 at its root to 1 at its tip, which runs `flow` there. The
// root stays, and the tip goes at most `sway` metres across. A place goes across the ribbon alone and is drawn back
// along it, so one no shorter than `Material::sway_meters` asks bows and does not stretch, whichever way it lies in the
// wind.
public fn swayed(at: vec3<f32>, flow: vec3<f32>, along: f32, sway: f32) -> vec3<f32> {
    if sway <= 0.0 || along <= 0.0 {
        return vec3(0.0);
    }
    let push = blowing(at) / BOWING;
    let lean = push * inverseSqrt(1.0 + dot(push, push));
    let across = lean - flow * dot(lean, flow);
    return (across - flow * (0.5 * along * dot(across, across))) * (sway * along * along);
}
