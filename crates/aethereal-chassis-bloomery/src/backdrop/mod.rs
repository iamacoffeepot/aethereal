//! [`VoidBackdrop`]: the back layer pinned on `CorkBoard` (`PinLayer::Back`), filling the window with a two-stage
//! GPU typographic ocean backdrop over Bloom's warm washi ground.
//!
//! Stage 1 (`VoidFieldPass`) evaluates 6 layered parallax Ukiyo-e ocean swells into an auto-resizing quarter-resolution
//! `Rgba16Float` field texture. Stage 2 (`MAPPER_WGSL`) draws one fullscreen quad (2 triangles) in the window's
//! `Interface` pass, mapping that field texture onto `IBM Plex Mono` MSDF typography packed via the renderer's
//! generalized [`CreateGlyphAtlas`] with variable optical stroke weight and perceptually uniform sRGB ink blending.

use core::fmt::Debug;

mod shaders;
#[cfg(test)]
mod tests;

use aethereal_actor::{
    Answered, Beginning, Fault, Level, Portability, Portable, TakeOverError, Tick, Turn, Upgrade, Upgrades, actor, path,
};
use aethereal_data::{Bound, Plain, Str};
use aethereal_lattice::palette::{Opacity, Palette, Surface, Theme};
use aethereal_render::Renderer;
use aethereal_render::draw_list::{DrawList, Entry, Pointer};
use aethereal_render::effect::{CreateEffect, Effected};
use aethereal_render::frame::{CreateFrame, Does, Ends, Frame, Framed, PassSpec, Scale, ShapeOf, Shaped, Size, Target};
use aethereal_render::mesh::{Attribute, CreateMesh, MeshId, Meshed, VertexFormat, VertexLayout};
use aethereal_render::pass::{Interface, Pass};
use aethereal_render::placement::{Bind, Drawn, Filter, Join, Place, Placed, PlacementId, Resource, Sampling, Wrap};
use aethereal_render::program::{
    Access, Binding, BindingKind, Blend, Coverage, CreateProgram, Cull, Depth, Fixed, PerInstance, ProgramId,
    Programmed,
};
use aethereal_render::shape::{ColourFormat, Shape};
use aethereal_render::storage::{CreateStorage, StorageId, Stored};
use aethereal_render::text::{
    Colour, CreateGlyphAtlas, Face, Font, GlyphAtlasMade, GlyphEntry, Slant, Weight, decode_glyph_entries,
};
use aethereal_render::texture::{CreateTexture, TextureFormat, TextureId, Textured};
use aethereal_render::uniforms::{CreateUniforms, Uniformed, UniformsId, WriteUniforms};
use aethereal_ui::{PinConfig, Resize, Unpin, Viewport};
use shaders::{
    FIELD_WGSL, GLYPH_SLOT_BYTES, MAPPER_WGSL, PARAMS_BYTES, WORD_BANK_HEIGHT, WORD_BANK_WIDTH, word_bank_pixels,
};

/// Monospace cell width divided by cell height (`0.54`, matching `MAPPER_WGSL`).
const CELL_ASPECT: f32 = 0.54;

/// Printable ASCII characters (`32..=126`) requested from [`CreateGlyphAtlas`].
fn printable_ascii() -> String {
    (32u8..=126u8).map(char::from).collect()
}

/// The pass inside Stage 1's offscreen field frame.
#[derive(Plain)]
#[kind(name = "bloomery.void_field_pass")]
pub struct VoidFieldPass;

impl Pass for VoidFieldPass {}

/// Whether the backdrop is in focus (inert lobby, crisp warm washi contrast) or defocused behind an active screen.
#[derive(Plain, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[kind(name = "bloomery.backdrop_focus")]
pub enum BackdropFocus {
    /// Inert lobby state: waves read clearly as sculpted woodblock typography.
    #[default]
    Clear,
    /// A workspace screen is active on the board: waves step into a softer low-contrast ground that remains legible.
    Soft,
}

