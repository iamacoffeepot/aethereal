//! The stage's frames, effects, and programs, asked for as it begins (ICDR-0001: What is drawn, in order).

use super::scene::{AIR_BYTES, CASTS_SIDE, LIGHTS_BYTES, SCENE_BYTES};
use crate::stage::state::{Made, Rigging, Studio};
use crate::stage::target::Screen;
use crate::stage::{Fixture, Stage, StageTarget};
use crate::{
    Casts, Census, Compose, Glare, Glow, GlowAcross, GlowAcrossWide, GlowDown, Halo, Inked, SoftenAcross, SoftenDown,
    Surfaces, Veils, layout, shaders,
};
use aethereal_actor::{Beginning, Bytes, Fault, path};
use aethereal_data::{Plain, Str, text};
use aethereal_ichor_mesh::Layer;
use aethereal_render::Renderer;
use aethereal_render::effect::{CreateEffect, EffectId, Read, Reads};
use aethereal_render::frame::builder::{Depth32, Effect, Float, OntoDepth, Uint, depth, samples, scale};
use aethereal_render::frame::{CreateFrame, Ends, Frame, FrameBuilder, FrameId, FrameRefused, ShapeOf, Size};
use aethereal_render::pass::Interface;
use aethereal_render::placement::{Bind, Filter, Resource, Sampling, Wrap};
use aethereal_render::program::{
    Access, Binding, BindingKind, Blend, Coverage, CreateProgram, Cull, Depth, Fixed, PerInstance, ProgramId,
};
use aethereal_render::shape::{ColourFormat, Colours, DepthFormat, Samples, Shape};
use aethereal_render::storage::{CreateStorage, StorageId};
use aethereal_render::texture::TextureId;
use aethereal_render::uniforms::{CreateUniforms, UniformsId};

/// How everything the stage reads between texels is read.
const SMOOTHLY: Sampling = Sampling { filter: Filter::Linear, wrap: Wrap::Clamp };

/// How many fixtures there are before the main frame, which is asked for with them.
const BEFORE_MAIN: usize = 21;

impl Rigging {
    pub fn add(&mut self, fixture: Fixture, made: Made) {
        self.made.push((fixture, made));
    }

    pub fn is_ready_for_main(&self) -> bool {
        self.made.len() == BEFORE_MAIN
    }

    fn found(&self, fixture: Fixture) -> Option<&Made> {
        self.made.iter().find(|(held, _)| *held == fixture).map(|(_, made)| made)
    }

    fn uniforms(&self, fixture: Fixture) -> Option<UniformsId> {
        let Made::Uniforms(id) = self.found(fixture)? else {
            return None;
        };
        Some(*id)
    }

    fn storage(&self, fixture: Fixture) -> Option<StorageId> {
        let Made::Storage(id) = self.found(fixture)? else {
            return None;
        };
        Some(*id)
    }

    /// The frame of the key light's shadow, and the texture it is drawn into.
    fn casts(&self) -> Option<(FrameId, TextureId)> {
        let Made::Casts { frame, texture } = self.found(Fixture::CastsFrame)? else {
            return None;
        };
        Some((*frame, *texture))
    }

    /// The format of what the main frame ends on.
    fn format(&self) -> Option<ColourFormat> {
        let Made::Format(format) = self.found(Fixture::EndFormat)? else {
            return None;
        };
        Some(*format)
    }

    fn program(&self, fixture: Fixture) -> Option<ProgramId> {
        let Made::Program(id) = self.found(fixture)? else {
            return None;
        };
        Some(*id)
    }

    fn effect<R: Reads>(&self, fixture: Fixture) -> Option<EffectId<R>> {
        let Made::Effect(made) = self.found(fixture)? else {
            return None;
        };
        EffectId::of(made)
    }

