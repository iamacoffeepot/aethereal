//! Frame reads of hidden or undrawn windows are refused `Unshown` instead of waiting forever.

use crate::Gpu;
use crate::host::renderer::{Renderer, RendererConfig};
use crate::mapping::Mapping;
use crate::readback::{Pixels, ReadBack, ReadRefused, Readable};
use crate::shape::ColourFormat;
use crate::stats::FrameBudget;
use crate::surface::{Front, Handing, Surfaced, WindowFormat};
use aethereal_actor::{Answered, Render, Requests};
use aethereal_data::text;
use aethereal_substrate::harness::{Harness, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, Feed, Host, Unbuilt};
use aethereal_window::{InitialWindows, Mode, Opening, Surface, WindowFeed, WindowId, Windows};
use core::any::Any;
use core::time::Duration;

const SURFACE: Surface = Surface { width: 4, height: 4, scale: 1.0 };

desk!(
    pub(in crate::host::renderer) struct ReadDesk(ReadKept);
);

#[derive(Default)]
pub(in crate::host::renderer) struct ReadKept {
    windows: Vec<WindowFeed>,
    device: Option<wgpu::Device>,
    hand_a: Option<Handing>,
    hand_b: Option<Handing>,
    mappings: Option<Requests<Mapping>>,
    surfaced: Option<Feed<Surfaced>>,
    ends: Vec<Box<dyn Any>>,
}

impl Bootstrap<ReadDesk> for Windows {
    const SECTION: &'static str = "windows";
    type Settings = ();
    type Needs = ();
    type Provides = (InitialWindows,);

    async fn bootstrap(
        (): (),
        (): (),
        cx: &mut Bootstrapping<'_, ReadDesk, Self>,
    ) -> Result<(InitialWindows,), Unbuilt> {
        let mut opening = Opening::new(cx.source(), cx.controller());
        let first = opening.open(text!("first"), SURFACE, Mode::Windowed, true);
        let second = opening.open(text!("second"), SURFACE, Mode::Windowed, false);
        let (config, hosting) = opening.config();
        cx.begin(&(), config)?;

        let windows = InitialWindows::found(cx, first.window(), &[second.window()])?;
        cx.host().windows.extend([first, second]);
        cx.host().ends.push(Box::new(hosting));

        Ok((windows,))
    }
}

impl Bootstrap<ReadDesk> for Renderer {
    const SECTION: &'static str = "renderer";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, ReadDesk, Self>,
    ) -> Result<(), Unbuilt> {
        let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let gpu = cx.hand(Gpu::new(device.clone(), queue));
        let (front, fronting) = Front::new(FrameBudget::UNTOLD);
        let _ = windows;
        let window_a = cx.host().windows[0].window();
        let window_b = cx.host().windows[1].window();
        let (hand_a, hand_b) = (fronting.hand(window_a), fronting.hand(window_b));
        let front = cx.hand(front);
        let (presenting, presents) = cx.controller();
        let (mapping, mapping_requests) = cx.controller();
        let (mapped, mapped_feed) = cx.source();
        let (surfaced, surfaced_feed) = cx.source();
        let drawn = vec![
            WindowFormat { window: window_a, format: ColourFormat::Bgra8 },
            WindowFormat { window: window_b, format: ColourFormat::Bgra8 },
        ];
        let config =
            RendererConfig { gpu, front, presenting, windows: drawn, mapping, mapped, surfaced, roots: Vec::new() };
        cx.begin(&(), config)?;

        let host = cx.host();
        host.device = Some(device);
        host.hand_a = Some(hand_a);
        host.hand_b = Some(hand_b);
        host.mappings = Some(mapping_requests);
        host.surfaced = Some(surfaced_feed);
        host.ends.extend([Box::new(fronting) as Box<dyn Any>, Box::new(presents), Box::new(mapped_feed)]);

        Ok(())
    }
}

fn frame_texture(device: &wgpu::Device) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: 4, height: 4, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bgra8UnormSrgb,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

/// A harness running the renderer on a device that draws nothing, drawing into two windows, and the windows.
pub(in crate::host::renderer) fn two_windows() -> Result<(Harness<ReadDesk>, WindowId, WindowId), Unheard> {
    let program = ReadDesk::program().with_cycle::<(Render,)>().root::<Windows>().root::<Renderer>();
    let mut harness = Harness::of(program)?;
    let window_a = harness.host().kept().windows[0].window();
    let window_b = harness.host().kept().windows[1].window();

    Ok((harness, window_a, window_b))
}

