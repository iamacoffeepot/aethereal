// Skin: a wash in shade, half-tone, and light that blooms where they meet, with a drying edge and the tooth of the
// paper, and under it the marks a sitter wears (ICDR-0004).
import package::entity::entity;
import package::lenses::thrown;
import package::pigment::laid;
import package::relight::{Holds, key_left, relit};
import package::scene::scene;
import package::sitter::{Sitter, parted};
import package::tattoo::{moled, tattooed};
import package::tooth::{bloomed, grained, sides};

// How much a plane of the face that faces `normal`, on the canvas, is raised or lowered in value as a painter would,
// for how far it is in light. One that faces the key keeps its light.
fn planed(normal: vec3<f32>, in_light: f32, faces_key: f32) -> f32 {
    let front = smoothstep(0.55, 0.92, -normal.z) * (1.0 - smoothstep(0.28, 0.65, abs(normal.x)));
    let crest = smoothstep(0.28, 0.74, normal.y);
    let wall = smoothstep(0.32, 0.76, abs(normal.x)) * smoothstep(-0.10, 0.60, 0.25 - normal.z);
    let side = smoothstep(0.74, 0.95, abs(normal.x));
    let under = smoothstep(0.24, 0.70, -normal.y);
    let lit = 0.058 * front + 0.072 * crest - 0.092 * wall - 0.085 * side - 0.108 * under;
    let shaded = 0.032 * front + 0.042 * crest - 0.048 * wall - 0.055 * side - 0.058 * under;
    let push = mix(shaded, lit, in_light);
    return select(push, push * (1.0 - smoothstep(0.15, 0.75, faces_key)), push < 0.0);
}

// Shade that is blush: where the light leaves her the blood shows, and the value only follows it down. `lit` is how
// much of the key the wash shows, and `umbra` how deep the place lies in a shadow on skin that faces the key.
fn blushed(on: Sitter, painted: vec3<f32>, lit: f32, umbra: f32, much: f32) -> vec3<f32> {
    let flush = entity.likeness.flush;
    let form = 1.0 - smoothstep(0.20, 0.64, lit);
    // Under the jaw the chin's shadow keeps its edge; on the face the hair and the nose throw thinner ones.
    let neck = smoothstep(1.050, 0.990, on.at.y) * smoothstep(-0.165, -0.115, on.at.z);
    let thrown = umbra * mix(0.26, 1.0, neck);
    let shade = max(form, thrown);
    var lab = painted;
    lab.x -= (0.052 * form * (1.0 - thrown) + mix(0.040, 0.100, neck) * thrown) * much;
    let blood = mix(vec2(0.057, 0.018), vec2(0.062, 0.018), neck);
    lab = vec3(lab.x, mix(lab.yz, blood, 0.85 * shade * much));
    // Blood is brightest along the turn itself.
    lab += vec3(0.0, 0.020, 0.008) * 4.0 * form * (1.0 - form) * (1.0 - neck) * much;
    if on.at.z >= -0.10 {
        return lab;
    }

    // The round of the cheek carries more blood than the jaw below it.
    let from_cheek = vec2((on.at.y - flush.x) / 0.042, (on.at.z + 0.175) / 0.050);
    lab += vec3(-0.006, 0.016, 0.004) * exp(-dot(from_cheek, from_cheek)) * form * much;
    // The rim of the socket over the lid, deeper toward the nose.
    let eye = entity.likeness.eye;
    let place = vec2(abs(on.at.x) - eye.x, on.at.y - eye.y) / eye.z;
    let over = (place.y - 0.40 + 0.42 * place.x * place.x) / 0.105;
    let inward = mix(1.0, 0.6, smoothstep(-0.3, 0.4, place.x));
    let rim = exp(-over * over) * smoothstep(0.78, 0.30, abs(place.x)) * inward;
    let from_lip = vec2(on.at.x / 0.030, (on.at.y - flush.y) / 0.0085);
    let under_lip = exp(-dot(from_lip, from_lip));
    return lab + vec3(-0.020, 0.017, 0.004) * max(rim, 1.2 * under_lip) * (1.0 - 0.6 * shade) * much;
}