    /// What performers draw with, once all of it is made.
    pub fn studio(&self, screen: Screen) -> Option<Studio> {
        let (frame, texture) = self.casts()?;
        let format = self.format()?;

        Some(Studio {
            screen,
            casts_frame: frame,
            scene: self.uniforms(Fixture::Scene)?,
            lights: self.storage(Fixture::Lights)?,
            air: self.uniforms(Fixture::Air)?,
            casts: texture,
            casts_program: self.program(Fixture::CastsProgram)?,
            census_program: self.program(Fixture::CensusProgram)?,
            census_sheets_program: self.program(Fixture::CensusSheetsProgram)?,
            surfaces_program: self.program(Fixture::SurfacesProgram)?,
            surfaces_sheets_program: self.program(Fixture::SurfacesSheetsProgram)?,
            veils_program: self.program(Fixture::VeilsProgram)?,
            encodes: matches!(format, ColourFormat::Rgba8 | ColourFormat::Bgra8),
        })
    }

    /// The effects and uniforms the main frame's passes draw with.
    fn effects(&self) -> Option<Effects> {
        Some(Effects {
            inked: self.effect(Fixture::InkedEffect)?,
            glare: self.effect(Fixture::GlareEffect)?,
            soften: self.effect(Fixture::SoftenEffect)?,
            glow: self.effect(Fixture::GlowEffect)?,
            halo: self.effect(Fixture::HaloEffect)?,
            compose: self.effect(Fixture::ComposeEffect)?,
            scene: self.uniforms(Fixture::Scene)?,
            across: self.uniforms(Fixture::Across)?,
            down: self.uniforms(Fixture::Down)?,
            across_wide: self.uniforms(Fixture::AcrossWide)?,
            down_wide: self.uniforms(Fixture::DownWide)?,
        })
    }

    /// The main frame, or `None` while one of its effects is not made.
    pub fn main_frame(&self, target: StageTarget) -> Option<Result<CreateFrame, FrameRefused>> {
        self.effects().map(|effects| main_frame(target.ends(), &effects))
    }
}

/// What the main frame is drawn with beside its programs.
#[derive(Debug, Clone, Copy)]
pub struct Effects {
    pub inked: EffectId<(Float, Uint, Depth32)>,
    pub glare: EffectId<(Float, Float)>,
    pub soften: EffectId<(Float,)>,
    pub glow: EffectId<(Float, Uint)>,
    pub halo: EffectId<(Float, Float, Float)>,
    pub compose: EffectId<(Float, Float, Float, Float)>,
    pub scene: UniformsId,
    pub across: UniformsId,
    pub down: UniformsId,
    pub across_wide: UniformsId,
    pub down_wide: UniformsId,
}

/// The key light's shadow, of a size of its own, so that a small window's is as sharp as a large one's.
pub fn casts_frame() -> Result<CreateFrame, FrameRefused> {
    let size = Size { width: u32::from(CASTS_SIDE), height: u32::from(CASTS_SIDE) };
    let ends = Ends::Depth { size, format: DepthFormat::Depth32Float };
    FrameBuilder::on(ends).finish(Casts, OntoDepth(()))
}

/// The passes of the picture that `ends` there, as ICDR-0001 lists them.
pub fn main_frame(ends: Ends, effects: &Effects) -> Result<CreateFrame, FrameRefused> {
    let bound = |binding, to| Bind { group: 1, binding, to };
    let scene = bound(0, Resource::Uniforms(effects.scene));
    let smoothly = bound(1, Resource::Sampler(SMOOTHLY));
    let mut frame = FrameBuilder::on(ends);
    let (census, near) = frame.draw(Census, Uint, scale::Full, samples::One, depth::Write, ());
    let (surfaces, _) = frame.draw(Surfaces, Float, scale::Full, samples::Four, depth::Write, (census, near));
    let inked = Effect::new(&effects.inked, (surfaces, census, near)).bound(vec![scene]);
    let inked = frame.effect(Inked, inked, Float, scale::Full);
    let veils = frame.draw(Veils, Float, scale::Full, samples::One, depth::Test(&near), (inked, census));
    let glare = frame.effect(Glare, Effect::new(&effects.glare, (inked, veils)), Float, scale::Half);
    let along = |way| vec![bound(0, Resource::Uniforms(way)), smoothly];
    let across = Effect::new(&effects.soften, (glare,)).bound(along(effects.across));
    let across = frame.effect(SoftenAcross, across, Float, scale::Quarter);
    let down = Effect::new(&effects.soften, (across,)).bound(along(effects.down));
    let down = frame.effect(SoftenDown, down, Float, scale::Quarter);

    let glow = frame.effect(Glow, Effect::new(&effects.glow, (inked, census)), Float, scale::Quarter);
    let near = Effect::new(&effects.soften, (glow,)).bound(along(effects.across));
    let near = frame.effect(GlowAcross, near, Float, scale::Eighth);
    let near = Effect::new(&effects.soften, (near,)).bound(along(effects.down));
    let near = frame.effect(GlowDown, near, Float, scale::Eighth);
    let wide = Effect::new(&effects.soften, (near,)).bound(along(effects.across_wide));
    let wide = frame.effect(GlowAcrossWide, wide, Float, scale::Eighth);
    let halo = Effect::new(&effects.halo, (glow, near, wide)).bound(along(effects.down_wide));
    let halo = frame.effect(Halo, halo, Float, scale::Quarter);

    let composed = Effect::new(&effects.compose, (inked, veils, down, halo)).bound(vec![scene, smoothly]);
    frame.finish(Compose, composed)
}

