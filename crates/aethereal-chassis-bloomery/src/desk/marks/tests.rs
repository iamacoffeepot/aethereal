//! The desk's marks: every document one the renderer makes rather than refuses, each name handing out its own
//! document, and the blossom's turn resting where it began.

use super::{DOCUMENTS, Glyph, PETAL_TURN, bloom_turn, blossom, seal, stamens};
use crate::tests::program;
use aethereal_actor::Answered;
use aethereal_render::Renderer;
use aethereal_render::mark::{CreateMark, Marked};
use aethereal_substrate::harness::Unheard;
use aethereal_ui::prelude::SvgSource;

/// The document named `name`.
fn named(name: &str) -> &'static str {
    let Some((_, text)) = DOCUMENTS.iter().find(|(each, _)| *each == name) else {
        panic!("no document named {name}");
    };

    text
}

#[test]
fn every_document_is_made_by_the_renderer_never_refused() -> Result<(), Unheard> {
    // Catches a document reaching for what a mark does not draw (a stroke, `evenodd`, an opacity, a `<use>`), a
    // malformed path, or a hollow shape wound so it fills nothing: each is refused, and its widget draws nothing.
    let mut harness = program()?;
    let renderer = harness.root::<Renderer>();

    for (name, text) in DOCUMENTS {
        let svg = harness.put(text.as_bytes().to_vec())?;
        let asked = harness.ask(renderer, &CreateMark { svg })?;
        let answered = harness.answer(asked)?;

        assert!(matches!(answered, Answered::Yes(Marked::Made(_))), "{name}: {answered:?}");
    }

    Ok(())
}

#[test]
fn each_mark_hands_out_its_own_document_and_no_two_share_one() {
    // Catches a glyph or a seal layer handing out another's document, the toolbar showing a pen on the send button,
    // and two documents of one digest, which the screen would draw from one mark.
    let handed = [
        ("seal_hero", seal(true)),
        ("seal", seal(false)),
        ("blossom", blossom()),
        ("stamens", stamens()),
        ("send", Glyph::Submit.source()),
        ("pen", Glyph::Pen.source()),
        ("arrow", Glyph::Arrow.source()),
        ("box", Glyph::Box.source()),
        ("pick", Glyph::Pick.source()),
        ("clear", Glyph::Clear.source()),
        ("inspect", Glyph::Inspect.source()),
    ];

    for (name, source) in &handed {
        assert_eq!(source.text(), named(name), "{name}");
    }
    let mut ids: Vec<_> = handed.iter().map(|(_, source)| source.id()).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), DOCUMENTS.len());
    assert!(DOCUMENTS.iter().all(|(_, text)| !SvgSource::new(*text).is_empty()));
}

#[test]
fn the_blossom_turns_one_petal_a_cycle_leaving_and_resting_gently() {
    // Catches a turn that jumps as the cycle wraps, which a turn of other than a whole petal would, and one that starts
    // or stops with a jolt rather than easing.
    let step = 1.0e-3;

    assert!(bloom_turn(0.0).abs() < 1.0e-6);
    assert!((bloom_turn(1.0) - PETAL_TURN).abs() < 1.0e-5);
    assert!(bloom_turn(step) < PETAL_TURN * step * 0.01, "eases out of rest: {}", bloom_turn(step));
    assert!(PETAL_TURN - bloom_turn(1.0 - step) < PETAL_TURN * step * 0.01, "eases into rest");
    let mut last = 0.0;
    for tenth in 1..=10_u8 {
        let turn = bloom_turn(f32::from(tenth) / 10.0);
        assert!(turn > last, "turns one way at {tenth}: {turn} after {last}");
        last = turn;
    }
}
