//! Fonts as the render root keeps them: one made from the renderer's own shares its face, a font's fallbacks are its
//! own faces in order, fixed as it is made, and every face's metrics are the blob put for it once.

use super::*;
use crate::host::made::Owned;
use crate::text::{Colour, FontId};
use aethereal_actor::{Maker, Puts};
use aethereal_data::text;
use core::iter;

/// Noto Sans Regular (SIL OFL), the font module's fixture.
const NOTO: &[u8] = include_bytes!("../../../../fixtures/fonts/NotoSans-Regular.ttf");

/// A character the renderer's own monospace font draws, and its proportional one and Noto lack: a box-drawing line.
const ONLY_MONO: char = '\u{2500}';

/// The maker of every font here.
const MAKER: aethereal_data::ActorId = aethereal_data::ActorId::new(1);

/// The puts of a writer with room for any blob, which reads back what it put.
fn puts() -> Puts {
    Puts::new(0, 0, usize::MAX)
}

/// The renderer's own fonts, their metrics put by `puts`.
fn faces_in(puts: &mut Puts) -> Faces {
    let Ok(faces) = Faces::new(|bytes| puts.pinned(bytes, Maker::Chassis)) else {
        panic!("the renderer's own fonts are read and put");
    };

    faces
}

/// The renderer's own fonts, their metrics put as blobs no store holds: for a test that reads none back.
pub fn faces() -> Faces {
    faces_in(&mut puts())
}

/// Noto, read, its metrics put by `puts`.
fn noto(puts: &mut Puts) -> Own {
    let Ok(font) = font::Font::read(NOTO) else {
        panic!("Noto reads");
    };
    let Ok(metrics) = puts.pinned(font.metrics().encode(), Maker::Chassis) else {
        panic!("Noto's metrics are put");
    };

    Own::Read { font: Arc::new(font), metrics }
}

/// Makes the font of `own` with `fallbacks` in `faces`, kept under `id`.
fn made(faces: &mut Faces, id: u64, own: Own, fallbacks: &[FontId]) -> FontId {
    let Ok(typeface) = faces.make(own, fallbacks) else {
        panic!("the font is made");
    };
    faces.made.keep(id, MAKER, typeface);

    FontId { id }
}

/// The font kept as `font`.
fn kept(faces: &Faces, font: FontId) -> &Typeface {
    let Some(typeface) = faces.typeface(text::Face::regular(Font::Made(font))) else {
        panic!("the font is kept");
    };

    typeface
}

/// Which font draws `character`, laid out alone in `typeface`, and whether it is the missing glyph.
fn drawn_by(typeface: &Typeface, character: char) -> Option<(FontKey, bool)> {
    let alone = TextFaces { font: Font::Sans, faces: vec![(text::Face::regular(Font::Sans), typeface.clone())] };
    let runs = [Run::new(text!("{character}"), Colour::WHITE)];
    let laid = alone.lay_out(16.0, &runs, (Wrap::None, Align::Left)).ok()?;
    let key = laid.glyphs.first().and_then(|glyph| alone.key(glyph))?;

    Some((key.font, key.glyph == font::GlyphId::MISSING))
}

/// The ids of the blobs `metrics` answers, own first.
fn blobs(metrics: &FontMetrics) -> Vec<aethereal_actor::BlobId> {
    match metrics {
        FontMetrics::Read { own, fallbacks } => iter::once(own).chain(fallbacks).map(Bytes::id).collect(),
        FontMetrics::Refused(_) => Vec::new(),
    }
}

#[test]
fn a_font_made_from_the_renderer_s_own_shares_its_face_its_glyphs_and_its_metrics() {
    // Catches a font made from Sans that reads Sans again, holding a second copy of its outlines; that is keyed apart
    // from Sans in the atlas, so every glyph it draws is generated and held twice; or that puts its metrics again.
    let mut faces = faces();
    let font = made(&mut faces, 1, Own::Sans, &[]);

    let sans = &faces.typeface(text::Face::regular(Font::Sans)).expect("Sans is kept").own;
    let made = &kept(&faces, font).own;

    assert_eq!(made.key, FontKey::Sans(Weight::Regular, Slant::Upright));
    assert!(Arc::ptr_eq(&made.font, &sans.font), "the face is Sans's, not read again");
    assert_eq!(made.metrics, sans.metrics, "the blob is Sans's, not put again");
}