/// How Stage 2 maps Stage 1's field texture onto `IBM Plex Mono` MSDF characters.
#[derive(Plain, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[kind(name = "bloomery.backdrop_mapper")]
pub enum MapperStyle {
    /// Semantic ocean words describing each depth layer, sculpted by negative space and variable optical weight.
    #[default]
    WordForm,
    /// Classic monochrome woodblock ASCII density ramp with directional contour strokes.
    Woodblock,
    /// Minimalist sparse directional line engraving.
    Engraving,
}

/// Configurable visual settings for [`VoidBackdrop`].
#[derive(Plain, Debug, Clone, Copy, PartialEq)]
#[kind(name = "bloomery.backdrop_style")]
pub struct BackdropStyle {
    pub focus: BackdropFocus,
    pub mapper: MapperStyle,
    /// Logical character cell height in pixels.
    pub cell_height_pixels: f32,
    /// Whether steep crest contours snap to directional ink strokes (`-`, `/`, `|`, `\`).
    pub edge_strokes: bool,
    /// Whether MSDF optical boldness scales continuously with wave density.
    pub variable_weight: bool,
    /// Multiplier applied to ink contrast (`1.0` is calibrated for `WarmWashi` and `SoftFocus`).
    pub contrast: f32,
    /// Base MSDF optical stroke weight bias.
    pub weight_bias: f32,
}

impl Default for BackdropStyle {
    fn default() -> Self {
        Self {
            focus: BackdropFocus::Clear,
            mapper: MapperStyle::WordForm,
            cell_height_pixels: 10.0,
            edge_strokes: true,
            variable_weight: true,
            contrast: 1.0,
            weight_bias: 0.03,
        }
    }
}

/// Updates [`VoidBackdrop`]'s visual style at runtime (focus, mapper, cell size, strokes, optical weight).
#[derive(Plain, Debug, Clone, Copy, PartialEq)]
#[kind(name = "bloomery.set_backdrop_style")]
pub struct SetBackdropStyle {
    pub style: BackdropStyle,
}

/// Empty ask context for the initial pass-shape lookup.
#[derive(Plain)]
#[kind(name = "bloomery.void_nothing")]
pub struct Nothing;

/// Sequential GPU resource creation steps for [`VoidBackdrop`].
#[derive(Plain)]
#[kind(name = "bloomery.void_make_stage")]
pub enum MakeStage {
    FieldEffect {
        interface_shape: Shape,
    },
    Uniforms {
        interface_shape: Shape,
        field_program: ProgramId,
    },
    FieldFrame {
        interface_shape: Shape,
        uniforms: UniformsId,
    },
    QuadMesh {
        interface_shape: Shape,
        uniforms: UniformsId,
        field_texture: TextureId,
    },
    MapperProgram {
        uniforms: UniformsId,
        field_texture: TextureId,
        mesh: MeshId,
    },
    GlyphAtlas {
        uniforms: UniformsId,
        field_texture: TextureId,
        mesh: MeshId,
        mapper_program: ProgramId,
    },
    GlyphSlots {
        uniforms: UniformsId,
        field_texture: TextureId,
        mesh: MeshId,
        mapper_program: ProgramId,
        glyph_atlas: TextureId,
    },
    WordBank {
        uniforms: UniformsId,
        field_texture: TextureId,
        mesh: MeshId,
        mapper_program: ProgramId,
        glyph_atlas: TextureId,
        glyph_slots: StorageId,
    },
    Placement {
        uniforms: UniformsId,
    },
}

/// Live GPU pipeline state of [`VoidBackdrop`].
#[derive(Plain, Debug, Clone, Copy, PartialEq, Eq)]
#[kind(name = "bloomery.void_pipeline")]
pub enum Pipeline {
    /// Setup asks are still in flight.
    Making,
    /// Both Stage 1 and Stage 2 are active and listed on `Interface`.
    Ready { uniforms: UniformsId, placement: PlacementId },
    /// A renderer setup step was refused and logged; draws nothing.
    Unmade,
}

/// The back-layer screen filling the window with Bloomery's GPU typographic Ukiyo-e ocean swells.
#[derive(Bound, Portability)]
#[kind(name = "bloomery.void_backdrop")]
pub struct VoidBackdrop {
    frame: Frame,
    viewport: Viewport,
    palette: Palette,
    style: BackdropStyle,
    range_per_cell: f32,
    elapsed_nanos: u64,
    pipeline: Pipeline,
}

