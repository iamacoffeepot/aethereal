//! Demand-driven idle frame skipping and pure-uniform offscreen effect caching (ADR-0021, ADR-0053).

use crate::Gpu;
use crate::draw_list::DrawList;
use crate::effect::{CreateEffect, Effected};
use crate::frame::{CreateFrame, Does, Ends, FrameId, Framed, PassSpec, RunFrameOnce, SetFramePaused, Size, Target};
use crate::host::renderer::{Renderer, RendererConfig};
use crate::mapping::{Mapped, Mapping};
use crate::pass::Pass;
use crate::placement::{Bind, Resource};
use crate::program::{Binding, BindingKind, Blend, ProgramId};
use crate::readback::{Pixels, ReadBack, Readable};
use crate::shape::{ColourFormat, Shape};
use crate::stats::{FrameBudget, FrameDrawing, FrameStats, SubscribeFrameStats};
use crate::surface::{Front, Fronting, Handing, Present, WindowFormat};
use crate::texture::TextureFormat;
use crate::uniforms::{CreateUniforms, Uniformed, UniformsId, WriteUniforms};
use aethereal_actor::{Answered, Beginning, Fault, Render, Requests, Turn, actor, path};
use aethereal_data::{Bound, Plain, Str, text};
use aethereal_substrate::harness::{Harness, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, Feed, Host, Unbuilt};
use aethereal_window::{InitialWindows, Mode, Opening, Surface, WindowFeed, WindowId, Windows};
use core::any::Any;
use core::time::Duration;

const SURFACE: Surface = Surface { width: 4, height: 4, scale: 1.0 };

const EFFECT_WGSL: &str = r"
struct Uniforms {
    tint: vec4<f32>,
}
@group(1) @binding(0) var<uniform> uniforms: Uniforms;
@fragment
fn shade(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    return uniforms.tint + vec4<f32>(uv, 0.0, 0.0);
}
";

#[derive(Plain)]
#[kind(name = "aether.render.test.idle_effect_pass")]
struct IdleEffectPass;

impl Pass for IdleEffectPass {}

#[derive(Plain)]
#[kind(name = "aether.render.test.idle_watcher_config")]
struct WatcherConfig;

#[derive(Plain)]
#[kind(name = "aether.render.test.idle_make_effect")]
struct MakeEffect;

#[derive(Plain)]
#[kind(name = "aether.render.test.idle_touch_uniform")]
struct TouchUniform {
    value: f32,
}

#[derive(Plain)]
#[kind(name = "aether.render.test.idle_touch_list")]
struct TouchList;

/// Has the watcher pause the effect's frame, or have it run again.
#[derive(Plain)]
#[kind(name = "aether.render.test.idle_pause_effect")]
struct PauseEffect {
    is_paused: bool,
}

/// Has the watcher arm the effect's frame to run once and pause itself.
#[derive(Plain)]
#[kind(name = "aether.render.test.idle_run_effect_once")]
struct RunEffectOnce;

#[derive(Plain)]
#[kind(name = "aether.render.test.idle_make_stage")]
enum MakeStage {
    Effect,
    Uniforms(ProgramId),
    Frame,
}

#[derive(Plain, Clone, Copy)]
#[kind(name = "aether.render.test.idle_effect_uniforms")]
enum EffectUniforms {
    Unmade,
    Made(UniformsId),
}

#[derive(Debug, Plain, Clone, Copy, PartialEq, Eq)]
#[kind(name = "aether.render.test.idle_effect_frame")]
enum EffectFrame {
    Unmade,
    Made(FrameId),
}

#[derive(Bound)]
#[kind(name = "aether.render.test.idle_watcher")]
struct IdleWatcher {
    stats: Vec<FrameStats>,
    uniforms: EffectUniforms,
    frame: EffectFrame,
}

#[actor(depends(Renderer))]
impl IdleWatcher {
    fn begin(_: WatcherConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<Renderer>(())).send(&SubscribeFrameStats)?;

        Ok(Self { stats: Vec::new(), uniforms: EffectUniforms::Unmade, frame: EffectFrame::Unmade })
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
    fn frame_stats(&mut self, stats: FrameStats, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.stats.push(stats);

        Ok(())
    }

