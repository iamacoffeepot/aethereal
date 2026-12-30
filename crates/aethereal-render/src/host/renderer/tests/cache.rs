//! Verifies bounded LRU eviction and transparent `wgpu::ShaderModule` + draw/effect/compute pipeline caching inside
//! [`Renderer`](crate::rendering::Renderer) (Bloomery ADR-0009).

use super::super::cache::{BoundedLru, ComputePipelineKey, DrawPipelineKey, EffectPipelineKey};
use super::super::pipelines::{
    compute_pipeline_with_module, effect_pipeline_with_modules, pipeline_with_module, validated,
};
use super::{blob, kept};
use crate::compute::{ComputeId, Computed, CreateCompute};
use crate::effect::{CreateEffect, Effected, MadeEffect};
use crate::host::Gpu;
use crate::host::check::effect::{self, COVER};
use crate::host::check::{compute, program};
use crate::host::renderer::RendererConfig;
use crate::host::surface::Front;
use crate::mesh::{Attribute, VertexFormat, VertexLayout};
use crate::program::{Blend, Coverage, CreateProgram, Cull, Depth, Fixed, ProgramId, Programmed};
use crate::rendering::{Release, Renderer};
use crate::shape::{ColourFormat, Shape};
use crate::stats::FrameBudget;
use aethereal_actor::{ActorRef, Answered, Beginning, Fault, Render, Turn, actor, path};
use aethereal_data::{Bound, Plain, text};
use aethereal_substrate::harness::{Harness, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_window::{Opening, Windows};
use core::any::Any;

const DRAW_WGSL: &str = "
@vertex
fn vs(@location(0) pos: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4<f32>(pos, 0.0, 1.0);
}

@fragment
fn fs() -> @location(0) vec4<f32> {
    return vec4<f32>(1.0, 0.5, 0.25, 1.0);
}
";

const EFFECT_A_WGSL: &str = "
@fragment
fn shade() -> @location(0) vec4<f32> {
    return vec4<f32>(0.2, 0.4, 0.6, 1.0);
}
";

const EFFECT_B_WGSL: &str = "
@fragment
fn shade() -> @location(0) vec4<f32> {
    return vec4<f32>(0.8, 0.1, 0.3, 1.0);
}
";

const COMPUTE_WGSL: &str = "
@compute @workgroup_size(1, 1, 1)
fn main() {}
";

#[test]
fn bounded_lru_evicts_least_recently_used_entry_and_updates_recency_on_hit() {
    // Catches unbounded shader cache growth or evicting hot entries instead of the least-recently-used entry.
    let mut lru = BoundedLru::new(2);
    lru.insert("a", 1u32);
    lru.insert("b", 2u32);
    assert_eq!(lru.len(), 2);

    // Touch "a" so "b" becomes least recently used.
    assert_eq!(lru.get("a"), Some(1));
    lru.insert("c", 3u32);

    assert_eq!(lru.len(), 2);
    assert_eq!(lru.get("b"), None);
    assert_eq!(lru.get("a"), Some(1));
    assert_eq!(lru.get("c"), Some(3));
}

#[test]
fn pipeline_cache_reuses_identical_pipelines_and_shared_shader_modules_across_variants() {
    // Catches repeated shader/pipeline compilation across identical tabs, missed ShaderModule reuse across pipeline
    // state variants (or the shared COVER vertex shader across effects), or cache poisoning on invalid WGSL.
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let gpu = Gpu::new(device, queue);
    let mut kept = kept(gpu.device());
    let shape = Shape::flat(ColourFormat::Rgba8);
    let layout = VertexLayout {
        stride: 8,
        attributes: vec![Attribute { location: 0, format: VertexFormat::Float32x2, offset: 0 }],
    };

    // 1. Two identical draw pipeline requests compile 1 shader + 1 draw pipeline, with the second hitting the cache.
    let draw_opaque = CreateProgram::new(blob(), text!("vs"), text!("fs"), layout.clone(), shape);
    let draw_opaque_key = DrawPipelineKey::new(DRAW_WGSL.as_bytes().to_vec(), &draw_opaque);
    assert!(kept.pipelines.get_draw(&draw_opaque_key).is_none());

    let checked_opaque = program::check(&draw_opaque, DRAW_WGSL, &gpu.device().limits()).expect("valid draw shader");
    let cached_shader = kept.pipelines.get_shader(&checked_opaque);
    assert!(cached_shader.is_none());
    let (made_opaque, compiled_shader) = validated(gpu.device(), || {
        pipeline_with_module(&gpu, &draw_opaque, &checked_opaque, cached_shader, kept.picker.layout())
    })
    .expect("validated opaque draw pipeline");
    kept.pipelines.insert_shader(checked_opaque.clone(), compiled_shader.expect("compiled shader module"));
    kept.pipelines.insert_draw(draw_opaque_key.clone(), made_opaque);

    assert!(kept.pipelines.get_draw(&draw_opaque_key).is_some(), "identical draw descriptor must hit pipeline cache");

    // 2. Same WGSL with Blend::Alpha misses draw pipeline cache but hits ShaderModule cache.
    let mut draw_alpha = CreateProgram::new(blob(), text!("vs"), text!("fs"), layout, shape);
    draw_alpha.state = Fixed::uniform(Blend::Alpha, Depth::Off, Cull::None, Coverage::Off);
    let draw_alpha_key = DrawPipelineKey::new(DRAW_WGSL.as_bytes().to_vec(), &draw_alpha);
    assert!(kept.pipelines.get_draw(&draw_alpha_key).is_none());

    let checked_alpha = program::check(&draw_alpha, DRAW_WGSL, &gpu.device().limits()).expect("valid alpha shader");
    assert_eq!(checked_alpha, checked_opaque);
    let reused_shader = kept.pipelines.get_shader(&checked_alpha);
    assert!(reused_shader.is_some(), "same checked WGSL must reuse compiled ShaderModule");
    let (made_alpha, new_shader) = validated(gpu.device(), || {
        pipeline_with_module(&gpu, &draw_alpha, &checked_alpha, reused_shader, kept.picker.layout())
    })
    .expect("validated alpha draw pipeline");
    assert!(new_shader.is_none(), "no second ShaderModule compilation when cached");
    kept.pipelines.insert_draw(draw_alpha_key, made_alpha);

    // 3. Effects cache both the full effect pipeline and the shared COVER vertex shader across distinct effects.
    let effect_a = CreateEffect::new(blob(), text!("shade"), shape);
    let effect_a_key = EffectPipelineKey::new(EFFECT_A_WGSL.as_bytes().to_vec(), &effect_a);
    effect::check(&effect_a, EFFECT_A_WGSL, &gpu.device().limits()).expect("valid effect A");
    let (made_a, cover_a, frag_a) = validated(gpu.device(), || {
        effect_pipeline_with_modules(
            gpu.device(),
            &effect_a,
            EFFECT_A_WGSL,
            kept.pipelines.get_shader(COVER),
            kept.pipelines.get_shader(EFFECT_A_WGSL),
        )
    })
    .expect("validated effect A");
    kept.pipelines.insert_shader(String::from(COVER), cover_a.expect("compiled COVER once"));
    kept.pipelines.insert_shader(String::from(EFFECT_A_WGSL), frag_a.expect("compiled effect A shader"));
    kept.pipelines.insert_effect(effect_a_key.clone(), made_a);
    assert!(kept.pipelines.get_effect(&effect_a_key).is_some(), "identical effect must hit pipeline cache");

    let effect_b = CreateEffect::new(blob(), text!("shade"), shape);
    let effect_b_key = EffectPipelineKey::new(EFFECT_B_WGSL.as_bytes().to_vec(), &effect_b);
    effect::check(&effect_b, EFFECT_B_WGSL, &gpu.device().limits()).expect("valid effect B");
    let cached_cover = kept.pipelines.get_shader(COVER);
    assert!(cached_cover.is_some(), "second distinct effect must reuse cached COVER shader");
    let (made_b, cover_b, frag_b) = validated(gpu.device(), || {
        effect_pipeline_with_modules(
            gpu.device(),
            &effect_b,
            EFFECT_B_WGSL,
            cached_cover,
            kept.pipelines.get_shader(EFFECT_B_WGSL),
        )
    })
    .expect("validated effect B");
    assert!(cover_b.is_none(), "COVER must not be recompiled for second effect");
    kept.pipelines.insert_shader(String::from(EFFECT_B_WGSL), frag_b.expect("compiled effect B shader"));
    kept.pipelines.insert_effect(effect_b_key, made_b);

    // 4. Identical compute pipeline hits compute cache on second request.
    let compute_req = CreateCompute::new(blob(), text!("main"));
    let compute_key = ComputePipelineKey::new(COMPUTE_WGSL.as_bytes().to_vec(), &compute_req);
    let checked_compute = compute::check(&compute_req, COMPUTE_WGSL, &gpu.device().limits()).expect("valid compute");
    let (made_compute, comp_shader) = validated(gpu.device(), || {
        compute_pipeline_with_module(
            gpu.device(),
            &compute_req,
            COMPUTE_WGSL,
            checked_compute,
            kept.pipelines.get_shader(COMPUTE_WGSL),
        )
    })
    .expect("validated compute pipeline");
    kept.pipelines.insert_shader(String::from(COMPUTE_WGSL), comp_shader.expect("compiled compute shader"));
    kept.pipelines.insert_compute(compute_key.clone(), made_compute);
    assert!(kept.pipelines.get_compute(&compute_key).is_some(), "identical compute must hit pipeline cache");

    let stats = kept.pipelines.stats();
    assert_eq!(stats.shader_compiles, 5, "draw + COVER + effect A + effect B + compute");
    assert_eq!(stats.shader_hits, 2, "draw alpha reused draw shader + effect B reused COVER");
    assert_eq!(stats.draw_pipeline_compiles, 2);
    assert_eq!(stats.draw_pipeline_hits, 1);
    assert_eq!(stats.effect_pipeline_compiles, 2);
    assert_eq!(stats.effect_pipeline_hits, 1);
    assert_eq!(stats.compute_pipeline_compiles, 1);
    assert_eq!(stats.compute_pipeline_hits, 1);
}

desk!(
    struct CacheGpuDesk(CacheGpuKept);
);

#[derive(Default)]
struct CacheGpuKept {
    ends: Vec<Box<dyn Any>>,
}

impl Bootstrap<CacheGpuDesk> for Windows {
    const SECTION: &'static str = "windows";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, CacheGpuDesk, Self>) -> Result<(), Unbuilt> {
        let opening = Opening::new(cx.source(), cx.controller());
        let (config, hosting) = opening.config();
        cx.begin(&(), config)?;
        cx.host().ends.push(Box::new(hosting));

        Ok(())
    }
}

