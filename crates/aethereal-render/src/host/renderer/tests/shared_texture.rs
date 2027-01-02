//! Zero-copy shared GPU texture adoption, in-place rebind, dirty marking, and release tests (ADR-0077 Phase C).

use crate::effect::{CreateEffect, Effected};
use crate::frame::{CreateFrame, Does, Ends, Framed, PassSpec, Size, Target};
use crate::host::test_gpu;
use crate::mapping::{Mapped, Mapping};
use crate::pass::Pass;
use crate::placement::{Bind, Filter, Resource as BindResource, Sampling, Wrap};
use crate::program::{Binding, BindingKind, Blend, ProgramId};
use crate::readback::{Pixels, ReadBack, Readable};
use crate::rendering::Release;
use crate::shape::{ColourFormat, Shape};
use crate::stats::FrameBudget;
use crate::surface::{Front, Present, Surfaced};
use crate::texture::{TextureFormat, TextureId};
use crate::{
    AdoptSharedTexture, Gpu, MarkSharedTextureDirty, RebindSharedTexture, Renderer, RendererConfig, SharedTexture,
    SharedTextureAdopted, SharedTextureRebound, SharedTextureRefused,
};
use aethereal_actor::{
    Answered, Beginning, Fault, Given, Handle, Prepare, Render, Requests, Resource, Source, Table, Tick, Time, Turn,
    WallTime, actor, path,
};
use aethereal_data::{ActorPath, Bound, Kind, PathSegment, Plain, text};
use aethereal_substrate::{Clock, Engine, Feed};
use core::num::NonZeroUsize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.test.sample_shared")]
struct SampleShared;
impl Pass for SampleShared {}

const SAMPLE_2D_WGSL: &str = "
@group(1) @binding(0) var shared_tex: texture_2d<f32>;
@group(1) @binding(1) var shared_sampler: sampler;

@fragment
fn shade(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return textureSample(shared_tex, shared_sampler, vec2<f32>(0.5, 0.5));
}
";

struct TestTextures(Vec<wgpu::Texture>);
impl Resource for TestTextures {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.test.shared_cmd")]
enum DriverCmd {
    Adopt { slot: u32 },
    Rebind { id: TextureId, slot: u32 },
    Touch { texture: TextureId },
    Release { texture: TextureId },
    Read,
}

#[derive(Bound)]
#[kind(name = "aether.render.test.shared_driver_config")]
struct SharedDriverConfig {
    commands: Given<Source<DriverCmd>>,
    textures: Given<TestTextures>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.test.shared_ctx")]
enum DriverCtx {
    Adopt,
    Effect,
    Frame,
    Rebind,
    Read,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.test.shared_phase")]
enum DriverPhase {
    #[default]
    Idle,
    MakingEffect {
        adopted: TextureId,
    },
    MakingFrame {
        adopted: TextureId,
        effect: ProgramId,
    },
    Ready {
        adopted: TextureId,
        end: TextureId,
    },
}

#[derive(Bound)]
#[kind(name = "aether.render.test.shared_driver")]
struct SharedDriver {
    _commands: Handle<Source<DriverCmd>>,
    textures: Handle<TestTextures>,
    phase: DriverPhase,
    last_adopt: Vec<SharedTextureAdopted>,
    last_rebind: Vec<SharedTextureRebound>,
    last_pixels: Vec<Vec<u8>>,
}

#[actor(depends(Renderer))]
impl SharedDriver {
    fn begin(config: SharedDriverConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let commands = turn.take(config.commands)?;
        let textures = turn.take(config.textures)?;

        Ok(Self {
            _commands: commands,
            textures,
            phase: DriverPhase::Idle,
            last_adopt: Vec::new(),
            last_rebind: Vec::new(),
            last_pixels: Vec::new(),
        })
    }

