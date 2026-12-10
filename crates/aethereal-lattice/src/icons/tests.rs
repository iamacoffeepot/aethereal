//! The icons: each its own document, under its own name, and every one a mark the renderer makes rather than refuses.

use super::Icon;
use aethereal_actor::{Answered, Prepare, Render, Services, Tick};
use aethereal_data::text;
use aethereal_render::mark::{CreateMark, Marked};
use aethereal_render::shape::ColourFormat;
use aethereal_render::stats::FrameBudget;
use aethereal_render::surface::{Front, WindowFormat};
use aethereal_render::{Gpu, Renderer, RendererConfig};
use aethereal_substrate::harness::{Harness, Steps, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Host, Inline, InlineBlocking, Unbuilt};
use aethereal_window::{InitialWindows, Mode, Opening, Surface, WindowFeed, Windows};
use core::any::Any;
use std::collections::HashSet;
use std::sync::Arc;

desk!(
    /// A desk that keeps what the roots' bootstraps kept on it, while the test steps it.
    struct Bench(Kept);
);

/// What the roots' bootstraps kept on the desk, so the chassis's ends of the window and the renderer stay open while the
/// program runs.
#[derive(Default)]
struct Kept {
    windows: Vec<WindowFeed>,
    ends: Vec<Box<dyn Any>>,
}

impl Bootstrap<Bench> for Windows {
    const SECTION: &'static str = "windows";
    type Settings = ();
    type Needs = ();
    type Provides = (InitialWindows,);

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, Bench, Self>) -> Result<(InitialWindows,), Unbuilt> {
        let mut opening = Opening::new(cx.source(), cx.controller());
        let surface = Surface { width: 320, height: 240, scale: 1.0 };
        let window = opening.open(text!("icons"), surface, Mode::Windowed, true);
        let (config, hosting) = opening.config();
        cx.begin(&(), config)?;
        let windows = InitialWindows::found(cx, window.window(), &[])?;
        cx.host().windows.push(window);
        cx.host().ends.push(Box::new(hosting));

        Ok((windows,))
    }
}

impl Bootstrap<Bench> for Renderer {
    const SECTION: &'static str = "renderer";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, Bench, Self>,
    ) -> Result<(), Unbuilt> {
        let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let gpu = cx.hand(Gpu::new(device, queue));
        let (front, fronting) = Front::new(FrameBudget::UNTOLD);
        let front = cx.hand(front);
        let (presenting, presents) = cx.controller();
        let (mapping, mapping_requests) = cx.controller();
        let (mapped, mapped_feed) = cx.source();
        let (surfaced, surfaced_feed) = cx.source();
        let drawn = vec![WindowFormat { window: windows.first().id(), format: ColourFormat::Bgra8 }];
        let renderer =
            RendererConfig { gpu, front, presenting, windows: drawn, mapping, mapped, surfaced, roots: Vec::new() };
        cx.begin(&(), renderer)?;

        let ends: [Box<dyn Any>; 5] = [
            Box::new(fronting),
            Box::new(presents),
            Box::new(mapping_requests),
            Box::new(mapped_feed),
            Box::new(surfaced_feed),
        ];
        cx.host().ends.extend(ends);

        Ok(())
    }
}

/// A program of the renderer and the window it draws, on a GPU that draws nothing, its jobs run inline.
fn renderer() -> Result<Harness<Bench>, Unheard> {
    let settings = EngineSettings { blob_bytes: 1 << 24, ..Default::default() };
    let program = Bench::program()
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