impl Bootstrap<CacheGpuDesk> for Renderer {
    const SECTION: &'static str = "renderer";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, CacheGpuDesk, Self>) -> Result<(), Unbuilt> {
        let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let gpu = cx.hand(Gpu::new(device, queue));
        let (front, fronting) = Front::new(FrameBudget::UNTOLD);
        let front = cx.hand(front);
        cx.host().ends.push(Box::new(fronting));
        let (presenting, presents) = cx.controller();
        let (mapping, mappings) = cx.controller();
        let (mapped, mapped_feed) = cx.source();
        let (surfaced, surfaced_feed) = cx.source();
        cx.host().ends.push(Box::new(presents));
        cx.host().ends.push(Box::new(mappings));
        cx.host().ends.push(Box::new(mapped_feed));
        cx.host().ends.push(Box::new(surfaced_feed));
        cx.begin(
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
        )?;

        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.test.cache.driver_config")]
struct CacheDriverConfig;

#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.test.cache.tab_config")]
struct TabConfig;

#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.test.cache.tab_start")]
struct TabStart;

#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.test.cache.tab_release")]
struct TabRelease;

#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.test.cache.tab_ctx")]
struct TabCtx;

#[derive(Debug, Default, Plain)]
#[kind(name = "aether.test.cache.tab_actor")]
struct TabActor {
    draw: Option<ProgramId>,
    effect: Option<MadeEffect>,
    compute: Option<ComputeId>,
    refused_invalid: bool,
}

#[actor(key = u64, parent = CacheDriver, depends(Renderer))]
impl TabActor {
    fn begin(_: TabConfig, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self::default())
    }