    #[tell]
    fn command(&mut self, cmd: DriverCmd, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match cmd {
            DriverCmd::Adopt { slot } => {
                let raw = turn.resource(&self.textures)?.0[slot as usize].clone();
                let handle = turn.keep(SharedTexture(raw))?;
                let texture = turn.give(handle)?;
                turn.to(path::<Renderer>(())).ask(&AdoptSharedTexture { texture }, &DriverCtx::Adopt)?;
            }
            DriverCmd::Rebind { id, slot } => {
                let raw = turn.resource(&self.textures)?.0[slot as usize].clone();
                let handle = turn.keep(SharedTexture(raw))?;
                let texture = turn.give(handle)?;
                turn.to(path::<Renderer>(())).ask(&RebindSharedTexture { id, texture }, &DriverCtx::Rebind)?;
            }
            DriverCmd::Touch { texture } => {
                turn.to(path::<Renderer>(())).send(&MarkSharedTextureDirty { texture })?;
            }
            DriverCmd::Release { texture } => {
                turn.to(path::<Renderer>(())).send(&Release::Texture(texture))?;
            }
            DriverCmd::Read => {
                if let DriverPhase::Ready { end, .. } = self.phase {
                    turn.to(path::<Renderer>(())).ask(&ReadBack { of: Readable::Texture(end) }, &DriverCtx::Read)?;
                }
            }
        }

        Ok(())
    }

    #[answer]
    fn on_adopted(
        &mut self,
        (answered, _): (Answered<SharedTextureAdopted>, DriverCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(adopted) = answered else {
            return Ok(());
        };
        self.last_adopt.push(adopted);
        let SharedTextureAdopted::Adopted(texture) = adopted else {
            return Ok(());
        };
        let Ok(wgsl) = turn.put(SAMPLE_2D_WGSL.as_bytes()) else {
            panic!("blob put");
        };
        let create = CreateEffect {
            wgsl,
            fragment: text!("shade"),
            reads: Vec::new(),
            bindings: vec![
                Binding { group: 1, binding: 0, kind: BindingKind::Texture },
                Binding { group: 1, binding: 1, kind: BindingKind::Sampler },
            ],
            blend: Blend::Opaque,
            shape: Shape::flat(ColourFormat::Rgba8),
        };
        turn.to(path::<Renderer>(())).ask(&create, &DriverCtx::Effect)?;
        self.phase = DriverPhase::MakingEffect { adopted: texture };

        Ok(())
    }

    #[answer]
    fn on_effected(
        &mut self,
        (answered, _): (Answered<Effected>, DriverCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Effected::Made(made)) = answered else {
            return Ok(());
        };
        let DriverPhase::MakingEffect { adopted } = self.phase else {
            return Ok(());
        };
        let sampling = Sampling { filter: Filter::Nearest, wrap: Wrap::Clamp };
        let frame = CreateFrame {
            ends: Ends::Texture { size: Size { width: 4, height: 4 }, format: TextureFormat::Rgba8 },
            targets: Vec::new(),
            passes: vec![PassSpec::of::<SampleShared>(Does::Effect {
                program: made.program(),
                reads: Vec::new(),
                into: Target::End,
                bindings: vec![
                    Bind { group: 1, binding: 0, to: BindResource::Texture(adopted) },
                    Bind { group: 1, binding: 1, to: BindResource::Sampler(sampling) },
                ],
            })],
        };
        turn.to(path::<Renderer>(())).ask(&frame, &DriverCtx::Frame)?;
        self.phase = DriverPhase::MakingFrame { adopted, effect: made.program() };

        Ok(())
    }

    #[answer]
    fn on_framed(&mut self, (answered, _): (Answered<Framed>, DriverCtx), _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Answered::Yes(Framed::Texture { texture, .. }) = answered else {
            return Ok(());
        };
        let DriverPhase::MakingFrame { adopted, .. } = self.phase else {
            return Ok(());
        };
        self.phase = DriverPhase::Ready { adopted, end: texture };

        Ok(())
    }

    #[answer]
    fn on_rebound(
        &mut self,
        (answered, _): (Answered<SharedTextureRebound>, DriverCtx),
        _: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Answered::Yes(rebound) = answered {
            self.last_rebind.push(rebound);
        }

        Ok(())
    }

    #[answer]
    fn on_pixels(
        &mut self,
        (answered, _): (Answered<Pixels>, DriverCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Answered::Yes(Pixels::Read { pixels, .. }) = answered {
            self.last_pixels.push(turn.read(&pixels).to_vec());
        }

        Ok(())
    }
}

struct ZeroClock;
impl Clock for ZeroClock {
    fn nanos(&self) -> u64 {
        0
    }
}

struct TestRig {
    _fronting: crate::surface::Fronting,
    presents: Requests<Present>,
    mapping_requests: Requests<Mapping>,
    mapped_feed: Feed<Mapped>,
    _surfaced_feed: Feed<Surfaced>,
}

impl TestRig {
    fn pump_mappings(&self, device: &wgpu::Device) {
        let requests = self.mapping_requests.take();
        if requests.is_empty() {
            return;
        }
        for mapping in requests {
            let feed = self.mapped_feed.clone();
            mapping.start(move |done| {
                let _ = feed.push(done);
            });
        }

        let _ = device.poll(wgpu::PollType::wait_indefinitely());
    }
}

fn open_test_engine(gpu: Gpu) -> (Engine, TestRig) {
    let mut engine =
        Engine::new(NonZeroUsize::MIN, 1 << 20, 1 << 20, 16 << 20, 16).with_cycle::<(Tick, Prepare, Render)>().ready();
    let gpu = engine.hand(gpu);
    let (front, fronting) = Front::new(FrameBudget::UNTOLD);
    let front = engine.hand(front);
    let (presenting, presents) = engine.controller();
    let (mapping, mapping_requests) = engine.controller();
    let (mapped, mapped_feed) = engine.source();
    let (surfaced, surfaced_feed) = engine.source();
    engine
        .add_root::<Renderer>(
            &(),
            RendererConfig {
                gpu,
                front,
                presenting,
                windows: Vec::new(),
                mapping,
                mapped,
                surfaced,
                roots: Vec::new(),
            },
        )
        .expect("add Renderer");

    (engine, TestRig { _fronting: fronting, presents, mapping_requests, mapped_feed, _surfaced_feed: surfaced_feed })
}

fn settle(engine: &mut Engine) {
    for _ in 0..64 {
        engine.bring();
        if engine.is_idle() {
            break;
        }
        engine.step(Time::ZERO, WallTime::ZERO, &ZeroClock);
    }
}

fn create_bgra_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    size: u32,
    bgra: [u8; 4],
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    let extent = wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 1 };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test-shared-bgra"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bgra8Unorm,
        usage,
        view_formats: &[],
    });
    if usage.contains(wgpu::TextureUsages::COPY_DST) {
        let pixels: Vec<u8> = bgra.into_iter().cycle().take((size * size * 4) as usize).collect();
        queue.write_texture(
            texture.as_image_copy(),
            &pixels,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size * 4), rows_per_image: Some(size) },
            extent,
        );
    }

    texture
}

