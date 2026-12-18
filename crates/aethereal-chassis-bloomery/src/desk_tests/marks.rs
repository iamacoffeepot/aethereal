//! Verification that every desk SVG mark is accepted by `Renderer::CreateMark`.

use crate::tests::program;
use aethereal_actor::Answered;
use aethereal_bloomery_desk::marks::Document;
use aethereal_lattice::icons::Icon;
use aethereal_render::Renderer;
use aethereal_render::mark::{CreateMark, Marked};
use aethereal_substrate::harness::Unheard;

const TOOLBAR: [Icon; 7] = [Icon::Pen, Icon::Arrow, Icon::Box, Icon::Pick, Icon::Inspect, Icon::Clear, Icon::Send];

#[test]
fn every_document_the_desk_draws_is_made_by_the_renderer_never_refused() -> Result<(), Unheard> {
    let mut harness = program()?;
    let renderer = harness.root::<Renderer>();
    let toolbar = TOOLBAR.map(|icon| (icon.name(), icon.text()));
    let documents = Document::ALL.map(|document| (document.name(), document.text()));

    for (name, text) in documents.into_iter().chain(toolbar) {
        let svg = harness.put_utf8(String::from(text))?;
        let asked = harness.ask(renderer, &CreateMark { svg })?;
        let answered = harness.answer(asked)?;

        assert!(matches!(answered, Answered::Yes(Marked::Made(_))), "{name}: {answered:?}");
    }

    Ok(())
}
