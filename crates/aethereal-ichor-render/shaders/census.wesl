// The pass `Census`: whose the nearest surface is, which of its materials, and how much ink an edge of it
// takes. What the hand paints draws its own line (`beside`), and asks for none here.
import package::entity::{entity, rows};
import package::media::{is_by_hand, keyed, line_kept};
import package::paper::runs_out;
import package::scene::scene;
import package::vertex::{Between, Rest, between, dabbed};
import package::whose::whose;

// How much of a portrait's paint is kept there: all of it in an open scene.
fn kept_of(in: Between) -> f32 {
    if scene.mount.w <= 0.0 {
        return 1.0;
    }
    return runs_out(scene, in.clip.xy, (in.world.y - scene.foot.x) / scene.mount.w);
}

@vertex
fn census_vertex(rest: Rest) -> Between {
    return between(rest);
}

@fragment
fn census_fragment(in: Between, @builtin(front_facing) is_front: bool) -> @location(0) u32 {
    let row = rows[in.material];
    let dab = dabbed(in, is_front, 0.0);
    let by_hand = is_by_hand(row.medium);
    var line = 0.0;
    if !by_hand {
        line = dab.traits.x * line_kept(keyed(dab, row.medium));
    }
    let glows = by_hand && kept_of(in) >= 1.0;
    return whose(entity.number, in.material, glows, line);
}