    #[tell]
    fn start(&mut self, _: TabStart, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let shape = Shape::flat(ColourFormat::Rgba8);
        let layout = VertexLayout {
            stride: 8,
            attributes: vec![Attribute { location: 0, format: VertexFormat::Float32x2, offset: 0 }],
        };
        let draw_wgsl = turn.put(DRAW_WGSL.as_bytes().to_vec()).expect("draw wgsl");
        let effect_wgsl = turn.put(EFFECT_A_WGSL.as_bytes().to_vec()).expect("effect wgsl");
        let compute_wgsl = turn.put(COMPUTE_WGSL.as_bytes().to_vec()).expect("compute wgsl");
        let bad_wgsl = turn.put(b"fn broken( {".to_vec()).expect("bad wgsl");
        let renderer = path::<Renderer>(());
        turn.to(renderer.clone())
            .ask(&CreateProgram::new(draw_wgsl, text!("vs"), text!("fs"), layout.clone(), shape), &TabCtx)?;
        turn.to(renderer.clone()).ask(&CreateEffect::new(effect_wgsl, text!("shade"), shape), &TabCtx)?;
        turn.to(renderer.clone()).ask(&CreateCompute::new(compute_wgsl, text!("main")), &TabCtx)?;
        turn.to(renderer).ask(&CreateProgram::new(bad_wgsl, text!("vs"), text!("fs"), layout, shape), &TabCtx)?;

        Ok(())
    }

