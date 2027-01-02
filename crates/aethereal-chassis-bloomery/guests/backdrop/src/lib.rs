//! [`VoidBackdrop`]: the back layer pinned on `Screens` (`PinLayer::Back`), filling the window with a two-stage
//! GPU typographic ocean backdrop over Bloom's warm washi ground.
//!
//! Stage 1 (`VoidFieldPass`) evaluates 6 layered parallax Ukiyo-e ocean swells into an auto-resizing quarter-resolution
//! `Rgba16Float` field texture. Stage 2 (`MAPPER_WGSL`) draws one fullscreen quad (2 triangles) in the window's
//! `Interface` pass, mapping that field texture onto `IBM Plex Mono` MSDF typography packed via the renderer's
//! generalized [`CreateGlyphAtlas`] with variable optical stroke weight and perceptually uniform sRGB ink blending.
//!
//! It asks the renderer for three things, one after another: the shape of the pass it draws in, the glyph atlas, and
//! then all the rest as one bundle, made whole or not at all (ADR-0021).
//!
//! It is a guest module of its own, apart from the desk's, so an edit to it rebuilds and reloads it alone (ADR-0054,
//! ADR-0071). A backdrop moved onto new code made from another [`RECIPE`] releases the pipeline its old code made and
//! makes it again, so an edited shader is drawn as soon as the backdrop moves.

#![forbid(unsafe_code)]

use core::fmt::Debug;

mod shaders;
#[cfg(test)]
mod tests;

use aethereal_actor::{
    Answered, Beginning, Fault, Level, Portability, Portable, Refused, TakeOverError, Tick, Turn, Upgrade, Upgrades,
    actor, path,
};
use aethereal_bloomery_stage::{BackdropControl, StageBus, SubscribeBackdrop};
use aethereal_data::{Bound, Fnv, Plain, Str};
use aethereal_lattice::palette::{Opacity, Palette, Surface, Theme};
use aethereal_render::bundle::{
    BundleBind, BundleBuilder, BundleDoes, BundleDrawn, BundleFrame, BundleHandles, BundleJoin, BundlePassSpec,
    BundlePlace, Bundled, CreateBundle, Slot,
};
use aethereal_render::draw_list::{DrawList, Entry, Pointer};
use aethereal_render::effect::{CreateEffect, MadeEffect};
use aethereal_render::frame::{Ends, Frame, FrameId, Scale, ShapeOf, Shaped, Size, Target};
use aethereal_render::mesh::{CreateMesh, FullscreenQuad, MeshId};
use aethereal_render::pack::pack_gpu_slice;
use aethereal_render::pass::{Interface, Pass};
use aethereal_render::placement::{Filter, PlacementId, Sampling, Wrap};
use aethereal_render::program::{Access, BindingKind, CreateProgram, ProgramId};
use aethereal_render::shape::{ColourFormat, Shape};
use aethereal_render::storage::{CreateStorage, StorageId};
use aethereal_render::text::{
    Colour, CreateGlyphAtlas, Face, Font, GlyphAtlasMade, GlyphEntry, Slant, Weight, decode_glyph_entries,
};
use aethereal_render::texture::{CreateTexture, TextureFormat, TextureId};
use aethereal_render::uniforms::{CreateUniforms, UniformsId, WriteUniforms};
use aethereal_render::{Release, Renderer};
use aethereal_ui::{PinConfig, Resize, Unpin, Viewport};
use aethereal_window::{Event, Subscribe, Window, Windows};
use shaders::{
    FIELD_WGSL, GLYPH_SLOT_BYTES, MAPPER_WGSL, PARAMS_BYTES, WORD_BANK_HEIGHT, WORD_BANK_ROWS, WORD_BANK_WIDTH,
    word_bank_pixels,
};

#[cfg(aethereal_guest)]
aethereal_actor::guest!(VoidBackdrop);

