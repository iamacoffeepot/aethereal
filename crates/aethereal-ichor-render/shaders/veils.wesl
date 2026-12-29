// The pass `Veils`: each veil's colour by its optical depth, and that depth, added up (ICDR-0001). Glass that the hand
// paints tints what is behind it, so it reads that (ICDR-0004).
import package::entity::{entity, medium_of, rows};
import package::glass::{Pane, as_veil, seen_through};
import package::media::{GLASS, IRIS, reflected};
import package::scene::scene;
import package::sitter::{ALONE, on_canvas};
import package::vertex::{Between, Rest, between, dabbed};

@group(0) @binding(0) var inked: texture_2d<f32>;
@group(0) @binding(1) var census: texture_2d<u32>;

@vertex
fn veil_vertex(rest: Rest) -> Between {
    return between(rest);
}

// A lens there, that lets `glass` through.
fn tinted(in: Between, glass: vec3<f32>, at: vec2<f32>, pixel: f32) -> vec4<f32> {
    let place = vec2<i32>(in.clip.xy);
    let worn = on_canvas(in.rest.xyz, entity.likeness.canvas);
    let pane = Pane(
        at,
        normalize(in.normal),
        normalize(in.flow),
        normalize(scene.eye.xyz - in.world),
        pixel,
        select(0.0, 5.7, worn.x > 0.0),
        worn.y,
    );
    let behind = textureLoad(inked, place, 0).rgb;
    let is_eye = medium_of(textureLoad(census, place, 0).x) == IRIS;
    return as_veil(behind, seen_through(pane, glass, behind, is_eye));
}

@fragment
fn veil_fragment(in: Between, @builtin(front_facing) is_front: bool) -> @location(0) vec4<f32> {
    let footprint = length(fwidth(in.rest.xyz));
    let row = rows[in.material];
    // How far across and up a lens it is.
    let pane = vec2(in.rest.w, in.traits_along.w) * 2.0 - 1.0;
    let pixel = min(length(dpdx(pane)), length(dpdy(pane)));
    if row.medium == GLASS {
        return tinted(in, row.base, pane, pixel);
    }
    let dab = dabbed(in, is_front, footprint);
    // Seen aslant, there is more of it to look through.
    let faces = max(dot(dab.normal, normalize(scene.eye.xyz - in.world)), 0.2);
    let face_on = -log(1.0 - min(row.cover, 1023.0 / 1024.0));
    let depth = min(face_on / faces, log(1024.0));
    // `Compose` lets `1 - exp(-depth)` of a veil's colour show. What shines off its surface is divided by that first, so
    // that clear glass has the highlight opaque glass has.
    let whole = select(1.0, depth / (1.0 - exp(-depth)), depth > 0.0001);
    let light = reflected(dab, row, ALONE);
    return vec4((light.body + row.emission) * depth + light.shine * whole, depth);
}
