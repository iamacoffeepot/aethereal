// A mood's light multiplied into finished paint, so that hues stay in their family and never turn to grey (ICDR-0004).
import package::entity::entity;
import package::pigment::luminance;
import package::scene::scene;
import package::sitter::Sitter;

// What of a medium the light treats apart: how far it holds on to its own colour, whether blood shows at the turn from
// light to shade, and how much of the rim light glows in its own colour.
public struct Holds {
    own: f32,
    blood: f32,
    rim: f32,
}

// How much of the key a place keeps, given what the mood leaves of it inside a cast shadow.
public fn key_left(unshadowed: f32) -> f32 {
    return mix(scene.key.w, 1.0, unshadowed);
}

// The key's colour at a height in the canvas's metres. A flame stands close by: what is farther above it gets less of it,
// and redder.
public fn key_at(height: f32) -> vec3<f32> {
    let above = max(height - 1.04, 0.0) * scene.rim_tint.w;
    return scene.key_tint.rgb * exp(-above * vec3(0.84, 1.0, 1.10));
}

// `paint` in the mood's light: `lit` is how much of the key it shows, from 0 to 1, on a surface facing `normal`.
public fn relit(on: Sitter, normal: vec3<f32>, open: f32, lit: f32, paint: vec3<f32>, holds: Holds) -> vec3<f32> {
    let key_tint = key_at(on.at.y);
    // Where shade is a blush it is lit off paper and by her own blood, and the sky's blue is kept from it.
    let blush = entity.likeness.skin.y * holds.blood;
    let shade_tint = mix(scene.shade_tint.rgb, luminance(scene.shade_tint.rgb) * vec3(1.062, 0.988, 0.962), blush);
    let fill_tint = mix(scene.fill_tint.rgb, luminance(scene.fill_tint.rgb) * vec3(1.050, 0.985, 0.960), blush);
    var light = mix(shade_tint, key_tint, smoothstep(0.05, 0.85, lit));
    light = mix(light, vec3(luminance(light)), holds.own);
    // Blood shows through where the light runs out, so the turn from warm to cool never passes through grey.
    let turn = 4.0 * lit * (1.0 - lit) * holds.blood * mix(1.0, 0.45, blush);
    var shown = paint * light * mix(vec3(1.0), vec3(1.10, 0.965, 0.94), turn);

    let opened = mix(0.35, 1.0, smoothstep(0.15, 0.75, open));
    let wrap = max((dot(normal, scene.fill.xyz) + 0.30) / 1.30, 0.0);
    shown += paint * fill_tint * (scene.fill.w * wrap * wrap * (1.0 - 0.80 * lit) * opened);

    // The rim grazes the turning edge from behind, and glows in the paint's own colour.
    let graze = 1.0 - clamp(dot(normal, on.toward_eye), 0.0, 1.0);
    let turned = smoothstep(0.42, 0.86, graze) * smoothstep(0.05, 0.60, dot(normal, scene.rim_toward.xyz)) * opened;
    let rim = max(turned * 0.75, on.beside.rim);
    let glow = mix(vec3(0.34), on.own / max(luminance(on.own), 0.02) * 0.34, holds.rim);
    shown = mix(shown, scene.rim_tint.rgb * glow * 1.35, clamp(scene.rim_toward.w * rim, 0.0, 0.88));
    return max(shown, vec3(0.004));
}
