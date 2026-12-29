// Hair, in calm planes that group its locks, with coloured pencil laid along the strands (ICDR-0004).
import package::entity::entity;
import package::pigment::laid;
import package::relight::{Holds, key_left, relit};
import package::scene::scene;
import package::sitter::{Sitter, parted};
import package::tooth::{bloomed, flat_noise, grained, sides};

// White hair as white cloth is painted: bare paper for the crescent of the crown that faces the key, and all else
// glazed, pearl where it is lit and periwinkle where the head turns away and in the hollows. The pigment, and how much
// of the key it shows.
fn snowy(on: Sitter, normal: vec3<f32>, laid_on: vec3<f32>, ball_key: f32) -> vec4<f32> {
    let far = smoothstep(1.85, 3.65, on.away);
    let wander = bloomed(on.at + vec3(0.7, -1.4, 2.1), laid_on, 5.5, 787u) - 0.5;
    let turn = mix(ball_key, dot(normal, scene.key.xyz), 0.34) + 0.26 * wander;
    let open = mix(0.40, 1.0, on.unshadowed);
    let hollow = smoothstep(0.66, 0.24, on.open) * (1.0 - 0.75 * smoothstep(0.70, 0.92, on.canvas_ball.y));
    // On the far side the sky still finds the planes that look up, and the paper throws some warmth back at the nape.
    let bounce = 0.42 * smoothstep(0.05, 0.75, normal.y)
        + 0.24 * smoothstep(0.10, 0.80, on.canvas_ball.z) * smoothstep(0.35, 0.75, on.open);
    let day = max(smoothstep(0.00, 0.72, turn) * open, bounce) * (1.0 - 0.65 * hollow);
    let reserve = smoothstep(0.80, 0.95, turn + 0.55 * (on.paint.x - 0.74)) * smoothstep(0.55, 0.95, open) * (1.0 - hollow);
    let low = smoothstep(1.19, 1.00, on.at.y) * smoothstep(-0.16, 0.04, on.at.z);
    let depth = clamp(0.85 * hollow + 0.42 * low * (1.0 - day) + 0.38 * on.beside.beneath, 0.0, 0.92);

    var lab = mix(vec3(0.680, 0.010, -0.015), vec3(0.812, 0.005, 0.026), day);
    lab.y += 0.014 * day * (1.0 - day) * 4.0;
    lab = mix(lab, vec3(0.550, 0.016, -0.030), depth);
    // Each lock keeps its own value, more of it in the shade.
    lab.x += (on.paint.x - 0.74) * mix(0.85, 0.70, day);
    lab = mix(lab, vec3(0.955, 0.000, 0.010), 0.90 * reserve);
    // The outline turns into a cool half-tone, so that lit white still ends against cream paper.
    let graze = 1.0 - clamp(dot(on.mass, on.toward_eye), 0.0, 1.0);
    lab = mix(lab, vec3(0.660, 0.011, -0.018), 0.46 * smoothstep(0.52, 0.95, graze) * (1.0 - 0.5 * reserve));
    if on.has_flow {
        let way = normalize(on.canvas_flow - on.canvas_normal * dot(on.canvas_flow, on.canvas_normal));
        let off = on.at - vec3(0.0, 1.22, 0.0);
        let across = dot(off, normalize(cross(on.canvas_normal, way))) * 44.0;
        let along = dot(off, way) * 4.4;
        let strand = flat_noise(vec2(across, along), 419u) * 0.66
            + flat_noise(vec2(across * 2.2 + 4.3, along * 1.3), 421u) * 0.34;
        // A few lavender pencil lines, never on the bare paper.
        let line = smoothstep(0.42, 0.22, strand) * (1.0 - reserve) * mix(1.0, 0.55, far);
        lab += vec3(-0.085, 0.004, -0.014) * line + vec3(0.040, 0.0, 0.0) * (strand - 0.5);
    }
    // Slate tips are dragged on with a dry brush, so that white shows between its hairs.
    let slate = smoothstep(-0.004, -0.032, on.paint.z);
    if slate > 0.01 {
        let hairs = grained(on.at * vec3(1.0, 0.16, 1.0), laid_on, 120.0, 797u);
        let dry = slate * mix(0.45, 1.0, smoothstep(0.36, 0.60, hairs + 0.30 * (slate - 0.5)));
        lab = mix(lab, vec3(lab.x - 0.140, 0.007, 0.010), 0.80 * dry);
    }
    lab.x = clamp(lab.x + (grained(on.at, laid_on, 84.0, 503u) - 0.5) * 0.020, 0.30, 0.965);
    return vec4(lab, clamp(max(day, reserve), 0.0, 1.0));
}