impl VoidBackdrop {
    /// The base sheet colour of its ground.
    #[must_use]
    pub const fn void(&self) -> Colour {
        self.palette.surface(Surface::Sheet)
    }

    /// The viewport last reported to this backdrop.
    #[must_use]
    pub const fn viewport(&self) -> Viewport {
        self.viewport
    }

    /// Whether the two-stage GPU pipeline finished setup and placed its draw quad.
    #[must_use]
    pub const fn is_ready(&self) -> bool {
        matches!(self.pipeline, Pipeline::Ready { .. })
    }

    /// Current style configuration.
    #[must_use]
    pub const fn style(&self) -> BackdropStyle {
        self.style
    }

    /// Encodes the 48-byte `Params` uniform block shared by Stage 1 and Stage 2.
    fn uniform_bytes(&self) -> Vec<u8> {
        encode_params(self.viewport, self.elapsed_nanos, self.style, self.range_per_cell)
    }

    /// Writes current uniforms to the renderer once the pipeline is ready.
    fn write_uniforms(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Pipeline::Ready { uniforms, .. } = self.pipeline else {
            return Ok(());
        };
        if let Ok(bytes) = turn.put(self.uniform_bytes()) {
            turn.to(path::<Renderer>(())).send(&WriteUniforms { uniforms, first: 0, bytes })?;
        }

        Ok(())
    }

    /// Marks the pipeline unmade and logs why.
    fn fail(&mut self, step: &str, detail: &impl Debug, turn: &mut Turn<'_, Self>) {
        self.pipeline = Pipeline::Unmade;
        turn.log(Level::Error, format_args!("void backdrop {step} refused: {detail:?}"));
    }
}

#[cfg(all(feature = "bundled", not(target_arch = "wasm32")))]
impl aethereal_ui::DefaultPin for VoidBackdrop {
    const PIN: aethereal_ui::PinName = aethereal_ui::PinName::new("void");
    const LAYER: aethereal_ui::PinLayer = aethereal_ui::PinLayer::Back;
    const WASM: &'static [u8] = include_bytes!(env!("AETHEREAL_BLOOMERY_WASM"));
}

#[actor(parent = aethereal_actor::Anywhere, key = u64, depends(Renderer))]
impl VoidBackdrop {
    /// Starts the two-stage GPU setup against `config.frame`'s `Interface` pass and subscribes to `Tick`.
    fn begin(config: PinConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.subscribe::<Tick>();
        turn.to(path::<Renderer>(())).ask(&ShapeOf::pass::<Interface>(config.frame), &Nothing)?;

        Ok(Self {
            frame: config.frame,
            viewport: config.viewport,
            palette: Palette::of(Theme::Bloom, Opacity::Solid),
            style: BackdropStyle::default(),
            range_per_cell: 0.14,
            elapsed_nanos: 0,
            pipeline: Pipeline::Making,
        })
    }

    /// Advances smooth ocean swell time and updates the 48-byte GPU uniform block.
    #[on]
    fn tick(&mut self, tick: Tick, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.elapsed_nanos = tick.elapsed_nanos;
        self.write_uniforms(turn)
    }

    /// Updates viewport dimensions and pushes updated uniforms (`Ends::Follows` resizes Stage 1 automatically).
    #[tell]
    fn resize(&mut self, resize: Resize, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.viewport = resize.viewport;
        self.write_uniforms(turn)
    }

    /// Updates visual style settings and pushes updated uniforms to both shader stages.
    #[tell]
    fn set_style(&mut self, update: SetBackdropStyle, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.style = update.style;
        self.write_uniforms(turn)
    }

    /// Closes the backdrop actor when unpinned from `CorkBoard`.
    #[tell]
    fn unpin(&mut self, _: Unpin, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }

    #[answer]
    fn shaped(&mut self, (answered, _): (Answered<Shaped>, Nothing), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Answered::Yes(Shaped::Shape(interface_shape)) = answered else {
            self.fail("interface shape", &answered, turn);
            return Ok(());
        };
        let Ok(wgsl) = turn.put(Vec::from(FIELD_WGSL)) else {
            self.fail("field wgsl blob", &"unstored", turn);
            return Ok(());
        };
        let field_effect = CreateEffect {
            wgsl,
            fragment: Str::from_static("field_main"),
            reads: Vec::new(),
            bindings: vec![Binding { group: 1, binding: 0, kind: BindingKind::Uniform { bytes: PARAMS_BYTES } }],
            blend: Blend::Opaque,
            shape: Shape::flat(ColourFormat::Rgba16Float),
        };
        turn.to(path::<Renderer>(())).ask(&field_effect, &MakeStage::FieldEffect { interface_shape })?;

        Ok(())
    }

    #[answer]
    fn effected(
        &mut self,
        (answered, stage): (Answered<Effected>, MakeStage),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Effected::Made(effect)) = answered else {
            self.fail("field effect", &answered, turn);
            return Ok(());
        };
        let MakeStage::FieldEffect { interface_shape } = stage else {
            return Ok(());
        };
        let Ok(bytes) = turn.put(self.uniform_bytes()) else {
            self.fail("uniform bytes", &"unstored", turn);
            return Ok(());
        };
        let next = MakeStage::Uniforms { interface_shape, field_program: effect.program() };
        turn.to(path::<Renderer>(())).ask(&CreateUniforms { bytes }, &next)?;