    #[tell]
    fn make_effect(&mut self, _: MakeEffect, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Ok(wgsl) = turn.put(EFFECT_WGSL.as_bytes().to_vec()) else {
            return Ok(());
        };
        let create = CreateEffect {
            wgsl,
            fragment: Str::from_static("shade"),
            reads: Vec::new(),
            bindings: vec![Binding { group: 1, binding: 0, kind: BindingKind::Uniform { bytes: 16 } }],
            blend: Blend::Opaque,
            shape: Shape::flat(ColourFormat::Rgba8),
        };
        turn.to(path::<Renderer>(())).ask(&create, &MakeStage::Effect)?;

        Ok(())
    }

    #[tell]
    fn touch_uniform(&mut self, touch: TouchUniform, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let EffectUniforms::Made(uniforms) = self.uniforms else {
            return Ok(());
        };
        let mut raw = Vec::with_capacity(16);
        for word in [touch.value, 0.0_f32, 0.0_f32, 1.0_f32] {
            raw.extend_from_slice(&word.to_le_bytes());
        }
        if let Ok(bytes) = turn.put(raw) {
            turn.to(path::<Renderer>(())).send(&WriteUniforms { uniforms, first: 0, bytes })?;
        }

        Ok(())
    }

    #[tell]
    fn touch_list(&mut self, _: TouchList, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path::<Renderer>(())).send(&DrawList { entries: Vec::new() })?;

        Ok(())
    }

    #[tell]
    fn pause_effect(&mut self, pause: PauseEffect, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let EffectFrame::Made(frame) = self.frame else {
            return Ok(());
        };
        turn.to(path::<Renderer>(())).send(&SetFramePaused { frame, is_paused: pause.is_paused })?;

        Ok(())
    }

    #[tell]
    fn run_effect_once(&mut self, _: RunEffectOnce, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let EffectFrame::Made(frame) = self.frame else {
            return Ok(());
        };
        turn.to(path::<Renderer>(())).send(&RunFrameOnce { frame })?;

        Ok(())
    }

    #[answer]
    fn effected(
        &mut self,
        (answered, _): (Answered<Effected>, MakeStage),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Effected::Made(made)) = answered else {
            return Ok(());
        };
        let Ok(bytes) = turn.put(vec![0_u8; 16]) else {
            return Ok(());
        };
        turn.to(path::<Renderer>(())).ask(&CreateUniforms { bytes }, &MakeStage::Uniforms(made.program()))?;

        Ok(())
    }

    #[answer]
    fn uniformed(
        &mut self,
        (answered, stage): (Answered<Uniformed>, MakeStage),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Uniformed::Made(uniforms)) = answered else {
            return Ok(());
        };
        let MakeStage::Uniforms(program) = stage else {
            return Ok(());
        };
        self.uniforms = EffectUniforms::Made(uniforms);
        let pass = Does::Effect {
            program,
            reads: Vec::new(),
            into: Target::End,
            bindings: vec![Bind { group: 1, binding: 0, to: Resource::Uniforms(uniforms) }],
        };
        let create = CreateFrame {
            ends: Ends::Texture { size: Size { width: 4, height: 4 }, format: TextureFormat::Rgba8 },
            targets: Vec::new(),
            passes: vec![PassSpec::of::<IdleEffectPass>(pass)],
        };
        turn.to(path::<Renderer>(())).ask(&create, &MakeStage::Frame)?;

        Ok(())
    }

    #[answer]
    #[allow(clippy::unnecessary_wraps, reason = "actor answer handler returns Result")]
    fn framed(&mut self, (answered, _): (Answered<Framed>, MakeStage), _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Answered::Yes(Framed::Texture { frame, .. }) = answered {
            self.frame = EffectFrame::Made(frame);
        }

        Ok(())
    }
}

desk!(
    struct IdleDesk(IdleKept);
);

#[derive(Default)]
struct IdleKept {
    windows: Vec<WindowFeed>,
    device: Option<wgpu::Device>,
    fronting: Option<Fronting>,
    hand: Option<Handing>,
    presents: Option<Requests<Present>>,
    mappings: Option<Requests<Mapping>>,
    mapped: Option<Feed<Mapped>>,
    ends: Vec<Box<dyn Any>>,
}

impl Bootstrap<IdleDesk> for Windows {
    const SECTION: &'static str = "windows";
    type Settings = ();
    type Needs = ();
    type Provides = (InitialWindows,);