#[test]
fn a_font_s_fallbacks_are_their_own_faces_in_order_and_theirs_are_not_tried() {
    // Catches a font that tries its fallbacks' fallbacks, so whether a character draws depends on fonts it never
    // named; and fallbacks kept in another order than named.
    let mut puts = puts();
    let mut faces = faces_in(&mut puts);
    let mono = made(&mut faces, 1, Own::Mono, &[]);
    let sans_over_mono = made(&mut faces, 2, Own::Sans, &[mono]);
    let over_that = made(&mut faces, 3, Own::Sans, &[sans_over_mono]);
    let sans = made(&mut faces, 4, Own::Sans, &[]);
    let noto_own = noto(&mut puts);
    let noto_then = made(&mut faces, 5, noto_own, &[sans, mono]);

    assert_eq!(
        drawn_by(kept(&faces, sans_over_mono), ONLY_MONO),
        Some((FontKey::Mono(Weight::Regular, Slant::Upright), false))
    );
    assert_eq!(
        drawn_by(kept(&faces, over_that), ONLY_MONO),
        Some((FontKey::Sans(Weight::Regular, Slant::Upright), true)),
        "Mono is two levels down"
    );
    let order: Vec<FontKey> = kept(&faces, noto_then).fallbacks.iter().map(|face| face.key).collect();
    assert_eq!(order, [FontKey::Sans(Weight::Regular, Slant::Upright), FontKey::Mono(Weight::Regular, Slant::Upright)]);
}

#[test]
fn releasing_a_fallback_changes_nothing_about_a_font_that_named_it_and_a_font_naming_it_after_is_refused() {
    // Catches a font that looks its fallbacks up by id as it lays a text out, or answers its metrics: releasing one
    // would silently change every text and every measure in a font that named it.
    let mut faces = faces();
    let mono = made(&mut faces, 1, Own::Mono, &[]);
    let over_mono = made(&mut faces, 2, Own::Sans, &[mono]);
    let before = blobs(&kept(&faces, over_mono).metrics());

    assert!(matches!(faces.made.release(mono.id, MAKER), Owned::Mine(_)));

    assert_eq!(
        drawn_by(kept(&faces, over_mono), ONLY_MONO),
        Some((FontKey::Mono(Weight::Regular, Slant::Upright), false))
    );
    assert_eq!(blobs(&kept(&faces, over_mono).metrics()), before);
    let refused = [faces.make(Own::Sans, &[mono]).err(), faces.make(Own::Sans, &[over_mono, mono]).err()];
    assert_eq!(refused, [Some(FontNotMade::Fallback { fallback: 0 }), Some(FontNotMade::Fallback { fallback: 1 })]);
}

#[test]
fn a_font_s_metrics_are_the_blobs_put_once_for_its_faces_in_order_each_its_own_face_s_metrics() {
    // Catches metrics answered by encoding them again, so each ask puts tens of kilobytes; blobs answered in another
    // order than the fallbacks are tried; and a face given another face's blob, so an actor measures in the wrong font.
    let mut puts = puts();
    let mut faces = faces_in(&mut puts);
    let mono = made(&mut faces, 1, Own::Mono, &[]);
    let noto_own = noto(&mut puts);
    let font = made(&mut faces, 2, noto_own, &[mono]);
    let typeface = kept(&faces, font);

    let (first, second) = (typeface.metrics(), typeface.metrics());

    let faces_blobs: Vec<_> =
        iter::once(&typeface.own).chain(&typeface.fallbacks).map(|face| face.metrics.id()).collect();
    assert_eq!(blobs(&first), faces_blobs);
    assert_eq!(blobs(&second), faces_blobs, "the same blobs at every ask");
    for face in iter::once(&typeface.own).chain(&typeface.fallbacks) {
        let decoded = puts.read(face.metrics.id()).map(Metrics::decode);
        assert_eq!(decoded, Some(Ok(face.font.metrics().clone())), "{:?}'s blob is its own metrics", face.key);
    }
}