// Pale hair on cream paper, told by its shade alone: the head is one ball in three washes, ivory for the crown where
// the key falls, dove-grey round the turn, and slate under the locks and in the nape. As `snowy`.
fn dovelike(on: Sitter, ball_key: f32, broad: f32, value: f32, curtain: f32) -> vec4<f32> {
    let turned = 1.0 - smoothstep(-0.02, 0.60, dot(on.ball, on.toward_eye));
    let nape = smoothstep(1.13, 0.97, on.at.y) * smoothstep(-0.06, 0.10, on.at.z);
    let folds = 0.20 * nape + 0.24 * curtain + 0.14 * on.beside.beneath;
    let key = ball_key + 1.4 * broad + 0.34 * (value - 0.55) - folds;
    let dove = smoothstep(-0.30, 0.14, key - 0.10 * turned);
    let ivory = smoothstep(0.54, 0.82, key - 0.55 * turned) * smoothstep(0.18, 0.55, value)
        * smoothstep(1.27, 1.44, on.at.y + 0.5 * broad);
    let grey = mix(vec3(0.675, 0.002, 0.000), vec3(0.692, 0.005, 0.016), smoothstep(0.02, 0.56, key));
    // The turning edge stays a wash darker than the sheet, on the lit side too.
    let edge = vec3(0.095, 0.0, 0.006) * turned;
    let washed = mix(mix(vec3(0.505, 0.010, -0.015), grey - edge, dove), vec3(0.872, 0.003, 0.034), ivory);
    // The locks keep their own drawing within each wash.
    let own = clamp(on.paint.x - 0.690, -0.20, 0.14);
    let drawn = clamp(washed.x + own * mix(0.72, 0.80, ivory), 0.30, 0.89);
    return vec4(
        drawn,
        washed.yz + 0.30 * (on.paint.yz - vec2(0.005, 0.030)),
        clamp(0.16 + 0.32 * dove + 0.42 * ivory, 0.0, 1.0),
    );
}

// Ink-black hair as water carries it: broad transparent washes of Prussian blue, Payne's grey, and a warm plum that run
// down the strands and leave paler paper between them. `much` is how far the hair is of that kind.
fn inky(on: Sitter, laid_on: vec3<f32>, painted: vec3<f32>, value: f32, much: f32) -> vec3<f32> {
    let fall = on.at * vec3(1.25, 0.42, 1.25);
    let one = bloomed(fall + vec3(3.1, 0.7, -1.9), laid_on, 9.0, 761u);
    let other = bloomed(fall + vec3(-2.3, 4.1, 0.6), laid_on, 7.0, 787u);
    let prussian = smoothstep(0.47, 0.60, one);
    let plum = smoothstep(0.52, 0.64, other) * (1.0 - 0.75 * prussian);
    let payne = max(1.0 - prussian - plum, 0.0);
    let hue = prussian * vec2(-0.013, -0.036) + plum * vec2(0.018, -0.013) + payne * vec2(-0.003, -0.015);
    let open = smoothstep(0.18, 0.62, on.open);
    let raised = (0.026 * prussian - 0.004 * payne + 0.012 * plum) * mix(0.6, 1.0, value);
    var lab = vec3(painted.x + raised, mix(painted.yz, hue, 0.74 * much));
    // Where the locks turn to the sky the wash is thin, in dry-brushed patches and not in a band.
    let strands = grained(on.at * vec3(1.0, 0.10, 1.0), laid_on, 74.0, 769u);
    let dry = smoothstep(0.40, 0.66, strands) * smoothstep(0.44, 0.60, other)
        * smoothstep(0.22, 0.62, on.canvas_ball.y) * value;
    lab += vec3(0.075, 0.000, -0.004) * dry * open * much;
    // The paper behind throws indigo and violet into the back of the head, most of it from below.
    let rear = smoothstep(-0.05, 0.55, on.canvas_ball.z) * mix(1.0, 0.45, smoothstep(-0.25, 0.60, on.canvas_ball.y));
    let away = clamp(1.0 - dot(on.normal, on.toward_eye), 0.0, 1.0);
    let thrown = vec3(0.078, 0.013, -0.010) * rear * (1.0 - 0.75 * value) + vec3(0.046, 0.007, -0.008) * away * away;
    return lab + thrown * open * much;
}