        Ok(())
    }

    #[answer]
    fn uniformed(
        &mut self,
        (answered, stage): (Answered<Uniformed>, MakeStage),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Uniformed::Made(uniforms)) = answered else {
            self.fail("uniforms", &answered, turn);
            return Ok(());
        };
        let MakeStage::Uniforms { interface_shape, field_program } = stage else {
            return Ok(());
        };
        let ends = match self.frame {
            Frame::Main(window) => Ends::Follows {
                window,
                width: Scale::Quarter,
                height: Scale::Quarter,
                format: TextureFormat::Rgba16Float,
            },
            Frame::Texture(_) => Ends::Texture {
                size: Size {
                    width: (self.viewport.frame_width / 4).max(1),
                    height: (self.viewport.frame_height / 4).max(1),
                },
                format: TextureFormat::Rgba16Float,
            },
        };
        let field_pass = Does::Effect {
            program: field_program,
            reads: Vec::new(),
            into: Target::End,
            bindings: vec![Bind { group: 1, binding: 0, to: Resource::Uniforms(uniforms) }],
        };
        let field_frame =
            CreateFrame { ends, targets: Vec::new(), passes: vec![PassSpec::of::<VoidFieldPass>(field_pass)] };
        turn.to(path::<Renderer>(())).ask(&field_frame, &MakeStage::FieldFrame { interface_shape, uniforms })?;

        Ok(())
    }

    #[answer]
    fn framed(
        &mut self,
        (answered, stage): (Answered<Framed>, MakeStage),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Framed::Texture { texture: field_texture, .. }) = answered else {
            self.fail("field frame", &answered, turn);
            return Ok(());
        };
        let MakeStage::FieldFrame { interface_shape, uniforms } = stage else {
            return Ok(());
        };
        let Some(quad) = fullscreen_quad(turn) else {
            self.fail("quad mesh", &"unstored", turn);
            return Ok(());
        };
        let next = MakeStage::QuadMesh { interface_shape, uniforms, field_texture };
        turn.to(path::<Renderer>(())).ask(&quad, &next)?;

        Ok(())
    }

    #[answer]
    fn meshed(
        &mut self,
        (answered, stage): (Answered<Meshed>, MakeStage),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Meshed::Made(mesh)) = answered else {
            self.fail("quad mesh", &answered, turn);
            return Ok(());
        };
        let MakeStage::QuadMesh { interface_shape, uniforms, field_texture } = stage else {
            return Ok(());
        };
        let Ok(wgsl) = turn.put(Vec::from(MAPPER_WGSL)) else {
            self.fail("mapper wgsl blob", &"unstored", turn);
            return Ok(());
        };
        let corner = Attribute { location: 0, format: VertexFormat::Float32x2, offset: 0 };
        let bindings = vec![
            Binding { group: 0, binding: 0, kind: BindingKind::Uniform { bytes: PARAMS_BYTES } },
            Binding { group: 0, binding: 1, kind: BindingKind::Texture },
            Binding { group: 0, binding: 2, kind: BindingKind::Texture },
            Binding { group: 0, binding: 3, kind: BindingKind::Texture },
            Binding { group: 0, binding: 4, kind: BindingKind::Sampler },
            Binding {
                group: 0,
                binding: 5,
                kind: BindingKind::Storage { bytes: GLYPH_SLOT_BYTES, access: Access::Read },
            },
        ];
        let mapper = CreateProgram {
            wgsl,
            vertex: Str::from_static("place"),
            fragment: Str::from_static("shade"),
            layout: VertexLayout { stride: 8, attributes: vec![corner] },
            instances: PerInstance::None,
            bindings,
            reads: Vec::new(),
            state: Fixed { blend: Blend::Opaque, depth: Depth::Off, cull: Cull::None, coverage: Coverage::Off },
            shape: interface_shape,
        };
        let next = MakeStage::MapperProgram { uniforms, field_texture, mesh };
        turn.to(path::<Renderer>(())).ask(&mapper, &next)?;

        Ok(())
    }

    #[answer]
    fn programmed(
        &mut self,
        (answered, stage): (Answered<Programmed>, MakeStage),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Programmed::Made(mapper_program)) = answered else {
            self.fail("mapper program", &answered, turn);
            return Ok(());
        };
        let MakeStage::MapperProgram { uniforms, field_texture, mesh } = stage else {
            return Ok(());
        };
        let Ok(chars) = turn.put_utf8_owned(printable_ascii()) else {
            self.fail("glyph atlas chars", &"unstored", turn);
            return Ok(());
        };
        let mono_face = Face { font: Font::Mono, weight: Weight::Regular, slant: Slant::Upright };
        let next = MakeStage::GlyphAtlas { uniforms, field_texture, mesh, mapper_program };
        turn.to(path::<Renderer>(())).ask(&CreateGlyphAtlas { face: mono_face, chars }, &next)?;

        Ok(())
    }

    #[answer]
    fn glyph_atlas_made(
        &mut self,
        (answered, stage): (Answered<GlyphAtlasMade>, MakeStage),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(GlyphAtlasMade::Made(atlas)) = answered else {
            self.fail("glyph atlas", &answered, turn);
            return Ok(());
        };
        let MakeStage::GlyphAtlas { uniforms, field_texture, mesh, mapper_program } = stage else {
            return Ok(());
        };
        let entries = match decode_glyph_entries(turn.read(&atlas.entries)) {
            Ok(entries) => entries,
            Err(why) => {
                self.fail("glyph atlas entries", &why, turn);
                return Ok(());
            }
        };
        let (slot_bytes, range_per_cell) = pack_glyph_slots(
            (atlas.width, atlas.height),
            atlas.ascender_pixels,
            atlas.descender_pixels,
            atlas.range_pixels,
            &entries,
        );
        self.range_per_cell = range_per_cell;
        let Ok(bytes) = turn.put(slot_bytes) else {
            self.fail("glyph slots bytes", &"unstored", turn);
            return Ok(());
        };
        let next = MakeStage::GlyphSlots { uniforms, field_texture, mesh, mapper_program, glyph_atlas: atlas.texture };
        turn.to(path::<Renderer>(())).ask(&CreateStorage { bytes }, &next)?;

        Ok(())
    }

    #[answer]
    fn stored(
        &mut self,
        (answered, stage): (Answered<Stored>, MakeStage),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Stored::Made(glyph_slots)) = answered else {
            self.fail("glyph slots storage", &answered, turn);
            return Ok(());
        };
        let MakeStage::GlyphSlots { uniforms, field_texture, mesh, mapper_program, glyph_atlas } = stage else {
            return Ok(());
        };
        let Ok(pixels) = turn.put(word_bank_pixels()) else {
            self.fail("word bank bytes", &"unstored", turn);
            return Ok(());
        };
        let bank =
            CreateTexture { width: WORD_BANK_WIDTH, height: WORD_BANK_HEIGHT, format: TextureFormat::R8, pixels };
        let next = MakeStage::WordBank { uniforms, field_texture, mesh, mapper_program, glyph_atlas, glyph_slots };
        turn.to(path::<Renderer>(())).ask(&bank, &next)?;

        Ok(())
    }

    #[answer]
    fn textured(
        &mut self,
        (answered, stage): (Answered<Textured>, MakeStage),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Textured::Made(word_bank)) = answered else {
            self.fail("word bank texture", &answered, turn);
            return Ok(());
        };
        let MakeStage::WordBank { uniforms, field_texture, mesh, mapper_program, glyph_atlas, glyph_slots } = stage
        else {
            return Ok(());
        };
        let linear = Sampling { filter: Filter::Linear, wrap: Wrap::Clamp };
        let bindings = vec![
            Bind { group: 0, binding: 0, to: Resource::Uniforms(uniforms) },
            Bind { group: 0, binding: 1, to: Resource::Texture(field_texture) },
            Bind { group: 0, binding: 2, to: Resource::Texture(glyph_atlas) },
            Bind { group: 0, binding: 3, to: Resource::Texture(word_bank) },
            Bind { group: 0, binding: 4, to: Resource::Sampler(linear) },
            Bind { group: 0, binding: 5, to: Resource::Storage(glyph_slots) },
        ];
        let place = Place {
            mesh,
            instances: Drawn::Count(1),
            joins: vec![Join::to::<Interface>(self.frame, mapper_program, bindings)],
        };
        turn.to(path::<Renderer>(())).ask(&place, &MakeStage::Placement { uniforms })?;

        Ok(())
    }

    #[answer]
    fn placed(
        &mut self,
        (answered, stage): (Answered<Placed>, MakeStage),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Placed::Made(placement)) = answered else {
            self.fail("quad placement", &answered, turn);
            return Ok(());
        };
        let MakeStage::Placement { uniforms } = stage else {
            return Ok(());
        };
        self.pipeline = Pipeline::Ready { uniforms, placement };
        let entry = Entry::Draw { placement, pointer: Pointer::Ignores };
        turn.to(path::<Renderer>(())).send(&DrawList { entries: vec![entry] })?;
        self.write_uniforms(turn)
    }
}