#[test]
fn the_renderer_s_own_fonts_draw_an_emoji_from_its_emoji_font_after_the_fallbacks_a_maker_names() {
    // Catches an emoji drawn as the missing glyph in the renderer's own fonts, which nearly every text is laid out in;
    // and a font made from Sans that loses the emoji font, or tries it before the fallbacks its maker named.
    let mut puts = puts();
    let mut faces = faces_in(&mut puts);
    let noto_own = noto(&mut puts);
    let noto_font = made(&mut faces, 1, noto_own, &[]);
    let over_noto = made(&mut faces, 2, Own::Sans, &[noto_font]);
    let own = |font| faces.typeface(text::Face::regular(font)).expect("the renderer's own font is kept");

    let drawn = [drawn_by(own(Font::Sans), '\u{1f600}'), drawn_by(own(Font::Mono), '\u{1f600}')];

    assert_eq!(drawn, [Some((FontKey::Emoji, false)); 2]);
    let order: Vec<FontKey> = kept(&faces, over_noto).fallbacks.iter().map(|face| face.key).collect();
    assert_eq!(order, [FontKey::Read(1), FontKey::Emoji, FontKey::Symbols]);
}

#[test]
fn a_text_holds_each_face_its_runs_are_set_in_each_keyed_apart_and_keeps_them_past_their_font_s_release() {
    // Catches a bold or italic glyph keyed as the regular face's, so the atlas draws the regular glyph in its place; a
    // run's font looked up by id at each write, so a text set partly in a released font refuses every write after;
    // and a write naming a font released before it laid out in another.
    let mut faces = faces();
    let mono = made(&mut faces, 1, Own::Mono, &[]);
    let runs = [
        Run::new(text!("a"), Colour::WHITE),
        Run::new(text!("a"), Colour::WHITE).bold(),
        Run::new(text!("a"), Colour::WHITE).italic().font(Font::Mono),
        Run::new(text!("a"), Colour::WHITE).font(Font::Made(mono)),
    ];
    let Ok(held) = faces.text(Font::Sans, &runs) else {
        panic!("every face is kept");
    };
    let Ok(laid) = held.lay_out(16.0, &runs, (Wrap::None, Align::Left)) else {
        panic!("every face is held");
    };

    let keys: Vec<FontKey> = laid.glyphs.iter().filter_map(|glyph| held.key(glyph)).map(|key| key.font).collect();
    let expected = [
        FontKey::Sans(Weight::Regular, Slant::Upright),
        FontKey::Sans(Weight::Bold, Slant::Upright),
        FontKey::Mono(Weight::Regular, Slant::Italic),
        FontKey::Mono(Weight::Regular, Slant::Upright),
    ];
    assert_eq!(keys, expected);
    assert!(matches!(faces.made.release(mono.id, MAKER), Owned::Mine(_)));
    assert!(held.rewritten(&faces, &runs).is_ok(), "the released font is the text's still");
    let other = made(&mut faces, 2, Own::Sans, &[]);
    assert!(matches!(faces.made.release(other.id, MAKER), Owned::Mine(_)));
    let named = [Run::new(text!("a"), Colour::WHITE).font(Font::Made(other))];
    assert_eq!(held.rewritten(&faces, &named).err(), Some(TextRefused::Font));
    assert_eq!(faces.text(Font::Made(mono), &runs[..1]).err(), Some(TextRefused::Font));
}