// What frost and snow light leave on a face whose shade is blush: light thrown up at the jaw, a nipped nose with a
// pearl of light on it, and another in the groove of the lip.
fn nipped(on: Sitter, painted: vec3<f32>, lit: f32, much: f32) -> vec3<f32> {
    let flush = entity.likeness.flush;
    let low = smoothstep(1.130, 1.010, on.at.y) * smoothstep(0.930, 0.970, on.at.y);
    var lab = painted + vec3(0.024, -0.002, 0.003) * low * (1.0 - smoothstep(0.35, 0.80, lit)) * much;
    let on_nose = smoothstep(-0.268, -0.284, on.at.z) * much;
    let from_tip = vec2(on.at.x / 0.0210, (on.at.y - flush.z) / 0.0165);
    lab += vec3(-0.020, 0.054, 0.010) * exp(-dot(from_tip, from_tip)) * on_nose;
    let from_pearl = vec2((on.at.x - 0.0025) / 0.0036, (on.at.y - flush.w) / 0.0026);
    lab = mix(lab, vec3(0.940, 0.012, 0.018), 0.72 * exp(-dot(from_pearl, from_pearl)) * on_nose);
    let from_groove = vec2((on.at.x - 0.0010) / 0.0042, (on.at.y - entity.likeness.eye.w) / 0.0085);
    lab.x += 0.040 * exp(-dot(from_groove, from_groove)) * much;
    return lab;
}