    #[tell]
    fn release(&mut self, _: TabRelease, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let renderer = path::<Renderer>(());
        if let Some(id) = self.draw.take() {
            turn.to(renderer.clone()).send(&Release::Program(id))?;
        }
        if let Some(effect) = self.effect.take() {
            turn.to(renderer.clone()).send(&Release::Program(effect.program))?;
        }
        if let Some(id) = self.compute.take() {
            turn.to(renderer).send(&Release::Compute(id))?;
        }

        Ok(())
    }

    #[answer]
    fn programmed(&mut self, (answer, _): (Answered<Programmed>, TabCtx)) -> Result<(), Fault> {
        if let Answered::Yes(reply) = answer {
            match reply {
                Programmed::Made(id) => self.draw = Some(id),
                Programmed::Refused(_) => self.refused_invalid = true,
            }
        }
        Ok(())
    }

    #[answer]
    fn effected(&mut self, (answer, _): (Answered<Effected>, TabCtx)) -> Result<(), Fault> {
        if let Answered::Yes(Effected::Made(made)) = answer {
            self.effect = Some(made);
        }
        Ok(())
    }

    #[answer]
    fn computed(&mut self, (answer, _): (Answered<Computed>, TabCtx)) -> Result<(), Fault> {
        if let Answered::Yes(Computed::Made(id)) = answer {
            self.compute = Some(id);
        }
        Ok(())
    }
}

#[derive(Debug, Bound)]
#[kind(name = "aether.test.cache.driver")]
struct CacheDriver {
    tab_1: ActorRef<TabActor>,
    tab_2: ActorRef<TabActor>,
}

#[actor(spawns(TabActor))]
impl CacheDriver {
    fn begin(_: CacheDriverConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let tab_1 = turn.spawn::<TabActor>(&1u64, TabConfig).expect("spawn tab 1");
        let tab_2 = turn.spawn::<TabActor>(&2u64, TabConfig).expect("spawn tab 2");
        Ok(Self { tab_1, tab_2 })
    }
}

impl Bootstrap<CacheGpuDesk> for CacheDriver {
    const SECTION: &'static str = "cache_driver";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, CacheGpuDesk, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), CacheDriverConfig)?;
        Ok(())
    }
}

#[test]
fn two_actors_receive_independent_handles_from_cached_pipelines_and_release_does_not_affect_peer() -> Result<(), Unheard>
{
    // Catches per-actor handle ownership leaking across cached pipelines when one tab closes and releases its handles.
    let program =
        CacheGpuDesk::program().with_cycle::<(Render,)>().root::<Windows>().root::<Renderer>().root::<CacheDriver>();
    let mut harness = Harness::of(program)?;
    let driver = harness.root::<CacheDriver>();
    let (tab_1, tab_2) = {
        let state = harness.state(driver)?;
        (state.tab_1, state.tab_2)
    };

    harness.tell(tab_1, &TabStart)?;
    harness.tell(tab_2, &TabStart)?;
    harness.settle();

    let (draw_1, effect_1, compute_1, refused_1) = {
        let state_1 = harness.state(tab_1)?;
        (state_1.draw, state_1.effect.clone(), state_1.compute, state_1.refused_invalid)
    };
    let (draw_2, effect_2, compute_2, refused_2) = {
        let state_2 = harness.state(tab_2)?;
        (state_2.draw, state_2.effect.clone(), state_2.compute, state_2.refused_invalid)
    };
    assert!(draw_1.is_some() && draw_2.is_some());
    assert_ne!(draw_1, draw_2, "each tab owns a distinct ProgramId");
    assert!(effect_1.is_some() && effect_2.is_some());
    assert_ne!(effect_1.as_ref().map(|e| e.program), effect_2.as_ref().map(|e| e.program));
    assert!(compute_1.is_some() && compute_2.is_some());
    assert_ne!(compute_1, compute_2);
    assert!(refused_1 && refused_2, "invalid shader stays refused on every tab");

    // Releasing tab 1's handles must not fault or disturb tab 2.
    harness.tell(tab_1, &TabRelease)?;
    harness.settle();

    let state_2_after = harness.state(tab_2)?;
    assert!(state_2_after.draw.is_some() && state_2_after.effect.is_some() && state_2_after.compute.is_some());

    Ok(())
}