#[expect(clippy::cast_possible_truncation, reason = "a block of a few hundred bytes")]
const fn uniform(group: u32, binding: u32, bytes: usize) -> Binding {
    let bytes = bytes as u32;
    Binding { group, binding, kind: BindingKind::Uniform { bytes } }
}

#[expect(clippy::cast_possible_truncation, reason = "a row, or a block of a few thousand bytes")]
const fn storage(group: u32, binding: u32, bytes: usize) -> Binding {
    let bytes = bytes as u32;
    Binding { group, binding, kind: BindingKind::Storage { bytes, access: Access::Read } }
}

const SCENE: Binding = uniform(2, 0, SCENE_BYTES);
const LIGHTS: Binding = storage(2, 1, LIGHTS_BYTES);
const CASTS: Binding = Binding { group: 2, binding: 2, kind: BindingKind::DepthTexture };
const AIR: Binding = uniform(2, 3, AIR_BYTES);
const ENTITY: Binding = uniform(1, 0, layout::ENTITY_BYTES);
const PALETTE: Binding = storage(1, 1, 32);
const ROWS: Binding = storage(1, 2, 48);
const DELTAS: Binding = storage(1, 3, 16);
const SHOWN: Binding = storage(1, 4, layout::LEAST_SHOWN_BYTES);

/// What `Casts` binds of a placement.
const CASTS_BINDS: [Binding; 7] = [SCENE, AIR, ENTITY, PALETTE, ROWS, DELTAS, SHOWN];
/// What `Census` does, which shades by the key light alone.
const CENSUS_BINDS: [Binding; 8] = [SCENE, CASTS, AIR, ENTITY, PALETTE, ROWS, DELTAS, SHOWN];
/// What `Surfaces` and `Veils` do.
const SHADED_BINDS: [Binding; 9] = [SCENE, LIGHTS, CASTS, AIR, ENTITY, PALETTE, ROWS, DELTAS, SHOWN];

/// What a placement binds in each pass, picked from all it could: what that pass's program lists.
pub fn picked(pass: Fixture, all: &[Bind]) -> Vec<Bind> {
    let listed: &[Binding] = match pass {
        Fixture::CastsProgram => &CASTS_BINDS,
        Fixture::CensusProgram | Fixture::CensusSheetsProgram => &CENSUS_BINDS,
        _ => &SHADED_BINDS,
    };
    let is_listed = |bind: &&Bind| listed.iter().any(|each| (each.group, each.binding) == (bind.group, bind.binding));
    all.iter().filter(is_listed).copied().collect()
}