#[test]
fn the_renderer_s_math_font_reads_and_draws_the_characters_math_is_set_in_from_its_own_face() {
    // Catches Libertinus Math refused by the reader (a table it holds read as malformed, or its character map's
    // supplementary-plane group missed, so every math italic letter is a box), a math text laid out in Sans, which has
    // none of these, and the math font given no fallback, so prose in `\text{…}` it lacks draws as a box.
    let faces = faces();
    let Some(math) = faces.typeface(text::Face { font: Font::Math, weight: Weight::Bold, slant: Slant::Italic }) else {
        panic!("Math is kept, its one face for every weight and slant");
    };
    let characters = [
        '\u{211d}',  // ℝ
        '\u{2102}',  // ℂ
        '\u{2133}',  // ℳ
        '\u{2112}',  // ℒ
        '\u{2207}',  // ∇
        '\u{210f}',  // ℏ
        '\u{210e}',  // ℎ, the math italic h
        '\u{222b}',  // ∫
        '\u{2211}',  // ∑
        '\u{220f}',  // ∏
        '\u{27f9}',  // ⟹
        '\u{27e8}',  // ⟨
        '\u{27e9}',  // ⟩
        '\u{1d465}', // 𝑥, math italic
        '\u{1d42e}', // 𝐮, math bold
        '\u{1d49f}', // 𝒟, math script
        '\u{1d538}', // 𝔸, double-struck
        '\u{1d504}', // 𝔄, Fraktur
    ];

    let drawn: Vec<_> = characters.iter().map(|&character| drawn_by(math, character)).collect();

    assert_eq!(drawn, vec![Some((FontKey::Math, false)); characters.len()]);
    let order: Vec<FontKey> = math.fallbacks.iter().map(|face| face.key).collect();
    assert_eq!(order, [FontKey::Sans(Weight::Regular, Slant::Upright), FontKey::Emoji, FontKey::Symbols]);
    assert_eq!(drawn_by(math, '\u{1f600}'), Some((FontKey::Emoji, false)));
    let fields = characters.iter().filter_map(|&character| math.own.font.metrics().glyph(character));
    let generated = fields.filter(|&glyph| math.own.font.msdf(glyph, 48.0, 4).is_some()).count();
    assert_eq!(generated, characters.len(), "every glyph's outline is read into a field");
}

#[test]
fn lazy_faces_install_only_requested_bundled_fonts_and_share_cached_arcs() {
    let mut puts = puts();
    let mut first = Faces::lazy();
    assert!(first.typeface(text::Face::regular(Font::Sans)).is_none());
    assert!(first.typeface(text::Face::regular(Font::Math)).is_none());

    let missing = first.missing_for_face(text::Face::regular(Font::Sans));
    assert_eq!(missing, vec![BundledFont::Emoji, BundledFont::Symbols, BundledFont::SansRegular]);
    for which in missing {
        let metrics = puts.pinned(which.encoded_metrics().to_vec(), Maker::Chassis).expect("metrics blob fits");
        first.install_bundled(which, metrics);
    }

    assert!(first.typeface(text::Face::regular(Font::Sans)).is_some());
    assert!(first.typeface(text::Face::regular(Font::Mono)).is_none());
    assert!(first.typeface(text::Face::regular(Font::Math)).is_none());

    let mut second = Faces::lazy();
    for which in second.missing_for_face(text::Face::regular(Font::Sans)) {
        let metrics = puts.pinned(which.encoded_metrics().to_vec(), Maker::Chassis).expect("metrics blob fits");
        second.install_bundled(which, metrics);
    }
    let first_sans = first.typeface(text::Face::regular(Font::Sans)).expect("Sans installed");
    let second_sans = second.typeface(text::Face::regular(Font::Sans)).expect("Sans installed");
    assert!(Arc::ptr_eq(&first_sans.own.font, &second_sans.own.font), "bundled font Arc is shared across renderers");
}