#[test]
fn adopt_shared_texture_validates_usage_and_format_and_draws_zero_copy_on_real_gpu() {
    // Catches broken Given<SharedTexture> handoff, missing TEXTURE_BINDING/format validation, BGRA sampling mismatch,
    // stale bind groups after in-place RebindSharedTexture, or leaked textures after Release::Texture.
    let Some((device, queue, _adapter)) = test_gpu::primary("shared texture zero-copy adoption test") else {
        return;
    };

    let no_binding = create_bgra_texture(&device, &queue, 4, [0; 4], wgpu::TextureUsages::RENDER_ATTACHMENT);
    let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test-depth"),
        size: wgpu::Extent3d { width: 4, height: 4, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let coral = create_bgra_texture(
        &device,
        &queue,
        4,
        [16, 96, 240, 255],
        wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
    );
    let emerald = create_bgra_texture(
        &device,
        &queue,
        8,
        [64, 224, 32, 255],
        wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
    );

    let gpu = Gpu::new(device.clone(), queue.clone());
    let (mut engine, rig) = open_test_engine(gpu);
    let (commands, feed) = engine.source::<DriverCmd>();
    let textures = engine.hand(TestTextures(vec![no_binding, depth_tex, coral, emerald]));
    engine.add_root::<SharedDriver>(&(), SharedDriverConfig { commands, textures }).expect("add SharedDriver");
    let driver = Table::resolve(engine.table(), &ActorPath::from_root(&PathSegment::new(SharedDriver::NAME, &())))
        .expect("resolve SharedDriver");
    engine.start();
    settle(&mut engine);

    // 1. Texture missing TEXTURE_BINDING is refused cleanly.
    feed.push(DriverCmd::Adopt { slot: 0 }).expect("push bad usage");
    settle(&mut engine);
    let state = engine.state::<SharedDriver>(driver).expect("driver state");
    assert_eq!(
        state.last_adopt.last(),
        Some(&SharedTextureAdopted::Refused(SharedTextureRefused::MissingTextureBinding))
    );

    // 2. Unsupported format (Depth32Float) is refused cleanly.
    feed.push(DriverCmd::Adopt { slot: 1 }).expect("push depth");
    settle(&mut engine);
    let state = engine.state::<SharedDriver>(driver).expect("driver state");
    assert_eq!(state.last_adopt.last(), Some(&SharedTextureAdopted::Refused(SharedTextureRefused::UnsupportedFormat)));

    // 3. Valid same-device Bgra8Unorm texture (coral RGBA [240, 96, 16, 255] -> BGRA [16, 96, 240, 255]) draws zero-copy.
    feed.push(DriverCmd::Adopt { slot: 2 }).expect("push adopt");
    settle(&mut engine);

    let adopted_id = match engine.state::<SharedDriver>(driver).expect("driver state").phase {
        DriverPhase::Ready { adopted, .. } => adopted,
        other => panic!("expected SharedDriver Ready with adopted texture, got {other:?}"),
    };

    // Draw parent offscreen frame sampling adopted shared texture and read back.
    engine.cycle(Time::from_nanos(16_666_667));
    settle(&mut engine);
    let _ = rig.presents.take();
    feed.push(DriverCmd::Read).expect("push read");
    settle(&mut engine);
    rig.pump_mappings(&device);
    settle(&mut engine);

    let first_pixels = engine
        .state::<SharedDriver>(driver)
        .expect("driver state")
        .last_pixels
        .last()
        .expect("first readback pixels")
        .clone();
    assert_eq!(
        &first_pixels[0..4],
        &[240, 96, 16, 255],
        "parent quad must sample adopted BGRA texture with exact RGBA channels"
    );

    // 4. Resize/rebind in place to a new 8x8 emerald texture (RGBA [32, 224, 64, 255] -> BGRA [64, 224, 32, 255]).
    feed.push(DriverCmd::Rebind { id: adopted_id, slot: 3 }).expect("push rebind");
    feed.push(DriverCmd::Touch { texture: adopted_id }).expect("push touch");
    settle(&mut engine);
    assert_eq!(
        engine.state::<SharedDriver>(driver).expect("driver state").last_rebind,
        vec![SharedTextureRebound::Rebound]
    );

    // Draw again WITHOUT recreating the effect or frame — rebind must update bind groups in place!
    engine.cycle(Time::from_nanos(33_333_334));
    settle(&mut engine);
    let _ = rig.presents.take();
    feed.push(DriverCmd::Read).expect("push second read");
    settle(&mut engine);
    rig.pump_mappings(&device);
    settle(&mut engine);

    let second_pixels = engine
        .state::<SharedDriver>(driver)
        .expect("driver state")
        .last_pixels
        .last()
        .expect("second readback pixels")
        .clone();
    assert_eq!(
        &second_pixels[0..4],
        &[32, 224, 64, 255],
        "in-place RebindSharedTexture must update existing bind groups to sample the new resized texture"
    );

    // 5. Release adopted texture cleanly.
    feed.push(DriverCmd::Release { texture: adopted_id }).expect("push release");
    settle(&mut engine);
    feed.push(DriverCmd::Rebind { id: adopted_id, slot: 3 }).expect("push rebind after release");
    settle(&mut engine);
    assert_eq!(
        engine.state::<SharedDriver>(driver).expect("driver state").last_rebind.last(),
        Some(&SharedTextureRebound::Refused(SharedTextureRefused::UnknownTexture))
    );
}