impl Stage {
    /// Asks for everything but the main frame, and answers what is known without asking. A texture's format is, and a
    /// window's is asked for, with `Compose` to follow once it is told.
    pub fn ask_fixtures(target: StageTarget, turn: &mut Beginning<'_, Self>) -> Result<Rigging, Fault> {
        let (scene, lights) = (put(vec![0; SCENE_BYTES], turn)?, put(vec![0; LIGHTS_BYTES], turn)?);
        let air = put(vec![0; AIR_BYTES], turn)?;
        let way = |x: f32, y: f32| [x, y, 0.0, 0.0].into_iter().flat_map(f32::to_ne_bytes).collect::<Vec<u8>>();
        let (across, down) = (put(way(1.0, 0.0), turn)?, put(way(0.0, 1.0), turn)?);
        let (across_wide, down_wide) = (put(way(4.0, 0.0), turn)?, put(way(0.0, 4.0), turn)?);
        let depthed =
            |colour, samples| Shape { colours: Colours::One(colour), samples, depth: DepthFormat::Depth32Float };
        let float = ColourFormat::Rgba16Float;
        let one = depthed(float, Samples::One);

        let casts = Skinned {
            wgsl: shaders::CASTS,
            stem: "cast",
            binds: &CASTS_BINDS,
            reads: &[],
            shape: Shape::depth_only(DepthFormat::Depth32Float),
            layer: Layer::Sheet,
        };
        let census = Skinned {
            wgsl: shaders::CENSUS,
            stem: "census",
            binds: &CENSUS_BINDS,
            reads: &[],
            shape: depthed(ColourFormat::R32Uint, Samples::One),
            layer: Layer::Solid,
        };
        let surfaces = Skinned {
            wgsl: shaders::SURFACES,
            stem: "surface",
            binds: &SHADED_BINDS,
            reads: <(Uint, Depth32)>::READS,
            shape: depthed(float, Samples::Four),
            layer: Layer::Solid,
        };
        let veils = Skinned {
            wgsl: shaders::VEILS,
            stem: "veil",
            binds: &SHADED_BINDS,
            reads: <(Float, Uint)>::READS,
            shape: one,
            layer: Layer::Veil,
        };
        let casts = casts.program(turn)?;
        let census_sheets = Skinned { layer: Layer::Sheet, ..census }.program(turn)?;
        let census = census.program(turn)?;
        let shaded_sheets = Skinned { layer: Layer::Sheet, ..surfaces }.program(turn)?;
        let shaded = surfaces.program(turn)?;
        let veils = veils.program(turn)?;

        let scene_uniform = uniform(1, 0, SCENE_BYTES);
        let sampler = Binding { group: 1, binding: 1, kind: BindingKind::Sampler };
        let way = uniform(1, 0, 16);
        let inks = <(Float, Uint, Depth32)>::READS;
        let inked = floating(put(Vec::from(shaders::INKED), turn)?, "ink", inks, vec![scene_uniform]);
        let glare = floating(put(Vec::from(shaders::GLARE), turn)?, "glare", <(Float, Float)>::READS, Vec::new());
        let soften = floating(put(Vec::from(shaders::SOFTEN), turn)?, "soften", <(Float,)>::READS, vec![way, sampler]);
        let glow = floating(put(Vec::from(shaders::GLOW), turn)?, "glow", <(Float, Uint)>::READS, Vec::new());
        let sums = <(Float, Float, Float)>::READS;
        let halo = floating(put(Vec::from(shaders::HALO), turn)?, "halo", sums, vec![way, sampler]);
        let casts_frame = match casts_frame() {
            Ok(frame) => frame,
            Err(refused) => return Err(Fault::new(&refused)?),
        };

        turn.to(path::<Renderer>(()))
            .ask(&CreateUniforms { bytes: scene }, &Fixture::Scene)?
            .ask(&CreateStorage { bytes: lights }, &Fixture::Lights)?
            .ask(&CreateUniforms { bytes: air }, &Fixture::Air)?
            .ask(&CreateUniforms { bytes: across }, &Fixture::Across)?
            .ask(&CreateUniforms { bytes: down }, &Fixture::Down)?
            .ask(&CreateUniforms { bytes: across_wide }, &Fixture::AcrossWide)?
            .ask(&CreateUniforms { bytes: down_wide }, &Fixture::DownWide)?
            .ask(&casts_frame, &Fixture::CastsFrame)?
            .ask(&inked, &Fixture::InkedEffect)?
            .ask(&glare, &Fixture::GlareEffect)?
            .ask(&soften, &Fixture::SoftenEffect)?
            .ask(&glow, &Fixture::GlowEffect)?
            .ask(&halo, &Fixture::HaloEffect)?
            .ask(&casts, &Fixture::CastsProgram)?
            .ask(&census, &Fixture::CensusProgram)?
            .ask(&census_sheets, &Fixture::CensusSheetsProgram)?
            .ask(&shaded, &Fixture::SurfacesProgram)?
            .ask(&shaded_sheets, &Fixture::SurfacesSheetsProgram)?
            .ask(&veils, &Fixture::VeilsProgram)?;

        let mut rigging = Rigging::default();
        match target {
            StageTarget::Window(window) => {
                let shape = ShapeOf::pass::<Interface>(Frame::Main(window));
                turn.to(path::<Renderer>(())).ask(&shape, &Fixture::EndFormat)?;
            }
            StageTarget::Texture { format, .. } => {
                let colour = format.colour();
                let compose = compose(put(Vec::from(shaders::COMPOSE), turn)?, colour);
                turn.to(path::<Renderer>(())).ask(&compose, &Fixture::ComposeEffect)?;
                rigging.add(Fixture::EndFormat, Made::Format(colour));
            }
        }

        Ok(rigging)
    }
}