/// What the backdrop's pipeline is made from, folded: both stages' WGSL, the word bank, the characters of its glyph
/// atlas, and the layouts of its uniform block and glyph slots. A backdrop finds its pipeline made from another as it
/// moves onto code that changed any of them, and makes it again.
pub const RECIPE: u64 = Fnv::new()
    .bytes(FIELD_WGSL.as_bytes())
    .bytes(MAPPER_WGSL.as_bytes())
    .bytes(WORD_BANK_ROWS.as_bytes())
    .bytes(&WORD_BANK_WIDTH.to_le_bytes())
    .bytes(&WORD_BANK_HEIGHT.to_le_bytes())
    .bytes(&PARAMS_BYTES.to_le_bytes())
    .bytes(&GLYPH_SLOT_BYTES.to_le_bytes())
    .bytes(&[FIRST_GLYPH, LAST_GLYPH])
    .finish();

/// The first and last printable ASCII characters requested from [`CreateGlyphAtlas`].
const FIRST_GLYPH: u8 = 32;
const LAST_GLYPH: u8 = 126;

/// Monospace cell width divided by cell height (`0.54`, matching `MAPPER_WGSL`).
const CELL_ASPECT: f32 = 0.54;

/// Minimum interval between ambient ocean uniform pushes (`33 millis`, ~30 Hz aligned to both 60 Hz and 120 Hz grids).
pub const AMBIENT_STEP_NANOS: u64 = 33_000_000;

