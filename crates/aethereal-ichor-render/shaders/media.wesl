// What each medium makes of the light: a branch each (ICDR-0004). What a sitter is made of and wears,
// skin, hair, eyes, cloth, brass, and enamel, is painted by the hand's own modules (ICDR-0004).
import aethereal_render::colour::from_oklab;
import package::brush::{grain, pools, streaks};
import package::complexion::complexion;
import package::entity::{Row, entity};
import package::fibre::fibre;
import package::indirect::indirect;
import package::iris::iris;
import package::light::{beside_soles, glows, grazing, softly_unshadowed, turned, unshadowed};
import package::mane::mane;
import package::pigment::{finished, laid, to_oklab};
import package::points::{RestPoint, WorldPoint};
import package::line::lined;
import package::scene::scene;
import package::sitter::{Beside, Sitter, about, on_canvas};
import package::trinket::{brass, enamel};
import package::vertex::balled;

// The mediums, as `Medium::code` numbers them.
const SKIN: u32 = 0;
const IRIS: u32 = 1;
const HAIR: u32 = 2;
const CLOTH: u32 = 3;
const BRASS: u32 = 4;
const ENAMEL: u32 = 5;
const STONE: u32 = 6;
const BARK: u32 = 7;
const FOLIAGE: u32 = 8;
const GLOSS: u32 = 9;
const INK: u32 = 10;
// A lens of the hand's, which `veils` paints. On what is no veil it is as `GLOSS` is.
const GLASS: u32 = 11;

// A place on a surface, and all that its paint is worked out from.
public struct Dab {
    rest: RestPoint,
    world: WorldPoint,
    // Toward the eye's side, in the world.
    normal: vec3<f32>,
    // Of the broad form beneath.
    mass_normal: vec3<f32>,
    flow: vec3<f32>,
    rest_normal: vec3<f32>,
    rest_flow: vec3<f32>,
    // Of its ink, its crest, and its crevice, from 0 to 1.
    traits: vec3<f32>,
    // In Oklab, and how much of its material's own colour it covers.
    pigment: vec4<f32>,
    // How far across its ribbon it is, and how far from root to tip. The first is 0 on a solid.
    strand: vec2<f32>,
    // How many metres a pixel covers.
    footprint: f32,
    // From the middle of a sitter's head, which is taken for a ball, in the world.
    ball: vec3<f32>,
    // How far shade gathers there, and how far it is made up.
    wash: vec2<f32>,
    // The colour of its line, in Oklab.
    ink: vec3<f32>,
    rest_mass: vec3<f32>,
}

// Whether the hand paints it, in a mood's own lights, and draws its line itself.
public fn is_by_hand(medium: u32) -> bool {
    return medium <= ENAMEL;
}

// Shaped by the broad form or by the surface itself, as its medium is painted.
fn modelled(dab: Dab, medium: u32) -> vec3<f32> {
    var broad = 0.0;
    switch medium {
        case STONE, BARK: { broad = 0.7; }
        case FOLIAGE: { broad = 0.55; }
        default: {}
    }
    let mixed = mix(dab.normal, dab.mass_normal, broad);
    return select(dab.normal, normalize(mixed), dot(mixed, mixed) > 0.01);
}

// How much of the key light reaches a dab, from 0 to 1.
public fn keyed(dab: Dab, medium: u32) -> f32 {
    let normal = modelled(dab, medium);
    let falls = turned(normal);
    if falls <= 0.0 {
        return 0.0;
    }
    return falls * unshadowed(dab.world, dab.normal);
}

// How much of its line a dab keeps: all of it in shadow, and none in full light.
public fn line_kept(key: f32) -> f32 {
    return max(1.0 - key, 0.0);
}

// Its colour before any light.
fn painted(dab: Dab, row: Row) -> vec3<f32> {
    return mix(row.base, clamp(from_oklab(dab.pigment.xyz), vec3(0.0), vec3(1.0)), dab.pigment.a);
}

// What a dab sends to the eye by reflection, each channel of each at most 1: `body` by its paint, and `shine` off its
// surface. A veil's paint is as thin as the veil is, and its surface is not (`veils`).
public struct Reflected {
    body: vec3<f32>,
    shine: vec3<f32>,
}

// `dab` as the hand's modules ask for it.
public fn sitting(dab: Dab, row: Row, beside: Beside) -> Sitter {
    let canvas = entity.likeness.canvas;
    let at = on_canvas(dab.rest.at, canvas);
    let toward_eye = scene.eye.xyz - dab.world.at;
    let away = length(toward_eye);
    let own = max(painted(dab, row), vec3(0.012));
    // What faces well away from the key is dark by its own form, and is not asked about.
    var lit = 1.0;
    if dot(dab.mass_normal, scene.key_toward.xyz) > -0.18 {
        lit = softly_unshadowed(dab.world, dab.normal, scene.key_tint.w, canvas.w);
    }
    return Sitter(
        at,
        away / canvas.w,
        dab.normal,
        dab.mass_normal,
        dab.flow,
        about(dab.rest_normal),
        about(dab.rest_mass),
        about(dab.rest_flow),
        dot(dab.rest_flow, dab.rest_flow) > 0.25,
        dab.ball,
        normalize(balled(at)),
        dab.world.at,
        toward_eye / away,
        to_oklab(own),
        own,
        1.0 - dab.traits.z,
        dab.wash.x * 2.0,
        dab.wash.y,
        lit,
        beside,
    );
}