/// Why a stage does not begin: there is no room for the bytes of its shaders.
#[derive(Debug, Plain)]
#[kind(name = "ichor.render.no_room")]
struct NoRoom;

/// Puts `bytes` for the renderer: a stage with no room for its own shaders does not begin.
fn put(bytes: Vec<u8>, turn: &mut Beginning<'_, Stage>) -> Result<Bytes, Fault> {
    match turn.put(bytes) {
        Ok(bytes) => Ok(bytes),
        Err(_) => Err(Fault::new(&NoRoom)?),
    }
}

/// An effect that writes floats, whose entry point begins with `stem`.
fn floating(wgsl: Bytes, stem: &str, reads: &[Read], bindings: Vec<Binding>) -> CreateEffect {
    CreateEffect {
        wgsl,
        fragment: text!("{stem}_fragment"),
        reads: reads.to_vec(),
        bindings,
        blend: Blend::Opaque,
        shape: Shape::flat(ColourFormat::Rgba16Float),
    }
}

/// The effect that writes the end of the main frame, in its format.
pub fn compose(wgsl: Bytes, colour: ColourFormat) -> CreateEffect {
    CreateEffect {
        wgsl,
        fragment: text!("compose_fragment"),
        reads: <(Float, Float, Float, Float)>::READS.to_vec(),
        bindings: vec![uniform(1, 0, SCENE_BYTES), Binding { group: 1, binding: 1, kind: BindingKind::Sampler }],
        blend: Blend::Opaque,
        shape: Shape::flat(colour),
    }
}

/// A program that draws skinned vertices.
#[derive(Clone, Copy)]
struct Skinned {
    wgsl: &'static str,
    /// What its entry points begin with.
    stem: &'static str,
    binds: &'static [Binding],
    /// What it reads of its frame's targets.
    reads: &'static [Read],
    shape: Shape,
    /// What it draws. A veil is added to what is there, and writes no depth. A solid's far side is hidden by its near one,
    /// so it is not shaded: that halves what a crowd costs. A sheet is one layer, seen from both sides.
    layer: Layer,
}

impl Skinned {
    fn program(&self, turn: &mut Beginning<'_, Stage>) -> Result<CreateProgram, Fault> {
        let (blend, depth, cull) = match self.layer {
            Layer::Solid => (Blend::Opaque, Depth::TestWrite, Cull::Back),
            Layer::Sheet => (Blend::Opaque, Depth::TestWrite, Cull::None),
            Layer::Veil => (Blend::Additive, Depth::Test, Cull::None),
        };
        let stem = self.stem;
        let named = |stage: &str| -> Str { text!("{stem}_{stage}") };
        let fragment = if self.shape.is_depth_only() {
            text!("")
        } else {
            named("fragment")
        };
        Ok(CreateProgram {
            wgsl: put(Vec::from(self.wgsl), turn)?,
            vertex: named("vertex"),
            fragment,
            layout: layout::vertices(),
            instances: PerInstance::None,
            bindings: self.binds.to_vec(),
            reads: self.reads.to_vec(),
            state: Fixed::uniform(blend, depth, cull, Coverage::Off),
            shape: self.shape,
        })
    }
}