impl Upgrades for VoidBackdrop {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }

    fn take_over(old: Portable<Self>) -> Result<Self, TakeOverError> {
        let frame = old.form.frame.ok().flatten().ok_or_else(|| TakeOverError::missing("frame"))?;
        let viewport = old.form.viewport.ok().flatten().ok_or_else(|| TakeOverError::missing("viewport"))?;

        Ok(Self {
            frame,
            viewport,
            palette: Palette::of(Theme::Bloom, Opacity::Solid),
            style: old.form.style.ok().flatten().unwrap_or_default(),
            range_per_cell: old.form.range_per_cell.ok().flatten().unwrap_or(0.14),
            elapsed_nanos: old.form.elapsed_nanos.ok().flatten().unwrap_or(0),
            pipeline: old.form.pipeline.ok().flatten().unwrap_or(Pipeline::Making),
        })
    }
}

/// Encodes the 48-byte `Params` uniform block matching both WGSL stages.
fn encode_params(viewport: Viewport, elapsed_nanos: u64, style: BackdropStyle, range_per_cell: f32) -> Vec<u8> {
    #[allow(clippy::cast_precision_loss)]
    let elapsed_seconds = (elapsed_nanos % 3_600_000_000_000) as f32 / 1e9;
    #[allow(clippy::cast_precision_loss)]
    let width = viewport.frame_width.max(1) as f32;
    #[allow(clippy::cast_precision_loss)]
    let height = viewport.frame_height.max(1) as f32;
    let mapper = match style.mapper {
        MapperStyle::WordForm => 0.0_f32,
        MapperStyle::Woodblock => 1.0_f32,
        MapperStyle::Engraving => 2.0_f32,
    };
    let focus = match style.focus {
        BackdropFocus::Clear => 0.0_f32,
        BackdropFocus::Soft => 1.0_f32,
    };
    let edge_strokes = if style.edge_strokes {
        1.0_f32
    } else {
        0.0_f32
    };
    let variable_weight = if style.variable_weight {
        1.0_f32
    } else {
        0.0_f32
    };
    let words = [
        width,
        height,
        elapsed_seconds,
        viewport.scale.max(0.5),
        style.cell_height_pixels,
        mapper,
        focus,
        edge_strokes,
        variable_weight,
        style.contrast,
        style.weight_bias,
        range_per_cell,
    ];
    let mut bytes = Vec::with_capacity(PARAMS_BYTES as usize);
    for word in words {
        bytes.extend_from_slice(&word.to_le_bytes());
    }

    bytes
}