public fn mane(on: Sitter) -> vec3<f32> {
    let paint = on.paint;
    let open = on.open;
    let far = smoothstep(1.85, 3.65, on.away);
    let normal = on.normal;
    let laid_on = sides(on.canvas_normal);
    let near = 1.0 - smoothstep(3.8, 12.0, on.away);

    // Hair says what it is: a brow from a quarter, a lock from seven tenths. What says nothing is a lock on whoever's
    // locks keep their own hue, and is told by its lightness on anyone else.
    let is_lock = on.over > 0.7 || (on.over <= 0.25 && entity.likeness.hair.x > 0.5);
    let is_brow = on.over > 0.25 && !is_lock;
    let pale = smoothstep(0.32, 0.40, paint.x);
    let own_hue = select(select(0.0, entity.likeness.hair.y, is_brow), entity.likeness.hair.x, is_lock);
    let lock = select(select(pale, pale * (1.0 - own_hue), is_brow), 1.0, is_lock);
    // A brow that has not its own hue has no strands drawn on it.
    let is_drawn = on.has_flow && !is_brow;

    let sun = max(dot(normal, scene.key.xyz), 0.0) * key_left(on.unshadowed);
    let part = parted(sun, (0.18 + 0.12 * (0.5 + 0.5 * normal.y)) * mix(0.30, 1.0, open), 0.43);
    let ball_key = dot(on.ball, scene.key.xyz);
    if is_lock && entity.likeness.hair.w > 0.0 {
        let snow = snowy(on, normal, laid_on, ball_key);
        return relit(on, normal, open, snow.w, laid(snow.xyz), Holds(0.0, 0.0, 0.72));
    }

    // The head is one ball, so its far side falls away as a whole and not lock by lock.
    let front = smoothstep(0.18, -0.18, on.canvas_ball.z);
    let shaded = smoothstep(0.22, -0.44, ball_key) * mix(0.40, 1.0, front) * lock;
    let bounce = smoothstep(0.05, 0.75, on.canvas_ball.z) * smoothstep(0.28, 0.72, open) * 0.14 * lock;
    let mass = on.canvas_mass;
    let crown = smoothstep(0.24, 0.68, mass.y);
    let side = smoothstep(0.42, 0.82, abs(mass.x)) * (1.0 - crown * 0.55);
    let under = smoothstep(0.18, 0.64, -mass.y);
    let curtain = smoothstep(0.68, 0.20, open);
    let broad = (bloomed(on.at, laid_on, 4.6, 353u) - 0.5) * 0.075;
    let plane = clamp(
        mix(part.x, part.y, part.z) + 0.14 * crown + bounce - 0.09 * side - 0.14 * under - 0.22 * curtain
            - 0.22 * shaded - 0.12 * on.beside.beneath + broad,
        0.05,
        0.97,
    );
    let stepped = 0.12 + 0.44 * smoothstep(0.22, 0.44, plane) + 0.44 * smoothstep(0.55, 0.74, plane);
    var value = mix(plane, stepped, mix(0.54, 0.68, far));

    // Far off and in shade the locks draw together into one colour.
    let calm = clamp(0.26 * far + 0.28 * smoothstep(0.50, 0.20, value), 0.0, 0.46) * lock * (1.0 - own_hue);
    let base = mix(paint, vec3(0.525, 0.064, 0.100), calm);
    let lit_value = clamp(base.x * 1.07 + 0.056, 0.17, 0.88);
    // Dark hair has little room under its lit tone: a nearer shadow keeps its locks apart, and ink-black its form.
    let dark = f32(is_lock) * (1.0 - smoothstep(0.36, 0.58, lit_value));
    let shade_value = max(lit_value - mix(0.275, 0.200, own_hue) + 0.065 * dark, mix(0.110, 0.140, own_hue) + 0.030 * dark);
    let lit_hue = base.yz + mix(vec2(0.010, 0.022), vec2(0.004, 0.008), own_hue);
    let shade_hue = mix(base.yz * 0.80, scene.shade_hues.zw, 0.56);
    var lab = mix(vec3(shade_value, shade_hue), vec3(lit_value, lit_hue), value);
    if is_lock && entity.likeness.hair.z > 0.0 {
        let dove = dovelike(on, ball_key, broad, value, curtain);
        lab = dove.xyz;
        value = dove.w;
    }
    // A warm roll along the turn of the half-tone.
    let turn = smoothstep(0.20, 0.48, plane) * (1.0 - smoothstep(0.58, 0.84, plane));
    lab += vec3(0.0, 0.018, 0.014) * turn * mix(1.0, 0.40, own_hue);

    var sheen = 0.0;
    let gate = smoothstep(0.30, 0.66, value) * lock;
    if is_drawn && (gate > 0.02 || is_lock) {
        let way = normalize(on.canvas_flow - on.canvas_normal * dot(on.canvas_flow, on.canvas_normal));
        let off = select(on.at, on.at - vec3(0.0, 1.22, 0.0), is_lock);
        let across = dot(off, normalize(cross(on.canvas_normal, way))) * 42.0;
        let along = dot(off, way) * 4.8;
        let strand = flat_noise(vec2(across, along), 419u) * 0.68
            + flat_noise(vec2(across * 2.1 + 4.3, along * 1.3), 421u) * 0.32;
        lab.x = clamp(lab.x + (strand - 0.5) * 0.044 * near * gate, 0.08, 0.89);
        // Dark locks are drawn in the shade too, thinner.
        lab.x = clamp(lab.x + (strand - 0.42) * 0.105 * near * f32(is_lock) * (1.0 - gate), 0.08, 0.89);
        let crowned = smoothstep(0.48, 0.82, value) * smoothstep(0.46, 0.84, strand) * gate;
        if crowned > 0.01 {
            let spot = smoothstep(0.34, 0.72, bloomed(on.at + vec3(1.3, 2.9, -0.7), laid_on, 8.5, 751u));
            lab.x = min(lab.x + 0.084 * crowned * spot, 0.89);
            lab.z += 0.014 * crowned * spot * mix(1.0, 0.35, own_hue);
        }
        let leaning = dot(normalize(on.flow - normal * dot(on.flow, normal)), normalize(on.toward_eye + scene.key.xyz));
        let band = pow(max(1.0 - leaning * leaning, 0.0), 3.5);
        sheen = smoothstep(0.80, 0.93, band) * smoothstep(0.10, 0.54, dot(normal, scene.key.xyz))
            * (1.0 - 0.55 * shaded) * near * gate;
    }

    let ink = f32(is_lock) * (1.0 - smoothstep(0.52, 0.68, lit_value)) * (1.0 - smoothstep(-0.022, -0.016, paint.z));
    if ink > 0.01 {
        lab = inky(on, laid_on, lab, value, ink);
    }
    lab.x = clamp(lab.x + (grained(on.at, laid_on, 84.0, 503u) - 0.5) * 0.022, 0.08, 0.90);
    var shown = laid(lab);
    if sheen > 0.01 {
        let shine = vec3(min(lit_value + 0.14, 0.89), base.yz + mix(vec2(0.010, 0.020), vec2(0.002, 0.006), own_hue));
        shown = mix(shown, laid(shine), sheen * 0.30 * (1.0 - 0.80 * ink));
    }
    return relit(on, normal, open, value, shown, Holds(0.0, 0.0, 0.72));
}