fn put_frame(harness: &mut Harness<ReadDesk>, is_first: bool) {
    let kept = harness.host().kept();
    let Some(device) = kept.device.as_ref() else {
        panic!("device kept");
    };
    let hand = if is_first {
        kept.hand_a.as_ref()
    } else {
        kept.hand_b.as_ref()
    };
    let Some(hand) = hand else {
        panic!("window hand kept");
    };
    hand.put(frame_texture(device));
}

fn take_mappings(harness: &mut Harness<ReadDesk>) -> Vec<Mapping> {
    harness.host().kept().mappings.as_ref().map_or_else(Vec::new, Requests::take)
}

#[test]
fn a_frame_read_of_a_window_not_handed_a_frame_is_refused_while_another_draws() -> Result<(), Unheard> {
    // Catches `Render` only refusing owed frame reads when no window drew at all, leaving a read for window A
    // unanswered forever when window B draws.
    let (mut harness, window_a, window_b) = two_windows()?;
    let renderer = harness.root::<Renderer>();

    let read_a = harness.ask(renderer, &ReadBack { of: Readable::Frame(window_a) })?;
    let read_b = harness.ask(renderer, &ReadBack { of: Readable::Frame(window_b) })?;
    put_frame(&mut harness, false);
    harness.advance(Duration::from_millis(16));
    harness.settle();

    let answer_a = harness.answer(read_a)?;
    assert!(matches!(answer_a, Answered::Yes(Pixels::Refused(ReadRefused::Unshown))), "got {answer_a:?}");
    assert_eq!(take_mappings(&mut harness).len(), 1, "B's frame read copied and queued for mapping");
    drop(read_b);

    Ok(())
}

#[test]
fn a_frame_read_of_a_hidden_window_is_refused_at_once_without_a_render_cycle() -> Result<(), Unheard> {
    // Catches a frame read stalling forever when every window is hidden and the chassis runs no `Render` cycle:
    // `Surfaced::Hidden` refuses already-owed reads immediately, reads asked while hidden are refused immediately, and
    // `Surfaced::Shown` restores drawing.
    let (mut harness, window_a, _) = two_windows()?;
    let renderer = harness.root::<Renderer>();

    let owed = harness.ask(renderer, &ReadBack { of: Readable::Frame(window_a) })?;
    if let Some(surfaced) = harness.host().kept().surfaced.as_ref() {
        let _ = surfaced.push(Surfaced::Hidden { window: window_a });
    }
    harness.settle();
    let answer_owed = harness.answer(owed)?;
    assert!(matches!(answer_owed, Answered::Yes(Pixels::Refused(ReadRefused::Unshown))), "got {answer_owed:?}");

    let while_hidden = harness.ask(renderer, &ReadBack { of: Readable::Frame(window_a) })?;
    let answer_hidden = harness.answer(while_hidden)?;
    assert!(matches!(answer_hidden, Answered::Yes(Pixels::Refused(ReadRefused::Unshown))), "got {answer_hidden:?}");

    if let Some(surfaced) = harness.host().kept().surfaced.as_ref() {
        let _ = surfaced.push(Surfaced::Shown { window: window_a });
    }
    harness.settle();
    let after_shown = harness.ask(renderer, &ReadBack { of: Readable::Frame(window_a) })?;
    put_frame(&mut harness, true);
    harness.advance(Duration::from_millis(16));
    harness.settle();
    assert_eq!(take_mappings(&mut harness).len(), 1, "A's frame read copies once shown again");
    drop(after_shown);

    Ok(())
}

#[test]
fn next_frame_read_waits_across_undrawn_cycles_and_completes_when_drawn() -> Result<(), Unheard> {
    // Catches `Readable::NextFrame` being refused on the first undrawn cycle (or while only another window draws)
    // instead of remaining buffered until its own window actually draws.
    let (mut harness, window_a, _) = two_windows()?;
    let renderer = harness.root::<Renderer>();

    let read_a = harness.ask(renderer, &ReadBack { of: Readable::NextFrame(window_a) })?;
    // First undrawn cycle (no windows drawn at all).
    harness.advance(Duration::from_millis(16));
    harness.settle();
    assert!(take_mappings(&mut harness).is_empty(), "undrawn cycle queues no GPU copy");

    // Second cycle where only window B draws.
    put_frame(&mut harness, false);
    harness.advance(Duration::from_millis(16));
    harness.settle();
    assert!(take_mappings(&mut harness).is_empty(), "window B drawing does not drop window A's NextFrame read");

    // Third cycle where window A finally draws.
    put_frame(&mut harness, true);
    harness.advance(Duration::from_millis(16));
    harness.settle();
    assert_eq!(take_mappings(&mut harness).len(), 1, "window A's buffered NextFrame read copies once A draws");
    drop(read_a);

    Ok(())
}