/// Packs per-character `GlyphSlot` records (`uv_rect`, `cell_rect`) for Stage 2's read-only storage buffer and returns
/// the packed bytes beside `range_per_cell` (`range_pixels / cell_height_atlas`).
fn pack_glyph_slots(
    (atlas_width, atlas_height): (u32, u32),
    ascender_pixels: f32,
    descender_pixels: f32,
    range_pixels: f32,
    entries: &[GlyphEntry],
) -> (Vec<u8>, f32) {
    #[allow(clippy::cast_precision_loss)]
    let atlas_w = atlas_width.max(1) as f32;
    #[allow(clippy::cast_precision_loss)]
    let atlas_h = atlas_height.max(1) as f32;
    let line_span = (ascender_pixels - descender_pixels).max(1.0);
    // Keep vertical breathing room matching the original monospace cell proportions.
    let cell_height_atlas = line_span * 1.32;
    let cell_width_atlas = cell_height_atlas * CELL_ASPECT;
    let advance_pixels =
        entries.get(usize::from(b'M' - 32)).map_or(cell_width_atlas, |entry| entry.advance_pixels.max(1.0));
    let left_pad = (cell_width_atlas - advance_pixels) * 0.5;
    let top_pad = (cell_height_atlas - line_span) * 0.5;
    let baseline_y = top_pad + ascender_pixels;

    let mut bytes = Vec::with_capacity(entries.len() * GLYPH_SLOT_BYTES as usize);
    for entry in entries {
        #[allow(clippy::cast_precision_loss)]
        let uv_rect = [
            entry.x as f32 / atlas_w,
            entry.y as f32 / atlas_h,
            entry.width as f32 / atlas_w,
            entry.height as f32 / atlas_h,
        ];
        #[allow(clippy::cast_precision_loss)]
        let origin_x = left_pad + entry.left as f32;
        #[allow(clippy::cast_precision_loss)]
        let origin_y = baseline_y - entry.top as f32;
        #[allow(clippy::cast_precision_loss)]
        let cell_rect = [
            origin_x / cell_width_atlas,
            origin_y / cell_height_atlas,
            entry.width as f32 / cell_width_atlas,
            entry.height as f32 / cell_height_atlas,
        ];
        for word in uv_rect.into_iter().chain(cell_rect) {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
    }

    (bytes, range_pixels / cell_height_atlas)
}

/// Builds a two-triangle fullscreen unit quad mesh (`[0, 1]` × `[0, 1]`).
fn fullscreen_quad(turn: &mut Turn<'_, VoidBackdrop>) -> Option<CreateMesh> {
    let corners: [f32; 8] = [0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0];
    let mut vertex_bytes = Vec::with_capacity(corners.len() * 4);
    for coord in corners {
        vertex_bytes.extend_from_slice(&coord.to_le_bytes());
    }
    let indices: [u32; 6] = [0, 1, 2, 0, 2, 3];
    let mut index_bytes = Vec::with_capacity(indices.len() * 4);
    for index in indices {
        index_bytes.extend_from_slice(&index.to_le_bytes());
    }
    let vertices = turn.put(vertex_bytes).ok()?;
    let indices = turn.put(index_bytes).ok()?;
    let corner = Attribute { location: 0, format: VertexFormat::Float32x2, offset: 0 };

    Some(CreateMesh { layout: VertexLayout { stride: 8, attributes: vec![corner] }, vertices, indices })
}
