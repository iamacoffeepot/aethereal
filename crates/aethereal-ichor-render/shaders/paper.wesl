// The sheet it is all painted on: cotton paper with a wash of two pigments that pools, blooms, and settles in the
// tooth, a deckled margin where the brush stopped short of the edge, and where a portrait's paint runs out
// (ICDR-0004).
import package::pigment::laid;
import package::scene::Scene;
import package::tooth::{cell, clouds, flat_noise};

// Places on the sheet are in heights of the picture, from its upper left corner.
fn tooth(at: vec2<f32>) -> f32 {
    let bend = vec2(flat_noise(at * 41.0, 901u), flat_noise(at * 41.0 + vec2(7.3, 2.9), 907u)) * 1.7;
    return flat_noise(at * 128.0 + bend, 911u) * 0.36 + flat_noise(at * 205.0 - bend, 919u) * 0.38
        + flat_noise(at * 330.0 + bend, 929u) * 0.26;
}

// Drops of masking fluid lifted off a night wash: one candidate a cell, few of them kept, and no two alike.
fn stars(at: vec2<f32>, cells: f32, largest: f32, seed: u32) -> f32 {
    let kept = 0.34;
    let corner = floor(at * cells);
    let place = vec2<i32>(corner);
    let roll = cell(place, seed);
    if roll > kept {
        return 0.0;
    }
    let middle = (corner + 0.2 + 0.6 * vec2(cell(place, seed + 1u), cell(place, seed + 2u))) / cells;
    let size = largest * mix(0.30, 1.0, roll / kept * roll / kept);
    let away = distance(at, middle) * (1.0 + 0.35 * (flat_noise(at * 420.0, seed + 3u) - 0.5));
    let halo = exp(-away * away / (size * size * 22.0)) * 0.22 * smoothstep(0.45, 0.9, size / largest);
    return max(1.0 - smoothstep(size * 0.62, size * 1.05, away), halo);
}

// What is at `pixel`, as light. While a mood turns one sheet fades into another, as a wash cannot be moved.
public fn paper(scene: Scene, pixel: vec2<f32>) -> vec3<f32> {
    var shown = vec3(0.0);
    for (var each = 0; each < 4; each += 1) {
        if scene.sheets[each] > 0.0 {
            shown += scene.sheets[each] * painted_sheet(scene, pixel, f32(each + 1));
        }
    }
    return shown;
}

// The sheet of that `number` at `pixel`: each has blots of its own.
fn painted_sheet(scene: Scene, pixel: vec2<f32>, number: f32) -> vec3<f32> {
    let at = pixel / scene.viewport.y;
    let wide = scene.viewport.x / scene.viewport.y;
    // A portrait's wash is laid about her head, and an open scene's about the middle of the picture.
    let is_portrait = scene.mount.w > 0.0;
    var head = vec2(0.5 * wide, 0.42);
    if is_portrait {
        let clip = scene.clip_from_world * vec4(scene.mount.xyz, 1.0);
        head = vec2((clip.x / clip.w * 0.5 + 0.5) * wide, 0.5 - 0.5 * clip.y / clip.w);
    }
    let off_head = at - head;
    let grain = tooth(at);
    let relief = grain - tooth(at + vec2(0.0013, 0.0016));

    let sheet = at + vec2(3.71, 5.13) * number;
    let warp = vec2(clouds(sheet * 2.3, 701u), clouds(sheet * 2.3 + vec2(4.1, 9.2), 709u)) - 0.5;
    let flow = clouds((sheet + warp * 0.42) * vec2(1.7, 2.4), 719u);
    let pool = smoothstep(0.34, 0.68, flow + (0.42 - at.y) * 0.22);
    var density = mix(0.62, 1.12, pool);
    // A second wash laid over the first when dry keeps a hard, darker lip where its puddle stood.
    let front = clouds((sheet + warp * 0.70) * 2.9 + vec2(11.0, 3.0), 727u) - 0.53;
    density += 0.10 * smoothstep(-0.004, 0.012, front) + 0.13 * exp(-front * front / 0.00009);
    let squeezed = off_head * vec2(1.0, 0.82);
    let halo = select(0.0, exp(-dot(squeezed, squeezed) / 0.115), is_portrait);
    density *= 1.0 - scene.glow_place.z * halo;
    let off_glow = off_head - scene.glow_place.xy + warp * 0.10;
    let glow = exp(-dot(off_glow, off_glow) / max(scene.glow.w * scene.glow.w, 0.0001));

    let to_edge = min(min(at.x, wide - at.x), min(at.y, 1.0 - at.y));
    let ragged = (clouds(sheet * 5.0, 733u) - 0.5) * 0.030 + (grain - 0.5) * 0.007;
    let margin = to_edge - 0.022 + ragged;
    let washed = smoothstep(-0.0025, 0.0035, margin);
    density = (density + 0.20 * exp(-margin * margin / 0.00005)) * washed;
    // Pigment settles in the pits of the sheet.
    density *= 1.0 + scene.wash_pool.w * (0.5 - grain) * 1.5;
    density = max(density * scene.wash_thin.w, 0.0);

    let stain = mix(mix(scene.wash_thin.rgb, scene.wash_pool.rgb, pool * (1.0 - 0.55 * halo)), scene.glow.rgb, glow);
    var shown = scene.paper.rgb * exp(log(max(stain, vec3(0.003))) * density);
    if scene.glow_place.w > 0.0 {
        let sky = washed * (1.0 - smoothstep(0.46, 0.80, at.y)) * (1.0 - 0.7 * glow) * scene.glow_place.w;
        let left = max(stars(at, 9.0, 0.0042, 941u), stars(at, 27.0, 0.0021, 953u));
        shown = mix(shown, mix(scene.glow.rgb, scene.paper.rgb, smoothstep(0.20, 0.60, left)), left * sky);
    }
    return clamp(shown * (1.0 + scene.paper.w * relief * 0.42), vec3(0.0), vec3(1.0));
}

// The shade painted across the white chinks among the tips of hair on a shoulder.
public fn chink(scene: Scene) -> vec3<f32> {
    return laid(vec3(0.33, vec2(0.040, 0.012) + scene.shade_hues.zw * 0.4));
}

// How much of a portrait's paint is kept at `pixel`, `above` metres of her canvas over where it runs out: full paint
// ends in dry-brushed lobes, and below it a thinned wash of the same colour bleeds away to nothing.
public fn runs_out(scene: Scene, pixel: vec2<f32>, above: f32) -> f32 {
    if above > 0.32 {
        return 1.0;
    }
    let at = pixel / scene.viewport.y;
    let grain = (tooth(at) - 0.5) * 0.045;
    var wave = 0.0;
    for (var each = 0; each < 4; each += 1) {
        if scene.sheets[each] > 0.0 {
            wave += scene.sheets[each] * clouds(vec2(at.x * 6.5, 0.37 + 2.9 * f32(each + 1)), 761u);
        }
    }
    let lobes = (wave - 0.5) * 0.46;
    let runs = (flat_noise(vec2(at.x * 19.0, 0.71), 769u) - 0.5) * 0.10;
    let bleed = smoothstep(-0.17, 0.02, above + lobes * 0.6 + runs + grain) * smoothstep(0.02, 0.09, above + 0.19);
    return max(smoothstep(-0.032, 0.030, above + lobes + grain), 0.55 * bleed * bleed);
}
