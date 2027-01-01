//! Integration tests for `CaptureTool`, `Pacer`, `Renderer`, and ADR-0041 `.within(...)` deadlines.

use super::{CaptureTool, CaptureToolConfig, unread};
use crate::Renderer;
use crate::harness::{RendererEnds, begin_on, gpu};
use crate::readback::ReadRefused;
use crate::shape::ColourFormat;
use crate::spec::{CAPTURE_WAIT_NANOS, Capture};
use crate::surface::{Handing, WindowFormat};
use aethereal_actor::{ActorRef, Answered, Due, Fault, Render, Services, Tick, Time, Turn, Unanswered, actor};
use aethereal_data::{Bound, Plain, Str, to_bytes};
use aethereal_pace::{Clockwork, Pace, Pacer, PacerConfig, SetPace};
use aethereal_substrate::harness::{Harness, Steps, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Inline, InlineBlocking, Unbuilt};
use aethereal_tools::{Call, Called, Caller};
use aethereal_window::harness::open_one;
use aethereal_window::{Hosting, InitialWindows, Surface, WindowFeed, WindowId, Windows};
use core::time::Duration;
use std::sync::Arc;

const SURFACE: Surface = Surface { width: 4, height: 4, scale: 1.0 };

desk!(
    struct CaptureDesk(CaptureKept);
);

#[derive(Default)]
struct CaptureKept {
    windows: Vec<WindowFeed>,
    hostings: Vec<Hosting>,
    ends: Vec<RendererEnds>,
    hands: Vec<Handing>,
    clockwork: Option<Clockwork>,
}

impl Bootstrap<CaptureDesk> for Windows {
    const SECTION: &'static str = "windows";
    type Settings = ();
    type Needs = ();
    type Provides = (InitialWindows,);

    async fn bootstrap(
        (): (),
        (): (),
        cx: &mut Bootstrapping<'_, CaptureDesk, Self>,
    ) -> Result<(InitialWindows,), Unbuilt> {
        let (windows, window, hosting) = open_one(cx, SURFACE)?;
        cx.host().windows.push(window);
        cx.host().hostings.push(hosting);

        Ok((windows,))
    }
}

impl Bootstrap<CaptureDesk> for Pacer {
    const SECTION: &'static str = "pacer";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, CaptureDesk, Self>) -> Result<(), Unbuilt> {
        let (config, clockwork) =
            PacerConfig::paired(cx.source(), cx.controller(), Pace::Real, Duration::from_millis(100));
        cx.begin(&(), config)?;
        cx.host().clockwork = Some(clockwork);

        Ok(())
    }
}