public fn complexion(on: Sitter) -> vec3<f32> {
    let paint = on.paint;
    let open = on.open;
    let blush = entity.likeness.skin.y;
    let far = smoothstep(1.85, 3.65, on.away);
    // Lips are told by the makeup at each vertex, or by their redness where a sitter's vertices say nothing of it.
    let told = entity.likeness.skin.x;
    let makeup = clamp(on.over * 2.0 - 1.0, 0.0, 1.0);
    let pure = mix(smoothstep(0.40, 0.62, paint.x), 1.0 - 0.35 * makeup, told);
    let not_lip = mix(1.0 - smoothstep(0.048, 0.078, paint.y), 1.0 - makeup, told);
    let bare = pure * not_lip;
    // Shadows keep a deep skin's own warmth, and are a thinner and rosier wash on a fair one.
    let deep = told * (1.0 - smoothstep(0.58, 0.72, paint.x));
    let fair = told * smoothstep(0.74, 0.81, paint.x);
    let broad = smoothstep(0.24, 0.64, open) * (0.35 + 0.65 * not_lip);

    let gathers = select(clamp(on.gather, 0.45, 1.0), clamp(1.0 + (on.gather - 1.0) * mix(1.0, 1.30, far), 1.0, 2.25), on.gather >= 1.0);
    let focal = clamp((on.gather - 1.04) * 1.45, 0.0, 1.0);

    let normal = normalize(mix(on.normal, on.mass, 0.48));
    let plane = normalize(mix(on.canvas_normal, on.canvas_mass, 0.48));
    let faces_key = dot(normal, scene.key.xyz);
    let sun = max(faces_key, 0.0) * key_left(on.unshadowed);
    let around = 0.18 + 0.12 * (0.5 + 0.5 * normal.y) + 0.07 * smoothstep(0.15, 0.75, -normal.y);
    let part = parted(sun, around * mix(0.44, 1.0, open), 0.50);
    var value = mix(part.x, part.y, part.z);
    // Lips keep their painted inner gradient: a hard key would split them into two flat bands.
    value = mix(max(value, 0.52), value, not_lip);
    value = clamp(value + planed(plane, part.z, faces_key), 0.05, 0.96);
    let corner = smoothstep(0.14, 0.68, 1.0 - open);
    value = clamp(value - 0.24 * mix(0.30, 1.0, part.z) * value * corner, 0.04, 0.96);
    if abs(on.gather - 1.0) > 0.005 {
        let valley = smoothstep(0.92, 0.50, open) * max(gathers - 1.0, 0.0) * mix(0.12, 0.18, far);
        value = mix(value, 1.0 - clamp((1.0 - value) * gathers + valley, 0.0, 0.92), bare);
    }
    // A hard key runs the shadow of the nostrils down the groove of the lip, where it reads as a drip: the light that
    // the upper lip throws back opens it.
    let from_groove = vec2(on.at.x / 0.032, (on.at.y - entity.likeness.eye.w) / 0.021);
    let groove = exp(-dot(from_groove, from_groove)) * (1.0 - smoothstep(-0.18, -0.12, on.at.z));
    value = mix(value, max(value, 0.62), entity.likeness.skin.z * groove * not_lip);

    let laid_on = sides(plane);
    let even = mix(1.0, 0.35, blush);
    let flows = (bloomed(on.at, laid_on, 6.2, 223u) - 0.5) * 2.0;
    let blooms = (bloomed(on.at + vec3(1.9, -1.2, 2.3), laid_on, 11.2, 331u) - 0.5) * even;
    let tooth = grained(on.at, laid_on, 70.0, 503u) * 0.64 + grained(on.at, laid_on, 160.0, 607u) * 0.36 - 0.5;
    let wet = clamp(value + flows * mix(0.088, 0.105, far) * 0.32 * even * broad, 0.02, 0.99);

    // The colour in light, and the colour in shade.
    let lit_value = clamp(paint.x * 0.990 + 0.008, 0.16, 0.87);
    let cavity = smoothstep(0.068, 0.098, paint.y) * smoothstep(0.56, 0.38, paint.x) * mix(1.0, makeup, told);
    let depth = (mix(0.275, 0.315, far) + focal * mix(0.020, 0.050, far) - 0.045 * (deep + fair))
        * scene.shade_tint.w * mix(1.0, 0.66, blush);
    let shade_value = max(lit_value - depth * mix(0.55, 1.0, pure), 0.08);
    let warm = mix(vec2(0.007, 0.012), vec2(0.004, 0.004), told);
    let lit_hue = mix(paint.yz, paint.yz * 1.10 + warm, 0.50 * bare);
    // Lit skin all round throws its own warmth into the small shadows of lip, nose, and brow.
    let small = (1.0 - on.unshadowed) * smoothstep(0.10, 0.55, faces_key);
    let ahead = smoothstep(0.25, 0.60, -plane.z);
    let under = smoothstep(0.02, 0.45, -plane.y) * ahead;
    let hollow = smoothstep(0.90, 0.55, open) * ahead;
    let warmed = mix(vec2(0.054, 0.014), vec2(0.052, 0.020), blush);
    let mood_hue = mix(scene.shade_hues.xy, vec2(0.043, 0.025), blush);
    let shade_hue = mix(mood_hue, warmed, max(max(small, under), hollow) * 0.85);
    let shade = vec3(
        mix(shade_value, max(lit_value - 0.115, 0.31), cavity),
        mix(mix(paint.yz, shade_hue, mix(0.64, 0.74, far) * bare), vec2(0.078, 0.036), cavity * 0.85),
    );

    let stepped = 0.14 + 0.44 * smoothstep(0.18, 0.52, wet) + 0.40 * smoothstep(0.56, 0.72, wet);
    let pressed = 0.14 + 0.44 * smoothstep(0.23, 0.46, wet) + 0.42 * smoothstep(0.55, 0.69, wet);
    let washed = mix(wet, stepped, mix(0.38, 0.50, far) * broad * mix(1.0, 0.30, blush));
    let lit = mix(washed, mix(wet, pressed, mix(0.58, 0.70, far)), focal * bare);
    var lab = mix(shade, vec3(lit_value, lit_hue), lit);

    let half_tone = smoothstep(0.16, 0.46, wet) * (1.0 - smoothstep(0.60, 0.86, wet));
    lab += vec3(blooms * 0.016, (0.028 + 0.016 * blooms) * not_lip, (0.014 - 0.014 * blooms) * not_lip)
        * half_tone * pure * entity.likeness.skin.w;
    // Where a wash dried its pigment stands in a thin line.
    let from_ring = (wet - 0.64) / 0.050;
    let ring = exp(-from_ring * from_ring) * smoothstep(0.42, 0.78, wet) * broad * bare * (1.0 - blush);
    if ring > 0.01 {
        let broken = smoothstep(0.45, 0.80, bloomed(on.at + vec3(-2.1, 3.3, 0.7), laid_on, 9.0, 443u));
        lab += vec3(-0.018, 0.012, -0.008) * ring * broken;
    }
    let jaw = smoothstep(0.38, 0.74, -on.canvas_mass.y) * smoothstep(0.55, 0.82, open) * (1.0 - part.z) * bare;
    lab = mix(lab, vec3(min(lab.x + 0.072, lit_value - 0.09), shade_hue), jaw * 0.44);
    let grains = smoothstep(0.74, 0.18, wet);
    lab += vec3(0.032 + 0.034 * grains, -0.011 * grains * not_lip, 0.023 * grains * not_lip)
        * tooth * pure * mix(1.0, 0.45, blush);

    if blush > 0.0 {
        // A peach to rose glaze where cheek and nose turn from the eye gives soft planes their round.
        let graze = 1.0 - clamp(dot(normal, on.toward_eye), 0.0, 1.0);
        let turned = smoothstep(0.16, 0.44, graze) * (1.0 - smoothstep(0.44, 0.80, graze));
        let off = smoothstep(0.34, 0.86, graze);
        lab += (vec3(-0.010, 0.009, 0.010) * turned + vec3(-0.020, 0.010, 0.004) * off) * bare * blush;
        lab = blushed(on, lab, lit, (1.0 - on.unshadowed) * smoothstep(0.05, 0.40, faces_key), bare * blush);
    }
    lab = tattooed(on, lab, sides(on.canvas_normal), tooth, bare);
    if blush > 0.0 && on.at.z < -0.10 {
        lab = nipped(on, lab, lit, bare * blush);
    }
    lab = moled(on, lab, bare);
    let faces = smoothstep(0.05, 0.45, dot(on.normal, scene.key.xyz));
    let left = thrown(entity.lenses[0], on.world, faces) * thrown(entity.lenses[1], on.world, faces);
    return relit(on, normal, open, lit, laid(lab), Holds(0.0, 1.0, 0.65)) * left;
}
