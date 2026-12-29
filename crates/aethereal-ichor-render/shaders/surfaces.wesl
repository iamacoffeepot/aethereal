// The pass `Surfaces`: solids and sheets, shaded. Its alpha is how much of a pixel nothing is drawn on: cleared to 1,
// and 0 where anything is. It reads what `Census` saw.
import aethereal_render::colour::encode;
import package::beside::{beside, is_hidden};
import package::entity::rows;
import package::media::{glimpsed, is_by_hand, reflected};
import package::paper::{paper, runs_out};
import package::pigment::decode;
import package::scene::scene;
import package::sitter::ALONE;
import package::vertex::{Between, Rest, between, dabbed};

@vertex
fn surface_vertex(rest: Rest) -> Between {
    return between(rest);
}

@fragment
fn surface_fragment(in: Between, @builtin(front_facing) is_front: bool) -> @location(0) vec4<f32> {
    let footprint = length(fwidth(in.rest.xyz));
    let row = rows[in.material];
    let dab = dabbed(in, is_front, footprint);
    var shown = vec3(0.0);
    if is_hidden(in.clip) {
        // Hair lies many deep, and what lies behind shows at a chink at the most.
        shown = glimpsed(dab, row);
    } else {
        var around = ALONE;
        if is_by_hand(row.medium) {
            around = beside(dab, row.medium, in.clip);
        }
        let light = reflected(dab, row, around);
        shown = min(light.body + light.shine, vec3(1.0)) + row.emission;
    }
    if scene.mount.w <= 0.0 {
        return vec4(shown, 0.0);
    }
    let kept = runs_out(scene, in.clip.xy, (in.world.y - scene.foot.x) / scene.mount.w);
    if kept >= 1.0 {
        return vec4(shown, 0.0);
    }
    // Thinned paint is mixed with the sheet as the two are seen, and not as light, which would leave it grey.
    let thinned = mix(encode(paper(scene, in.clip.xy)), encode(shown), kept);
    return vec4(decode(thinned), 0.0);
}