    async fn bootstrap(
        (): (),
        (): (),
        cx: &mut Bootstrapping<'_, IdleDesk, Self>,
    ) -> Result<(InitialWindows,), Unbuilt> {
        let mut opening = Opening::new(cx.source(), cx.controller());
        let first = opening.open(text!("idle"), SURFACE, Mode::Windowed, true);
        let (config, hosting) = opening.config();
        cx.begin(&(), config)?;

        let windows = InitialWindows::found(cx, first.window(), &[])?;
        cx.host().windows.push(first);
        cx.host().ends.push(Box::new(hosting));

        Ok((windows,))
    }
}

impl Bootstrap<IdleDesk> for Renderer {
    const SECTION: &'static str = "renderer";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, IdleDesk, Self>,
    ) -> Result<(), Unbuilt> {
        let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let gpu = cx.hand(Gpu::new(device.clone(), queue));
        let (front, fronting) = Front::new(FrameBudget::UNTOLD);
        let _ = windows;
        let window = cx.host().windows[0].window();
        let hand = fronting.hand(window);
        let front = cx.hand(front);
        let (presenting, presents) = cx.controller();
        let (mapping, mappings) = cx.controller();
        let (mapped, mapped_feed) = cx.source();
        let (surfaced, surfaced_feed) = cx.source();
        let drawn = vec![WindowFormat { window, format: ColourFormat::Bgra8 }];
        let config =
            RendererConfig { gpu, front, presenting, windows: drawn, mapping, mapped, surfaced, roots: Vec::new() };
        cx.begin(&(), config)?;

        let host = cx.host();
        host.device = Some(device);
        host.fronting = Some(fronting);
        host.hand = Some(hand);
        host.presents = Some(presents);
        host.mappings = Some(mappings);
        host.mapped = Some(mapped_feed);
        host.ends.push(Box::new(surfaced_feed));

        Ok(())
    }
}

impl Bootstrap<IdleDesk> for IdleWatcher {
    const SECTION: &'static str = "watcher";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, IdleDesk, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), WatcherConfig)?;

        Ok(())
    }
}

