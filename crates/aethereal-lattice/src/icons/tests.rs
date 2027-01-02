//! The icons: each its own document, under its own name, and every one a mark the renderer makes rather than refuses.

use super::Icon;
use aethereal_actor::{Answered, Prepare, Render, Services, Tick};
use aethereal_render::Renderer;
use aethereal_render::mark::{CreateMark, Marked};
use aethereal_substrate::harness::{Harness, Steps, Unheard};
use aethereal_substrate::{EngineSettings, Host, Inline, InlineBlocking};
use aethereal_ui::harness::Desk;
use aethereal_window::Windows;
use std::collections::HashSet;
use std::sync::Arc;

/// A program of the renderer and the window it draws, on a GPU that draws nothing, its jobs run inline.
fn renderer() -> Result<Harness<Desk>, Unheard> {
    let settings = EngineSettings { blob_bytes: 1 << 24, ..Default::default() };
    let program = Desk::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_engine(settings)
        .root::<Windows>()
        .root::<Renderer>();
    let built = program.build().map_err(|error| Unheard::Program(error.to_string()))?;
    let mut harness = Harness::over(built)?;
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(Services::none()))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));

    Ok(harness)
}

#[test]
fn every_icon_is_made_by_the_renderer_never_refused() -> Result<(), Unheard> {
    // Catches a document reaching for what a mark does not draw (a stroke, `evenodd`, an opacity, a `<use>`), a
    // malformed path, or one that fills nothing: each is refused, and every screen showing it draws nothing there.
    let mut harness = renderer()?;
    let renderer = harness.root::<Renderer>();

    for icon in Icon::ALL {
        let svg = harness.put_utf8(String::from(icon.text()))?;
        let asked = harness.ask(renderer, &CreateMark { svg })?;
        let answered = harness.answer(asked)?;

        assert!(matches!(answered, Answered::Yes(Marked::Made(_))), "{}: {answered:?}", icon.name());
    }

    Ok(())
}

#[test]
fn each_icon_hands_out_its_own_document_under_its_own_name() {
    // Catches a document listed out of step with the icons, a search button drawn as a trash bin; two icons of one
    // document or one digest, which a screen would draw from one mark; and two of one name.
    let ids: HashSet<_> = Icon::ALL.iter().map(|icon| icon.source().id()).collect();
    let names: HashSet<_> = Icon::ALL.iter().map(|icon| icon.name()).collect();

    assert_eq!(ids.len(), Icon::ALL.len());
    assert_eq!(names.len(), Icon::ALL.len());
    for icon in Icon::ALL {
        let source = icon.source();
        let title = icon.name().replace('_', " ");

        assert_eq!(source.text(), icon.text(), "{}", icon.name());
        assert_eq!(icon.svg().source, source, "{}", icon.name());
        assert!(source.text().to_lowercase().contains(&format!("<title>{title}")), "{}", icon.name());
    }
}