/// Printable ASCII characters (`32..=126`) requested from [`CreateGlyphAtlas`].
fn printable_ascii() -> String {
    (FIRST_GLYPH..=LAST_GLYPH).map(char::from).collect()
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

/// The glyph atlas was asked for, for a mapper made against the shape of the pass it draws in.
#[derive(Plain)]
#[kind(name = "bloomery.void_lettering")]
pub struct Lettering {
    interface_shape: Shape,
}

/// The rest of the pipeline was asked for as one bundle: where each part of it is made there, beside the glyph atlas,
/// which was made before it.
#[derive(Plain)]
#[kind(name = "bloomery.void_bundling")]
pub struct Bundling {
    glyph_atlas: TextureId,
    field_effect: Slot<MadeEffect>,
    uniforms: Slot<UniformsId>,
    field_frame: Slot<FrameId>,
    quad: Slot<MeshId>,
    mapper_program: Slot<ProgramId>,
    glyph_slots: Slot<StorageId>,
    word_bank: Slot<TextureId>,
    placement: Slot<PlacementId>,
}

impl Bundling {
    /// The pipeline, each part read from `handles` where it was made.
    fn made(&self, handles: &BundleHandles) -> Option<Made> {
        let field = Field {
            program: handles.effect(self.field_effect)?.program(),
            uniforms: handles.uniforms(self.uniforms)?,
            frame: handles.frame(self.field_frame)?,
            texture: handles.frame_texture(self.field_frame)?,
        };
        let mapper = Mapper {
            mesh: handles.mesh(self.quad)?,
            program: handles.program(self.mapper_program)?,
            glyph_atlas: self.glyph_atlas,
            glyph_slots: handles.storage(self.glyph_slots)?,
            word_bank: handles.texture(self.word_bank)?,
        };

        Some(Made { field, mapper, placement: handles.placement(self.placement)? })
    }
}

/// What Stage 1 is made of: its effect, the uniform block both stages read, and the quarter-resolution frame it draws
/// into, whose texture Stage 2 samples.
#[derive(Plain, Debug, Clone, Copy, PartialEq, Eq)]
#[kind(name = "bloomery.void_field")]
pub struct Field {
    pub program: ProgramId,
    pub uniforms: UniformsId,
    pub frame: FrameId,
    pub texture: TextureId,
}

/// What Stage 2 is made of, beside its placement: its quad, its program, and what it samples.
#[derive(Plain, Debug, Clone, Copy, PartialEq, Eq)]
#[kind(name = "bloomery.void_mapper")]
pub struct Mapper {
    pub mesh: MeshId,
    pub program: ProgramId,
    pub glyph_atlas: TextureId,
    pub glyph_slots: StorageId,
    pub word_bank: TextureId,
}

/// Everything the backdrop's pipeline made, each of which it releases before it makes the pipeline again.
#[derive(Plain, Debug, Clone, Copy, PartialEq, Eq)]
#[kind(name = "bloomery.void_made")]
pub struct Made {
    pub field: Field,
    pub mapper: Mapper,
    pub placement: PlacementId,
}

impl Made {
    /// The releases of everything made, the placement first, so nothing is drawn with what is already let go: the
    /// field's frame takes its texture with it.
    #[must_use]
    pub const fn releases(&self) -> [Release; 9] {
        let Self { field, mapper, placement } = *self;
        [
            Release::Placement(placement),
            Release::Frame(field.frame),
            Release::Program(mapper.program),
            Release::Program(field.program),
            Release::Uniforms(field.uniforms),
            Release::Mesh(mapper.mesh),
            Release::Texture(mapper.glyph_atlas),
            Release::Storage(mapper.glyph_slots),
            Release::Texture(mapper.word_bank),
        ]
    }
}

/// Live GPU pipeline state of [`VoidBackdrop`], each case naming the [`RECIPE`] it was made from.
#[derive(Plain, Debug, Clone, Copy, PartialEq, Eq)]
#[kind(name = "bloomery.void_pipeline")]
pub enum Pipeline {
    /// Setup asks are still in flight.
    Making { recipe: u64 },
    /// Both Stage 1 and Stage 2 are active and listed on `Interface`.
    Ready { recipe: u64, made: Made },
    /// A renderer setup step was refused and logged; draws nothing.
    Unmade { recipe: u64 },
    /// Made by code whose pipeline state this code cannot read: made again, and what the old code made is left to the
    /// renderer until the backdrop ends, as nothing names it.
    Unread,
}

impl Pipeline {
    /// Whether it is to be made again by code made from `recipe`: once made, or refused, from another, or unread. One
    /// still making waits for its last step, and is made again from there.
    #[must_use]
    pub const fn is_stale(&self, recipe: u64) -> bool {
        match *self {
            Self::Making { .. } => false,
            Self::Ready { recipe: made, .. } | Self::Unmade { recipe: made } => made != recipe,
            Self::Unread => true,
        }
    }

    /// What making it again releases first: everything a ready pipeline made.
    #[must_use]
    pub fn releases(&self) -> Vec<Release> {
        match self {
            Self::Ready { made, .. } => made.releases().to_vec(),
            Self::Making { .. } | Self::Unmade { .. } | Self::Unread => Vec::new(),
        }
    }
}

/// Whether the window the backdrop fills has the keyboard, as far as it has heard.
#[derive(Plain, Debug, Clone, Copy, PartialEq, Eq)]
#[kind(name = "bloomery.void_attention")]
pub enum Attention {
    /// It has not asked its window yet: its next `Tick` does.
    Unasked,
    /// The window has the keyboard, or the backdrop fills no window: the ocean moves.
    Held,
    /// The person is at another window: the ocean stands still where it is, and costs nothing.
    Away,
}

/// The back-layer screen filling the window with Bloomery's GPU typographic Ukiyo-e ocean swells.
#[derive(Bound, Portability)]
#[kind(name = "bloomery.void_backdrop")]
pub struct VoidBackdrop {
    frame: Frame,
    viewport: Viewport,
    palette: Palette,
    style: BackdropStyle,
    dark_mode: bool,
    visible: bool,
    attention: Attention,
    range_per_cell: f32,
    /// How long the ocean has moved: it stands still while the backdrop does not tick, and goes on from there.
    elapsed_nanos: u64,
    last_uniform_nanos: u64,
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

    /// Where its GPU pipeline stands.
    #[must_use]
    pub const fn pipeline(&self) -> Pipeline {
        self.pipeline
    }

    /// Current style configuration.
    #[must_use]
    pub const fn style(&self) -> BackdropStyle {
        self.style
    }

    /// Whether the backdrop is rendering the Sumi Dark (`true`) or Washi Light (`false`) themed void.
    #[must_use]
    pub const fn is_dark(&self) -> bool {
        self.dark_mode
    }

    /// Whether the backdrop is visible (`true`) or paused behind an opaque center-stage overlay (`false`).
    #[must_use]
    pub const fn is_visible(&self) -> bool {
        self.visible
    }

    /// Whether the window it fills has the keyboard, as far as it has heard.
    #[must_use]
    pub const fn attention(&self) -> Attention {
        self.attention
    }

    /// Whether its ocean moves: it is seen, and the person is at its window.
    const fn is_moving(&self) -> bool {
        self.visible && !matches!(self.attention, Attention::Away)
    }

    /// Asks the window it fills for its events, whose first say how it stands: whether it has the keyboard among them.
    /// A backdrop of an offscreen frame fills no window, and its ocean always moves.
    fn attend(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.attention = Attention::Held;
        if let Frame::Main(window) = self.frame {
            turn.to(path::<Window>(window)).send(&Subscribe)?;
        }

        Ok(())
    }

    /// Has its ocean move again, first making its pipeline again when it was made from another recipe than this code's.
    fn resume(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.subscribe::<Tick>();
        if self.pipeline.is_stale(RECIPE) {
            return self.remake(turn);
        }
        self.sync_draw_list(turn)?;

        self.write_uniforms(turn)
    }

    /// How long the ocean had moved as of the most recent uniform buffer upload, in nanoseconds.
    #[must_use]
    pub const fn last_uniform_nanos(&self) -> u64 {
        self.last_uniform_nanos
    }

    /// Encodes the 64-byte `Params` uniform block shared by Stage 1 and Stage 2.
    fn uniform_bytes(&self) -> Vec<u8> {
        encode_params(self.viewport, self.elapsed_nanos, self.style, self.range_per_cell, self.dark_mode)
    }

    /// Publishes or clears the fullscreen mapper quad on `Interface` according to `self.visible`.
    fn sync_draw_list(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Pipeline::Ready { made, .. } = self.pipeline else {
            return Ok(());
        };
        let entries = if self.visible {
            vec![Entry::Draw { placement: made.placement, pointer: Pointer::Ignores }]
        } else {
            Vec::new()
        };
        turn.to(path::<Renderer>(())).send(&DrawList { entries })?;

        Ok(())
    }

    /// Writes current uniforms to the renderer once the pipeline is ready and visible.
    fn write_uniforms(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.visible {
            return Ok(());
        }
        let Pipeline::Ready { made, .. } = self.pipeline else {
            return Ok(());
        };
        let uniforms = made.field.uniforms;
        self.last_uniform_nanos = self.elapsed_nanos;
        if let Ok(bytes) = turn.put(self.uniform_bytes()) {
            turn.to(path::<Renderer>(())).send(&WriteUniforms { uniforms, first: 0, bytes })?;
        }

        Ok(())
    }

    /// Starts making the pipeline from this code's [`RECIPE`], against `frame`'s `Interface` pass.
    fn make(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.pipeline = Pipeline::Making { recipe: RECIPE };
        turn.to(path::<Renderer>(())).ask(&ShapeOf::pass::<Interface>(self.frame), &Nothing)?;

        Ok(())
    }

    /// Makes the pipeline again: what it made is taken off the draw list and released, then made anew from this
    /// code's recipe.
    fn remake(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let releases = self.pipeline.releases();
        if !releases.is_empty() {
            turn.to(path::<Renderer>(())).send(&DrawList { entries: Vec::new() })?;
        }
        for release in &releases {
            turn.to(path::<Renderer>(())).send(release)?;
        }
        turn.log(Level::Info, format_args!("void backdrop moved onto another recipe; remaking its pipeline"));

        self.make(turn)
    }

    /// Marks the pipeline unmade and logs why. It stays of the recipe it was begun from, so code that changed the
    /// recipe while it was being made tries again.
    fn fail(&mut self, step: &str, detail: &impl Debug, turn: &mut Turn<'_, Self>) {
        if let Pipeline::Making { recipe } = self.pipeline {
            self.pipeline = Pipeline::Unmade { recipe };
        }
        turn.log(Level::Error, format_args!("void backdrop {step} refused: {detail:?}"));
    }

    /// Fails as [`Self::fail`] does once the glyph atlas is made, letting go of it: it is made apart from the bundle,
    /// so no refusal of the bundle rolls it back.
    fn fail_lettered(
        &mut self,
        glyph_atlas: TextureId,
        (step, detail): (&str, &impl Debug),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        turn.to(path::<Renderer>(())).send(&Release::Texture(glyph_atlas))?;
        self.fail(step, detail, turn);

        Ok(())
    }

    /// Everything of the pipeline but `glyph_atlas` as one bundle, its glyph slots holding `slot_bytes`, with where each
    /// part of it is made.
    fn bundle(
        &self,
        interface_shape: Shape,
        (glyph_atlas, slot_bytes): (TextureId, Vec<u8>),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(CreateBundle, Bundling), Refused> {
        let mut bundle = BundleBuilder::new();
        let uniforms = bundle.uniforms(CreateUniforms { bytes: turn.put(self.uniform_bytes())? });
        let params = BindingKind::Uniform { bytes: PARAMS_BYTES };

        let field_wgsl = turn.put(Vec::from(FIELD_WGSL))?;
        let field_shape = Shape::flat(ColourFormat::Rgba16Float);
        let field_effect = bundle.effect(
            CreateEffect::new(field_wgsl, Str::from_static("field_main"), field_shape).with_binding(1, 0, params),
        );
        let field_pass = BundleDoes::Effect {
            program: field_effect.into(),
            reads: Vec::new(),
            into: Target::End,
            bindings: vec![BundleBind::new(1, 0, uniforms)],
        };
        let field_passes = vec![BundlePassSpec::of::<VoidFieldPass>(field_pass)];
        let field_frame = bundle.frame(BundleFrame::new(self.field_ends(), Vec::new(), field_passes));

        let quad = bundle.mesh(unit_quad(turn)?);
        let mapper_wgsl = turn.put(Vec::from(MAPPER_WGSL))?;
        let (vertex, fragment) = (Str::from_static("place"), Str::from_static("shade"));
        let slots = BindingKind::Storage { bytes: GLYPH_SLOT_BYTES, access: Access::Read };
        let mapper_program = bundle.program(
            CreateProgram::new(mapper_wgsl, vertex, fragment, FullscreenQuad::layout(), interface_shape)
                .with_binding(0, 0, params)
                .with_binding(0, 1, BindingKind::Texture)
                .with_binding(0, 2, BindingKind::Texture)
                .with_binding(0, 3, BindingKind::Texture)
                .with_binding(0, 4, BindingKind::Sampler)
                .with_binding(0, 5, slots),
        );

        let glyph_slots = bundle.storage(CreateStorage { bytes: turn.put(slot_bytes)? });
        let word_bank = bundle.texture(CreateTexture {
            width: WORD_BANK_WIDTH,
            height: WORD_BANK_HEIGHT,
            format: TextureFormat::R8,
            pixels: turn.put(word_bank_pixels())?,
        });

        let bindings = vec![
            BundleBind::new(0, 0, uniforms),
            BundleBind::new(0, 1, field_frame),
            BundleBind::new(0, 2, glyph_atlas),
            BundleBind::new(0, 3, word_bank),
            BundleBind::new(0, 4, Sampling { filter: Filter::Linear, wrap: Wrap::Clamp }),
            BundleBind::new(0, 5, glyph_slots),
        ];
        let join = BundleJoin::to::<Interface>(self.frame, mapper_program, bindings);
        let placement = bundle.place(BundlePlace::new(quad, BundleDrawn::Count(1), vec![join]));

        let bundling = Bundling {
            glyph_atlas,
            field_effect,
            uniforms,
            field_frame,
            quad,
            mapper_program,
            glyph_slots,
            word_bank,
            placement,
        };

        Ok((bundle.build(), bundling))
    }

    /// What the field's frame ends on: a texture a quarter of the window's size that follows it, or one a quarter of
    /// the viewport's where the backdrop fills an offscreen frame.
    fn field_ends(&self) -> Ends {
        match self.frame {
            Frame::Main(window) => Ends::Follows {
                window,
                width: Scale::Quarter,
                height: Scale::Quarter,
                format: TextureFormat::Rgba16Float,
            },
            Frame::Texture(_) | Frame::Compute(_) => Ends::Texture {
                size: Size {
                    width: (self.viewport.frame_width / 4).max(1),
                    height: (self.viewport.frame_height / 4).max(1),
                },
                format: TextureFormat::Rgba16Float,
            },
        }
    }
}

#[cfg(all(feature = "bundled", not(target_arch = "wasm32")))]
impl aethereal_ui::DefaultPin for VoidBackdrop {
    const PIN: aethereal_ui::PinName = aethereal_ui::PinName::new("void");
    const LAYER: aethereal_ui::PinLayer = aethereal_ui::PinLayer::Back;
    const WASM: &'static [u8] = include_bytes!(env!("AETHEREAL_BLOOMERY_BACKDROP_WASM"));
}

#[actor(parent = aethereal_actor::Anywhere, key = u64, depends(Renderer, StageBus, Windows))]
impl VoidBackdrop {
    /// Starts the two-stage GPU setup against `config.frame`'s `Interface` pass, subscribes to `Tick`, and registers
    /// with [`StageBus`] so `Sumi` / `Washi` theme switches update the void instantaneously.
    fn begin(config: PinConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.subscribe::<Tick>();
        turn.to(path::<StageBus>(())).send(&SubscribeBackdrop)?;
        turn.to(path::<Renderer>(())).ask(&ShapeOf::pass::<Interface>(config.frame), &Nothing)?;

        Ok(Self {
            frame: config.frame,
            viewport: config.viewport,
            palette: Palette::of(Theme::Bloom, Opacity::Solid),
            style: BackdropStyle::default(),
            dark_mode: true,
            visible: true,
            attention: Attention::Unasked,
            range_per_cell: 0.14,
            elapsed_nanos: 0,
            last_uniform_nanos: 0,
            pipeline: Pipeline::Making { recipe: RECIPE },
        })
    }

    /// Advances smooth ocean swell time and updates the 48-byte GPU uniform block, first making the pipeline again
    /// when this code is made from another recipe than it was: a move onto new code keeps a state of the same layout as
    /// it is, so the first tick on the new code is where the backdrop finds it moved.
    #[on]
    fn tick(&mut self, tick: Tick, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.attention == Attention::Unasked {
            self.attend(turn)?;
        }
        if self.pipeline.is_stale(RECIPE) {
            return self.remake(turn);
        }
        if !self.is_moving() {
            turn.unsubscribe::<Tick>();
            return Ok(());
        }
        self.elapsed_nanos = self.elapsed_nanos.saturating_add(tick.delta_nanos);
        if self.elapsed_nanos.saturating_sub(self.last_uniform_nanos) < AMBIENT_STEP_NANOS {
            return Ok(());
        }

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

    /// Synchronizes Sumi Dark / Washi Light theme and occlusion visibility updates sent from [`StageBus`].
    #[tell]
    fn backdrop_control(&mut self, control: BackdropControl, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match control {
            BackdropControl::SetThemeDark(dark) => {
                if self.dark_mode != dark {
                    self.dark_mode = dark;
                    self.write_uniforms(turn)?;
                }
            }
            BackdropControl::SetVisible(visible) => {
                if self.visible != visible {
                    self.visible = visible;
                    if self.visible {
                        self.resume(turn)?;
                    } else {
                        turn.unsubscribe::<Tick>();
                        self.sync_draw_list(turn)?;
                    }
                }
            }
        }

        Ok(())
    }

    /// Has the ocean stand still while the person is at another window, and go on as they come back to this one.
    #[tell]
    fn window_event(&mut self, event: Event, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match event {
            Event::FocusLost => {
                self.attention = Attention::Away;
                turn.unsubscribe::<Tick>();
            }
            Event::FocusGained if self.attention == Attention::Away => {
                self.attention = Attention::Held;
                if self.visible {
                    self.resume(turn)?;
                }
            }
            _ => {}
        }

        Ok(())
    }

    /// Closes the backdrop actor when unpinned from `Screens`.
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
        let Ok(chars) = turn.put_utf8_owned(printable_ascii()) else {
            self.fail("glyph atlas chars", &"unstored", turn);
            return Ok(());
        };
        let mono_face = Face { font: Font::Mono, weight: Weight::Regular, slant: Slant::Upright };
        let atlas = CreateGlyphAtlas { face: mono_face, chars };
        turn.to(path::<Renderer>(())).ask(&atlas, &Lettering { interface_shape })?;

        Ok(())
    }

    #[answer]
    fn glyph_atlas_made(
        &mut self,
        (answered, Lettering { interface_shape }): (Answered<GlyphAtlasMade>, Lettering),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(GlyphAtlasMade::Made(atlas)) = answered else {
            self.fail("glyph atlas", &answered, turn);
            return Ok(());
        };
        let entries = match decode_glyph_entries(turn.read(&atlas.entries)) {
            Ok(entries) => entries,
            Err(why) => return self.fail_lettered(atlas.texture, ("glyph atlas entries", &why), turn),
        };
        let (slot_bytes, range_per_cell) = pack_glyph_slots(
            (atlas.width, atlas.height),
            atlas.ascender_pixels,
            atlas.descender_pixels,
            atlas.range_pixels,
            &entries,
        );
        self.range_per_cell = range_per_cell;
        let (bundle, bundling) = match self.bundle(interface_shape, (atlas.texture, slot_bytes), turn) {
            Ok(bundled) => bundled,
            Err(why) => return self.fail_lettered(atlas.texture, ("pipeline's bytes", &why), turn),
        };
        turn.to(path::<Renderer>(())).ask(&bundle, &bundling)?;

        Ok(())
    }

    /// Keeps the pipeline as made from the recipe it was begun from: code that changed the recipe on the way makes it
    /// again at its next `Tick`.
    #[answer]
    fn bundled(
        &mut self,
        (answered, bundling): (Answered<Bundled>, Bundling),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Bundled::Made(handles)) = &answered else {
            return self.fail_lettered(bundling.glyph_atlas, ("pipeline", &answered), turn);
        };
        let (Some(made), Pipeline::Making { recipe }) = (bundling.made(handles), self.pipeline) else {
            handles.release_all(turn, path::<Renderer>(()))?;
            return self.fail_lettered(bundling.glyph_atlas, ("unwanted pipeline", &answered), turn);
        };
        self.pipeline = Pipeline::Ready { recipe, made };
        self.sync_draw_list(turn)?;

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
            dark_mode: old.form.dark_mode.ok().flatten().unwrap_or(true),
            visible: old.form.visible.ok().flatten().unwrap_or(true),
            attention: old.form.attention.ok().flatten().unwrap_or(Attention::Unasked),
            range_per_cell: old.form.range_per_cell.ok().flatten().unwrap_or(0.14),
            elapsed_nanos: old.form.elapsed_nanos.ok().flatten().unwrap_or(0),
            last_uniform_nanos: old.form.last_uniform_nanos.ok().flatten().unwrap_or(0),
            pipeline: old.form.pipeline.ok().flatten().unwrap_or(Pipeline::Unread),
        })
    }
}

/// Encodes the 64-byte `Params` uniform block matching both WGSL stages.
fn encode_params(
    viewport: Viewport,
    elapsed_nanos: u64,
    style: BackdropStyle,
    range_per_cell: f32,
    dark_mode: bool,
) -> Vec<u8> {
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
    let dark = if dark_mode {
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
        dark,
        0.0_f32,
        0.0_f32,
        0.0_f32,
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

/// Builds a two-triangle fullscreen unit quad mesh, its corners from 0 to 1, as `MAPPER_WGSL` reads them: the renderer's
/// own [`FullscreenQuad`] is from -1 to 1, and alike in all else.
fn unit_quad(turn: &mut Turn<'_, VoidBackdrop>) -> Result<CreateMesh, Refused> {
    let corners: [[f32; 2]; 4] = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    let vertices = turn.put(pack_gpu_slice(&corners))?;
    let indices = turn.put(FullscreenQuad::index_bytes())?;

    Ok(CreateMesh { layout: FullscreenQuad::layout(), vertices, indices })
}