#[test]
fn sans_and_mono_cover_geometric_triangles_and_common_symbols_without_missing_glyphs() {
    // Catches geometric disclosure triangles (`▾`, `▸`) and common UI/text symbols missing from IBM Plex and Noto Color
    // Emoji drawing as `.notdef` tofu boxes, a broken MSDF outline in the bundled symbol fallback, or the symbol font
    // placed ahead of emoji so colour emoji (`👍`, `❤`, `⭐`, `⚠`) regress to monochrome outlines.
    let faces = faces();
    let symbol_fallback_chars = [
        '\u{25be}', // ▾
        '\u{25b8}', // ▸
        '\u{25b4}', // ▴
        '\u{25c2}', // ◂
        '\u{25bc}', // ▼
        '\u{25b2}', // ▲
        '\u{25cf}', // ●
        '\u{25cb}', // ○
        '\u{2717}', // ✗
        '\u{2715}', // ✕
        '\u{2605}', // ★
        '\u{2606}', // ☆
        '\u{2318}', // ⌘
        '\u{2325}', // ⌥
        '\u{232b}', // ⌫
        '\u{23ce}', // ⏎
    ];
    let common_chars = [
        '\u{25be}', '\u{25b8}', '\u{25b4}', '\u{25c2}', '\u{25bc}', '\u{25b6}', '\u{25c0}', '\u{2713}', '\u{2717}',
        '\u{2022}', '\u{2026}', '\u{2192}', '\u{2190}', '\u{2194}', '\u{25cf}', '\u{25cb}', '\u{2318}', '\u{2325}',
    ];
    let colour_emoji = ['\u{1f600}', '\u{1f44d}', '\u{2764}', '\u{2b50}', '\u{26a0}'];

    for font in [Font::Sans, Font::Mono] {
        for weight in [Weight::Regular, Weight::Bold] {
            for slant in [Slant::Upright, Slant::Italic] {
                let face = text::Face { font, weight, slant };
                let Some(typeface) = faces.typeface(face) else {
                    panic!("{face:?} is kept");
                };

                let fallback_order: Vec<FontKey> = typeface.fallbacks.iter().map(|entry| entry.key).collect();
                assert_eq!(fallback_order, [FontKey::Emoji, FontKey::Symbols]);

                for &character in &symbol_fallback_chars {
                    assert_eq!(
                        drawn_by(typeface, character),
                        Some((FontKey::Symbols, false)),
                        "{face:?} should draw U+{:04X} from Symbols",
                        u32::from(character)
                    );
                }
                for &character in &colour_emoji {
                    assert_eq!(
                        drawn_by(typeface, character),
                        Some((FontKey::Emoji, false)),
                        "{face:?} should keep colour emoji U+{:04X} in Emoji",
                        u32::from(character)
                    );
                }

                let sample: String = common_chars.iter().copied().collect();
                let runs = [Run::new(aethereal_data::Str::copy_str(&sample), Colour::WHITE)];
                let Ok(held) = faces.text(font, &runs) else {
                    panic!("every face is kept");
                };
                let Ok(laid) = held.lay_out(16.0, &runs, (Wrap::None, Align::Left)) else {
                    panic!("every face is held");
                };
                assert!(laid.missing.is_empty(), "{font:?} reported missing glyphs: {:?}", laid.missing);
                assert!(
                    laid.glyphs.iter().all(|glyph| glyph.glyph != font::GlyphId::MISSING),
                    "{font:?} resolved a `.notdef` glyph"
                );
            }
        }
    }

    let mono_box_chars = ['\u{2500}', '\u{2502}', '\u{250c}', '\u{2514}', '\u{251c}'];
    let Some(mono) = faces.typeface(text::Face::regular(Font::Mono)) else {
        panic!("Mono is kept");
    };
    for &character in &mono_box_chars {
        assert_eq!(
            drawn_by(mono, character),
            Some((FontKey::Mono(Weight::Regular, Slant::Upright), false)),
            "Mono should draw box-drawing U+{:04X} natively",
            u32::from(character)
        );
    }

    let symbols = BundledFont::Symbols.font();
    for &character in &symbol_fallback_chars {
        let Some(glyph) = symbols.metrics().glyph(character) else {
            panic!("Symbols cmap missing U+{:04X}", u32::from(character));
        };
        assert!(
            symbols.msdf(glyph, 48.0, 4).is_some(),
            "Symbols outline for U+{:04X} failed MSDF generation",
            u32::from(character)
        );
    }
}