// What the hand paints of a sitter there, finished, with the line that its edge takes.
fn by_hand(dab: Dab, row: Row, beside: Beside) -> vec3<f32> {
    let on = sitting(dab, row, beside);
    var paint = vec3(0.0);
    switch row.medium {
        case SKIN: { paint = complexion(on); }
        case HAIR: { paint = mane(on); }
        case IRIS: { paint = iris(on); }
        case BRASS: { paint = brass(on); }
        case ENAMEL: { paint = enamel(on); }
        default: { paint = fibre(on); }
    }
    paint += on.own * glows(dab.world, dab.normal);
    return finished(lined(on, paint, dab.ink), on.own);
}

// `dab` where it is all but hidden: its own pigment in the shade of what lies over it, and nothing looked up.
public fn glimpsed(dab: Dab, row: Row) -> vec3<f32> {
    let own = max(painted(dab, row), vec3(0.012));
    if !is_by_hand(row.medium) {
        let around = vec3(scene.around_red.w, scene.around_green.w, scene.around_blue.w);
        return scene.floor.rgb + min(own * around, vec3(1.0)) * (vec3(1.0) - scene.floor.rgb);
    }
    let lab = to_oklab(own);
    let hue = select(scene.shade_hues.zw, scene.shade_hues.xy, row.medium == SKIN);
    let shade = laid(vec3(max(lab.x - 0.20, 0.14), mix(lab.yz, hue, 0.52)));
    return finished(shade * scene.shade_tint.rgb, own);
}

public fn reflected(dab: Dab, row: Row, beside: Beside) -> Reflected {
    if is_by_hand(row.medium) {
        return Reflected(by_hand(dab, row, beside), vec3(0.0));
    }

    let normal = modelled(dab, row.medium);
    let key = keyed(dab, row.medium);
    let toward_eye = normalize(scene.eye.xyz - dab.world.at);
    let half_way = normalize(toward_eye + scene.key_toward.xyz);

    var colour = painted(dab, row);
    var lit = key;
    var shine = vec3(0.0);
    let pooled = pools(dab.rest, dab.footprint);
    let settled = grain(dab.rest, dab.footprint);
    let crest = dab.traits.y;
    let crevice = dab.traits.z;

    switch row.medium {
        case STONE: {
            colour *= 1.0 + 0.12 * pooled + 0.05 * streaks(dab.rest, dab.rest_flow, dab.footprint);
        }
        case BARK: {
            colour *= 1.0 + 0.20 * streaks(dab.rest, dab.rest_flow, dab.footprint) + 0.06 * pooled;
        }
        case FOLIAGE: {
            // Leaves let light through from behind.
            let behind = smoothstep(-0.2, 0.9, dot(-normal, scene.key_toward.xyz));
            colour = mix(colour, colour * vec3(1.15, 1.10, 0.62), 0.6 * behind);
            lit = max(lit, 0.5 * behind);
            colour *= 1.0 + 0.10 * pooled;
        }
        case GLOSS, GLASS: {
            let sharpness = mix(600.0, 24.0, row.roughness);
            let highlight = pow(max(dot(dab.normal, half_way), 0.0), sharpness);
            let graze = pow(max(1.0 - max(dot(dab.normal, toward_eye), 0.0), 0.0), 5.0);
            let mirrored = reflect(-toward_eye, dab.normal);
            shine = scene.key_colour.rgb * highlight * key + indirect(dab.world, mirrored) * (0.08 + 0.7 * graze);
        }
        default: {
            // Wet ink: a dark glaze that pools at its edges and thins to violet where it is lit.
            let graze = 1.0 - max(dot(dab.normal, toward_eye), 0.0);
            colour = mix(colour, colour * vec3(1.25, 1.05, 1.55) + vec3(0.02, 0.01, 0.05), 0.5 * key + 0.3 * pooled);
            shine = vec3(0.10, 0.09, 0.16) * pow(max(graze, 0.0), 2.0);
        }
    }

    // Pigment settles in the paper's tooth, in the creases, and off the crests.
    colour *= 1.0 + 0.22 * row.granulation * settled * (1.0 - 0.6 * lit);
    colour *= (1.0 - 0.25 * crevice) * (1.0 + 0.10 * crest);

    let around = indirect(dab.world, normal) * (1.0 - 0.35 * crevice);
    let light = (scene.key_colour.rgb * lit + around) * beside_soles(dab.world, dab.normal) + glows(dab.world, normal);
    let edge = grazing(dab.world, dab.normal) * row.rim;
    // Nothing is black: a shadow keeps the mood's own dark.
    let body = scene.floor.rgb + clamp(colour * light + edge, vec3(0.0), vec3(1.0)) * (vec3(1.0) - scene.floor.rgb);
    return Reflected(body, clamp(shine, vec3(0.0), vec3(1.0)));
}