impl Bootstrap<CaptureDesk> for Renderer {
    const SECTION: &'static str = "renderer";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, CaptureDesk, Self>,
    ) -> Result<(), Unbuilt> {
        let window = windows.first().id();
        let ends = begin_on(cx, gpu::noop(), vec![WindowFormat { window, format: ColourFormat::Bgra8 }])?;
        cx.host().hands.push(ends.fronting().hand(window));
        cx.host().ends.push(ends);

        Ok(())
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.capture_host_cfg")]
struct CaptureHostConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.capture_req")]
struct SendCapture {
    window: WindowId,
    /// `0` sends with `Due::Never`; non-zero sends with `Due::Before(now + within_nanos)`.
    within_nanos: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.capture_ctx")]
struct CaptureCtx;

#[derive(Debug, Clone, PartialEq, Eq, Bound)]
enum Outcome {
    Image { text: Str, png_bytes: u64 },
    Refused(Str),
    Expired,
    OtherUnanswered,
}

#[derive(Bound)]
#[kind(name = "aether.test.capture_host")]
struct CaptureHost {
    capture: ActorRef<CaptureTool>,
    outcomes: Vec<Outcome>,
}

impl Bootstrap<CaptureDesk> for CaptureHost {
    const SECTION: &'static str = "capture_host";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, CaptureDesk, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), CaptureHostConfig)?;
        Ok(())
    }
}

#[actor(spawns(CaptureTool))]
impl CaptureHost {
    fn begin(_: CaptureHostConfig, turn: &mut aethereal_actor::Beginning<'_, Self>) -> Result<Self, Fault> {
        let Ok(capture) = turn.spawn::<CaptureTool>(&(), CaptureToolConfig) else {
            return Err(Fault::new(&CaptureHostConfig)?);
        };
        Ok(Self { capture, outcomes: Vec::new() })
    }

    #[tell]
    fn send_capture(&mut self, req: SendCapture, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let encoded = to_bytes(&Capture { window: req.window, crop: None, longest: None })?;
        let Ok(input) = turn.put(encoded) else {
            return Err(Fault::new(&CaptureHostConfig)?);
        };
        let call = Call { tool: Str::from_static("capture_frame"), input, caller: Caller::Owner };
        let due = if req.within_nanos == 0 {
            Due::Never
        } else {
            Due::Before(Time::from_nanos(turn.now().nanos().saturating_add(req.within_nanos)))
        };
        turn.to(self.capture).within(due).ask(&call, &CaptureCtx)?;
        Ok(())
    }

    #[answer]
    fn captured(
        &mut self,
        (answered, _): (Answered<Called>, CaptureCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let outcome = match answered {
            Answered::Yes(Called::Image { png, text }) => {
                let png_bytes = u64::try_from(turn.read(&png).len()).unwrap_or(u64::MAX);
                Outcome::Image { text, png_bytes }
            }
            Answered::Yes(Called::Refused(why)) => Outcome::Refused(why),
            Answered::No(Unanswered::Expired) => Outcome::Expired,
            Answered::Yes(Called::Output(_)) | Answered::No(_) => Outcome::OtherUnanswered,
        };
        self.outcomes.push(outcome);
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

fn capture_harness() -> Result<(Harness<CaptureDesk>, WindowId, ActorRef<CaptureHost>), Unheard> {
    let program = CaptureDesk::program()
        .with_cycle::<(Tick, Render)>()
        .root::<Windows>()
        .root::<Pacer>()
        .root::<Renderer>()
        .root::<CaptureHost>();
    let mut harness = Harness::of(program)?;
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(Services::none()))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
    let window = harness.host().kept().windows[0].window();
    let host = harness.root::<CaptureHost>();
    harness.settle();

    Ok((harness, window, host))
}

fn put_frame(harness: &mut Harness<CaptureDesk>) {
    let kept = harness.host().kept();
    kept.hands[0].put(frame_texture(kept.ends[0].device()));
}

fn drain_mappings(harness: &mut Harness<CaptureDesk>) -> usize {
    let count = harness.host().kept().ends[0].map();
    harness.settle();

    count
}

#[test]
fn capture_frame_under_real_pace_waits_across_undrawn_cycles_and_encodes_when_drawn() -> Result<(), Unheard> {
    // Catches `capture_frame` failing with `Unshown` on a single transient undrawn cycle under `Pace::Real` instead of
    // completing once the next live frame draws.
    let (mut harness, window, host) = capture_harness()?;
    harness.tell(host, &SendCapture { window, within_nanos: 0 })?;
    harness.settle();

    // Two undrawn cycles must keep the request pending, not fail it.
    harness.advance(Duration::from_millis(16));
    harness.settle();
    harness.advance(Duration::from_millis(16));
    harness.settle();
    assert!(harness.state(host)?.outcomes.is_empty(), "transient undrawn cycles must not fail capture_frame");

    // Next cycle draws the window -> GPU readback maps -> PNG encodes -> Called::Image delivered.
    put_frame(&mut harness);
    harness.advance(Duration::from_millis(16));
    harness.settle();
    assert_eq!(drain_mappings(&mut harness), 1);

    let outcomes = &harness.state(host)?.outcomes;
    assert_eq!(outcomes.len(), 1);
    assert!(
        matches!(&outcomes[0], Outcome::Image { png_bytes, .. } if *png_bytes > 8),
        "expected encoded PNG, got {outcomes:?}"
    );

    Ok(())
}

#[test]
fn capture_frame_under_real_pace_respects_tighter_caller_within_deadline() -> Result<(), Unheard> {
    // Catches `CaptureTool::pace_read` dropping the caller's `.within(...)` deadline or stretching it out to the 2s
    // internal wait cap.
    let (mut harness, window, host) = capture_harness()?;
    harness.tell(host, &SendCapture { window, within_nanos: 200_000_000 })?;
    harness.settle();

    // At 100ms, still waiting.
    harness.advance(Duration::from_millis(100));
    harness.settle();
    assert!(harness.state(host)?.outcomes.is_empty(), "must not expire before caller's 200ms deadline");

    // Past 200ms, expires cleanly without waiting 2s.
    harness.advance(Duration::from_millis(150));
    harness.settle();
    let outcomes = &harness.state(host)?.outcomes;
    assert_eq!(outcomes.len(), 1);
    assert!(
        matches!(outcomes[0], Outcome::Expired | Outcome::Refused(_)),
        "expected caller expiry at 200ms, got {outcomes:?}"
    );

    Ok(())
}

#[test]
fn capture_frame_under_real_pace_expires_at_cap_when_window_stays_undrawn() -> Result<(), Unheard> {
    // Catches `capture_frame` with `Due::Never` (or a long deadline) hanging forever on a covered Wayland window, or
    // failing to translate the internal cap expiry into `unread(ReadRefused::Unshown)`.
    let (mut harness, window, host) = capture_harness()?;
    harness.tell(host, &SendCapture { window, within_nanos: 0 })?;
    harness.settle();

    // Still pending halfway through the 2s cap.
    harness.advance(Duration::from_secs(1));
    harness.settle();
    assert!(harness.state(host)?.outcomes.is_empty(), "must remain pending before 2s cap");

    // Past CAPTURE_WAIT_NANOS, CaptureTool translates the capped readback expiry into Unshown.
    harness.advance(Duration::from_nanos(CAPTURE_WAIT_NANOS));
    harness.settle();
    let outcomes = &harness.state(host)?.outcomes;
    assert_eq!(outcomes, &[Outcome::Refused(Str::from_static(unread(ReadRefused::Unshown)))]);

    // A later drawn frame must NOT trigger a stale GPU copy for the expired readback.
    put_frame(&mut harness);
    harness.advance(Duration::from_millis(16));
    harness.settle();
    assert_eq!(drain_mappings(&mut harness), 0, "expired NextFrame must be pruned before later draws");

    Ok(())
}

#[test]
fn capture_frame_under_real_pace_expires_when_pacer_switches_to_held() -> Result<(), Unheard> {
    // Catches a `Pace::Real -> Pace::Held` transition while `CaptureTool` is awaiting `Readable::NextFrame` stranding
    // the request forever: ADR-0041 wall-clock expiry still fires and answers `Unshown`.
    let (mut harness, window, host) = capture_harness()?;
    let pacer = harness.root::<Pacer>();

    harness.tell(host, &SendCapture { window, within_nanos: 0 })?;
    harness.settle();

    // Switch pacer to Held while the NextFrame readback is already buffered in Renderer.
    let set = harness.ask(pacer, &SetPace { pace: Pace::Held })?;
    harness.settle();
    assert!(matches!(harness.answer(set)?, Answered::Yes(_)));

    // Advance wall-clock time past CAPTURE_WAIT_NANOS with no frames drawn.
    harness.advance(Duration::from_nanos(CAPTURE_WAIT_NANOS + 50_000_000));
    harness.settle();
    assert_eq!(
        harness.state(host)?.outcomes,
        vec![Outcome::Refused(Str::from_static(unread(ReadRefused::Unshown)))],
        "switching Pacer to Held while waiting on NextFrame must still expire cleanly"
    );

    Ok(())
}

#[test]
fn capture_frame_under_held_pace_reads_last_frame_immediately_and_forwards_deadline() -> Result<(), Unheard> {
    // Catches `CaptureTool` using `NextFrame` under `Pace::Held` (which would stall waiting for an unadvanced cycle)
    // or dropping `Readable::Last` behavior for drawn and undrawn windows.
    let (mut harness, window, host) = capture_harness()?;
    let pacer = harness.root::<Pacer>();

    // Switch to Held before any frame has drawn -> immediate Undrawn refusal.
    let set = harness.ask(pacer, &SetPace { pace: Pace::Held })?;
    harness.settle();
    assert!(matches!(harness.answer(set)?, Answered::Yes(_)));

    harness.tell(host, &SendCapture { window, within_nanos: 500_000_000 })?;
    harness.settle();
    assert_eq!(
        harness.state(host)?.outcomes,
        vec![Outcome::Refused(Str::from_static(unread(ReadRefused::Undrawn)))],
        "held clock with no prior frame refuses Undrawn immediately"
    );

    // Draw one frame so `windowed.last` is populated, then capture under Held with a caller deadline -> immediate PNG.
    put_frame(&mut harness);
    harness.advance(Duration::from_millis(16));
    harness.settle();
    assert_eq!(drain_mappings(&mut harness), 0);

    harness.tell(host, &SendCapture { window, within_nanos: 500_000_000 })?;
    harness.settle();
    assert_eq!(drain_mappings(&mut harness), 1, "held clock reads Readable::Last immediately without another cycle");

    let outcomes = &harness.state(host)?.outcomes;
    assert_eq!(outcomes.len(), 2);
    assert!(
        matches!(&outcomes[1], Outcome::Image { png_bytes, .. } if *png_bytes > 8),
        "expected PNG from Readable::Last under Pace::Held, got {outcomes:?}"
    );

    Ok(())
}