fn texture_of(device: &wgpu::Device, width: u32, height: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bgra8UnormSrgb,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

fn boot() -> Result<(Harness<IdleDesk>, WindowId), Unheard> {
    let program =
        IdleDesk::program().with_cycle::<(Render,)>().root::<Windows>().root::<Renderer>().root::<IdleWatcher>();
    let mut harness = Harness::of(program)?;
    let window = harness.host().kept().windows[0].window();
    harness.settle();

    Ok((harness, window))
}

fn cycle_with(harness: &mut Harness<IdleDesk>, width: u32, height: u32) -> Vec<Present> {
    let device = harness.host().kept().device.as_ref().expect("device").clone();
    harness.host().kept().hand.as_ref().expect("hand").put(texture_of(&device, width, height));
    harness.advance(Duration::from_millis(16));
    harness.settle();

    harness.host().kept().presents.as_ref().expect("presents").take()
}

fn finish_mappings(harness: &mut Harness<IdleDesk>) {
    let requests = harness.host().kept().mappings.as_ref().expect("mappings").take();
    let feed = harness.host().kept().mapped.as_ref().expect("mapped").clone();
    for mapping in requests {
        let feed = feed.clone();
        mapping.start(move |done| {
            let _ = feed.push(done);
        });
    }
    let _ = harness.host().kept().device.as_ref().expect("device").poll(wgpu::PollType::wait_indefinitely());
    harness.settle();
}

#[test]
fn idle_render_skips_redundant_gpu_work_until_scene_mutates_or_readback_asked() -> Result<(), Unheard> {
    // Catches redundant GPU submissions and surface presents on idle ticks, or missed redraws after uniform writes,
    // draw-list updates, surface resizes, or frame readback requests.
    let (mut harness, window) = boot()?;
    let watcher = harness.root::<IdleWatcher>();
    let renderer = harness.root::<Renderer>();

    // First frame always draws and clears the dirty flag.
    assert!(harness.host().kept().fronting.as_ref().expect("fronting").is_dirty());
    let first = cycle_with(&mut harness, 4, 4);
    assert_eq!(first, vec![Present::of(window)]);
    assert!(!harness.host().kept().fronting.as_ref().expect("fronting").is_dirty());
    assert!(matches!(harness.state(watcher)?.stats.last().map(|s| s.drawn), Some(FrameDrawing::Drawn(_))));

    // Second idle cycle with zero mutations skips GPU submission and present.
    let idle = cycle_with(&mut harness, 4, 4);
    assert!(idle.is_empty(), "clean idle frame must not push Present");
    assert_eq!(harness.state(watcher)?.stats.last().map(|s| s.drawn), Some(FrameDrawing::Undrawn));

    // A draw-list update marks dirty and redraws on the next cycle.
    harness.tell(watcher, &TouchList)?;
    harness.settle();
    assert!(harness.host().kept().fronting.as_ref().expect("fronting").is_dirty());
    let after_list = cycle_with(&mut harness, 4, 4);
    assert_eq!(after_list, vec![Present::of(window)]);
    assert!(matches!(harness.state(watcher)?.stats.last().map(|s| s.drawn), Some(FrameDrawing::Drawn(_))));

    // Clean again -> skips.
    assert!(cycle_with(&mut harness, 4, 4).is_empty());

    // Resize (new swapchain dimensions without actor mail) must draw immediately.
    let after_resize = cycle_with(&mut harness, 8, 8);
    assert_eq!(after_resize, vec![Present::of(window)]);
    assert!(cycle_with(&mut harness, 8, 8).is_empty(), "idle after resize skips again");

    // ReadBack::Frame marks dirty, draws, presents, and answers pixels cleanly.
    let read = harness.ask(renderer, &ReadBack { of: Readable::Frame(window) })?;
    harness.settle();
    assert!(harness.host().kept().fronting.as_ref().expect("fronting").is_dirty());
    let after_read = cycle_with(&mut harness, 8, 8);
    assert_eq!(after_read, vec![Present::of(window)]);
    finish_mappings(&mut harness);
    assert!(matches!(harness.answer(read)?, Answered::Yes(Pixels::Read { width: 8, height: 8, .. })));

    Ok(())
}

#[test]
fn pure_uniform_effect_offscreen_frame_skips_when_uniform_unchanged_and_runs_when_written() -> Result<(), Unheard> {
    // Catches offscreen pure-uniform effect passes (like VoidFieldPass) re-running on unrelated UI frames when their
    // uniform buffer did not change, or failing to re-run once WriteUniforms updates them.
    let (mut harness, window) = boot()?;
    let watcher = harness.root::<IdleWatcher>();

    harness.tell(watcher, &MakeEffect)?;
    harness.settle();
    assert_ne!(harness.state(watcher)?.frame, EffectFrame::Unmade, "the offscreen effect frame should be made");

    // Cycle 1: newly created pure-uniform effect frame executes (1 fullscreen effect draw).
    assert_eq!(cycle_with(&mut harness, 4, 4), vec![Present::of(window)]);
    assert!(matches!(
        harness.state(watcher)?.stats.last().map(|s| s.drawn),
        Some(FrameDrawing::Drawn(drawn)) if drawn.draws == 1
    ));

    // Cycle 2: unrelated DrawList mutation triggers main-frame render, but unchanged pure-uniform effect is skipped!
    harness.tell(watcher, &TouchList)?;
    harness.settle();
    assert_eq!(cycle_with(&mut harness, 4, 4), vec![Present::of(window)]);
    assert!(matches!(
        harness.state(watcher)?.stats.last().map(|s| s.drawn),
        Some(FrameDrawing::Drawn(drawn)) if drawn.draws == 0
    ));

    // Cycle 3: WriteUniforms for the effect's uniform buffer dirties and re-runs the offscreen effect pass.
    harness.tell(watcher, &TouchUniform { value: 0.75 })?;
    harness.settle();
    assert_eq!(cycle_with(&mut harness, 4, 4), vec![Present::of(window)]);
    assert!(matches!(
        harness.state(watcher)?.stats.last().map(|s| s.drawn),
        Some(FrameDrawing::Drawn(drawn)) if drawn.draws == 1
    ));

    Ok(())
}

/// The draws of the watcher's last cycle: none for one that drew nothing.
fn last_draws(harness: &mut Harness<IdleDesk>) -> Result<Option<u32>, Unheard> {
    let watcher = harness.root::<IdleWatcher>();
    let last = harness.state(watcher)?.stats.last().map(|stats| stats.drawn);

    Ok(match last {
        Some(FrameDrawing::Drawn(drawn)) => Some(drawn.draws),
        Some(FrameDrawing::Undrawn) | None => None,
    })
}

#[test]
fn a_paused_frame_runs_no_pass_until_its_maker_has_it_run_again() -> Result<(), Unheard> {
    // Catches a paused frame that still runs as the window is drawn, one whose change while it was paused is taken for
    // drawn and never shows, and a frame that an actor pauses though another made it.
    let (mut harness, _) = boot()?;
    let watcher = harness.root::<IdleWatcher>();
    harness.tell(watcher, &MakeEffect)?;
    harness.settle();
    let _ = cycle_with(&mut harness, 4, 4);
    assert_eq!(last_draws(&mut harness)?, Some(1));

    let EffectFrame::Made(frame) = harness.state(watcher)?.frame else {
        panic!("the effect's frame is made");
    };
    let renderer = harness.root::<Renderer>();
    harness.tell(renderer, &SetFramePaused { frame, is_paused: true })?;
    harness.tell(watcher, &TouchUniform { value: 0.25 })?;
    harness.settle();
    let _ = cycle_with(&mut harness, 4, 4);
    assert_eq!(last_draws(&mut harness)?, Some(1), "a stranger pauses nothing");

    harness.tell(watcher, &PauseEffect { is_paused: true })?;
    harness.settle();
    assert!(cycle_with(&mut harness, 4, 4).is_empty(), "a pause by itself changes nothing that is shown");
    harness.tell(watcher, &TouchUniform { value: 0.5 })?;
    harness.settle();
    let _ = cycle_with(&mut harness, 4, 4);
    assert_eq!(last_draws(&mut harness)?, Some(0), "the window alone is drawn");

    harness.tell(watcher, &PauseEffect { is_paused: false })?;
    harness.settle();
    let _ = cycle_with(&mut harness, 4, 4);
    assert_eq!(last_draws(&mut harness)?, Some(1), "it is drawn anew with what was written meanwhile");

    Ok(())
}

#[test]
fn a_run_once_frame_survives_undrawn_cycles_and_pauses_after_drawing() -> Result<(), Unheard> {
    // Catches a one-shot frame cleared by an undrawn cycle before it ever rendered, one that keeps running after its
    // draw, a stranger arming another actor's frame, and an explicit pause failing to cancel an armed one-shot frame.
    let (mut harness, _) = boot()?;
    let watcher = harness.root::<IdleWatcher>();
    harness.tell(watcher, &MakeEffect)?;
    harness.settle();
    let _ = cycle_with(&mut harness, 4, 4);
    assert_eq!(last_draws(&mut harness)?, Some(1));

    let EffectFrame::Made(frame) = harness.state(watcher)?.frame else {
        panic!("the effect's frame is made");
    };
    let renderer = harness.root::<Renderer>();
    harness.tell(watcher, &PauseEffect { is_paused: true })?;
    harness.settle();

    harness.tell(renderer, &RunFrameOnce { frame })?;
    harness.tell(watcher, &TouchUniform { value: 0.25 })?;
    harness.settle();
    let _ = cycle_with(&mut harness, 4, 4);
    assert_eq!(last_draws(&mut harness)?, Some(0), "a stranger arms nothing");

    harness.tell(watcher, &RunEffectOnce)?;
    harness.settle();
    // Undrawn cycles (no window frame handed) must leave the one-shot frame armed.
    harness.advance(Duration::from_millis(16));
    harness.settle();
    assert_eq!(last_draws(&mut harness)?, None);

    let _ = cycle_with(&mut harness, 4, 4);
    assert_eq!(last_draws(&mut harness)?, Some(1), "it draws once when a render actually runs");

    harness.tell(watcher, &TouchUniform { value: 0.75 })?;
    harness.settle();
    let _ = cycle_with(&mut harness, 4, 4);
    assert_eq!(last_draws(&mut harness)?, Some(0), "it pauses itself after drawing");

    harness.tell(watcher, &RunEffectOnce)?;
    harness.tell(watcher, &PauseEffect { is_paused: true })?;
    harness.tell(watcher, &TouchList)?;
    harness.settle();
    let _ = cycle_with(&mut harness, 4, 4);
    assert_eq!(last_draws(&mut harness)?, Some(0), "an explicit pause cancels an armed one-shot");

    Ok(())
}