#[test]
fn next_frame_read_is_refused_immediately_when_hidden_and_pruned_when_expired() -> Result<(), Unheard> {
    // Catches `Readable::NextFrame` stalling when `Surfaced::Hidden` arrives, or leaving expired `Held` entries in
    // `owed.frames` that trigger wasted GPU readbacks after their ADR-0041 deadline has passed.
    use aethereal_actor::{Due, Fault, Time, Turn, Unanswered, actor, path};
    use aethereal_data::Plain;

    #[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "aether.test.timed_read_cfg")]
    struct TimedReadConfig;

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "aether.test.timed_read_ask")]
    struct AskNext {
        window: WindowId,
        within_nanos: u64,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "aether.test.timed_read_ctx")]
    struct Ctx;

    #[derive(Debug, Default, aethereal_data::Bound)]
    #[kind(name = "aether.test.timed_reader")]
    struct TimedReader {
        expired: u32,
        refused_unshown: u32,
    }

    impl Bootstrap<ReadDesk> for TimedReader {
        const SECTION: &'static str = "timed_reader";
        type Settings = ();
        type Needs = ();
        type Provides = ();

        async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, ReadDesk, Self>) -> Result<(), Unbuilt> {
            cx.begin(&(), TimedReadConfig)?;
            Ok(())
        }
    }

    #[actor(depends(Renderer))]
    impl TimedReader {
        fn begin(_: TimedReadConfig) -> Result<Self, Fault> {
            Ok(Self::default())
        }

        #[tell]
        fn ask_next(&mut self, ask: AskNext, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            let due = Due::Before(Time::from_nanos(turn.now().nanos().saturating_add(ask.within_nanos)));
            turn.to(path::<Renderer>(())).within(due).ask(&ReadBack { of: Readable::NextFrame(ask.window) }, &Ctx)?;
            Ok(())
        }

        #[answer]
        fn got(&mut self, (answered, _): (Answered<Pixels>, Ctx)) -> Result<(), Fault> {
            match answered {
                Answered::No(Unanswered::Expired) => self.expired += 1,
                Answered::Yes(Pixels::Refused(ReadRefused::Unshown)) => self.refused_unshown += 1,
                _ => {}
            }
            Ok(())
        }
    }

    let program =
        ReadDesk::program().with_cycle::<(Render,)>().root::<Windows>().root::<Renderer>().root::<TimedReader>();
    let mut harness = Harness::of(program)?;
    let window_a = harness.host().kept().windows[0].window();
    let reader = harness.root::<TimedReader>();

    // Hidden refuses NextFrame immediately without waiting for the 2s deadline.
    harness.tell(reader, &AskNext { window: window_a, within_nanos: 2_000_000_000 })?;
    harness.settle();
    if let Some(surfaced) = harness.host().kept().surfaced.as_ref() {
        let _ = surfaced.push(Surfaced::Hidden { window: window_a });
    }
    harness.settle();
    assert_eq!(harness.state(reader)?.refused_unshown, 1, "Hidden refuses buffered NextFrame immediately");

    // Restore shown, issue a 100ms NextFrame read, expire it via undrawn cycles, then draw: 0 GPU copies should occur.
    if let Some(surfaced) = harness.host().kept().surfaced.as_ref() {
        let _ = surfaced.push(Surfaced::Shown { window: window_a });
    }
    harness.settle();
    harness.tell(reader, &AskNext { window: window_a, within_nanos: 100_000_000 })?;
    harness.settle();
    harness.advance(Duration::from_millis(120));
    harness.settle();
    assert_eq!(harness.state(reader)?.expired, 1, "NextFrame expired cleanly at its ADR-0041 deadline");

    put_frame(&mut harness, true);
    harness.advance(Duration::from_millis(16));
    harness.settle();
    assert!(take_mappings(&mut harness).is_empty(), "expired NextFrame read was pruned before GPU copy");

    Ok(())
}
