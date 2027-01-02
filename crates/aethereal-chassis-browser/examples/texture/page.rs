//! The page's entry points, an actor that draws a map into a texture frame and shows it in the window's main frame it
//! makes, listing both placements, the root list's one root, an actor that asks to replace that main frame, and an
//! actor that keeps a glow past one in a frame that ends in floats and darkens it into another.

use crate::said::{Program, say};
use aethereal_actor::{Answered, Beginning, Bytes, Fault, Refused, Render, Start, Tick, Turn, actor, path};
use aethereal_chassis_browser::Browser;
use aethereal_data::{Bound, Plain, Str, text};
use aethereal_render::bundle::{
    BundleBind, BundleBuilder, BundleDrawn, BundleFrameRef, BundleJoin, BundlePlace, Bundled, CreateBundle, Slot,
};
use aethereal_render::draw_list::{DrawList, Entry, Pointer};
use aethereal_render::effect::{CreateEffect, EffectId, Effected};
use aethereal_render::frame::builder::{Effect, FrameBuilder, Onto, depth};
use aethereal_render::frame::{CreateFrame, Ends, Frame, FrameId, FrameRefused, Framed, ShapeOf, Shaped, Size};
use aethereal_render::mesh::FullscreenQuad;
use aethereal_render::pass::{Main, Pass};
use aethereal_render::placement::{Bind, Filter, PlacementId, Resource, Sampling, Wrap};
use aethereal_render::program::{Binding, BindingKind, Blend, CreateProgram};
use aethereal_render::readback::{Pixels, ReadBack, Readable};
use aethereal_render::shape::{ColourFormat, Shape};
use aethereal_render::texture::{TextureFormat, TextureId};
use aethereal_render::{Release, Renderer};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Host, Unbuilt};
use aethereal_window::{InitialWindows, WindowId, Windows};
use wasm_bindgen::JsError;
use wasm_bindgen::prelude::wasm_bindgen;

/// Bootstraps the program on the page with the window root, which opens the page's canvas as the one window,
/// the renderer, which opens WebGPU on it, and the claimer, the mapper, the root list, and the glower.
///
/// # Errors
///
/// When the canvas or WebGPU on it will not open, the page will not be listened to, or a root does not begin.
#[wasm_bindgen(wasm_bindgen_futures = aethereal_chassis_browser::wasm_bindgen_futures)]
pub async fn start() -> Result<Program, JsError> {
    let started = Browser::program()
        .with_cycle::<(Tick, Render)>()
        // Its blobs hold a frame of a large canvas.
        .with_engine(EngineSettings { blob_bytes: 1 << 26, ..Default::default() })
        .root::<Windows>()
        .root::<Renderer>()
        .root::<Claimer>()
        .root::<Mapper>()
        .root::<Glower>()
        .draws::<(Mapper,)>()
        .run()?
        .await?;

    Ok(Program::from(started))
}

/// The claimer needs no window and has no settings.
impl<H: Host> Bootstrap<H> for Claimer {
    const SECTION: &'static str = "claimer";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), Nothing)?;

        Ok(())
    }
}

/// The mapper draws on the one window the window root opened.
impl<H: Host> Bootstrap<H> for Mapper {
    const SECTION: &'static str = "mapper";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, H, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), Shows { window: windows.first().id() })?;

        Ok(())
    }
}

/// The glower needs no window and has no settings.
impl<H: Host> Bootstrap<H> for Glower {
    const SECTION: &'static str = "glower";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), Nothing)?;

        Ok(())
    }
}

/// An empty config, and the context of an ask that needs none.
#[derive(Plain)]
#[kind(name = "aether.example.nothing")]
struct Nothing;

/// The mapper's config: the window it draws on.
#[derive(Plain)]
#[kind(name = "aether.example.shows")]
struct Shows {
    window: WindowId,
}

/// The one pass of the map's frame.
#[derive(Plain)]
#[kind(name = "aether.example.mapping")]
struct Mapping;

impl Pass for Mapping {}

/// A program that fills the quad over the whole map, red on its left half and blue on its right.
const MAP: &str = "
@vertex
fn place(@location(0) corner: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4(corner, 0.0, 1.0);
}

@fragment
fn shade(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    return select(vec4(0.0, 0.0, 1.0, 1.0), vec4(1.0, 0.0, 0.0, 1.0), at.x < 32.0);
}
";

/// A program that draws the quad over the middle half of the canvas, sampling the map across it.
const SHOW: &str = "
@group(0) @binding(0) var map: texture_2d<f32>;
@group(0) @binding(1) var soft: sampler;

struct Between {
    @builtin(position) at: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn place(@location(0) corner: vec2<f32>) -> Between {
    return Between(vec4(corner * 0.5, 0.0, 1.0), vec2(corner.x * 0.5 + 0.5, 0.5 - corner.y * 0.5));
}

@fragment
fn shade(between: Between) -> @location(0) vec4<f32> {
    return textureSample(map, soft, between.uv);
}
";

/// The map's size: a side of 64 pixels.
const MAP_SIZE: Size = Size { width: 64, height: 64 };

/// The frames drawn before the mapper reads one back, and between releasing the map and reading again.
const SETTLED: u32 = 3;

/// The mapper: it asks for all it draws in one bundle: the map's frame, a placement in it, the window's main frame, and
/// the quad that shows the map in it, and lists both placements, the map's frame's root list as the mapper is its maker.
/// Once a few frames are
/// drawn it reads back the window and the map, releases the map's frame, and reads the window back again.
#[derive(Bound)]
#[kind(name = "aether.example.mapper")]
enum Mapper {
    /// Its asks are under way, and nothing is placed on `window`.
    Making { window: WindowId },
    /// The quad is placed on `window`: `drawn` frames have passed since.
    Drawing { window: WindowId, map: FrameId, texture: TextureId, drawn: u32 },
    /// The map's frame is released: `drawn` frames have passed since.
    Released { window: WindowId, texture: TextureId, drawn: u32 },
    /// It has read back all it reads.
    Done,
}

/// Where what the mapper lists and reads back is in the bundle it asked for.
#[derive(Plain)]
#[kind(name = "aether.example.asked")]
struct Asked {
    map: Slot<FrameId>,
    main: Slot<FrameId>,
    mapped: Slot<PlacementId>,
    shown: Slot<PlacementId>,
}

/// What was asked to be read back.
#[derive(Plain)]
#[kind(name = "aether.example.of")]
enum Of {
    /// The window, with the map's frame still made.
    Shown,
    /// The map.
    Map,
    /// The window, the map's frame released.
    Kept,
    /// The map, its frame released.
    Released,
}

#[actor(depends(Renderer, Claimer))]
impl Mapper {
    fn begin(shows: Shows, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.subscribe::<Start>();
        turn.subscribe::<Tick>();

        Ok(Self::Making { window: shows.window })
    }

    #[on]
    fn start(&mut self, _: Start, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Self::Making { window } = *self else {
            return Ok(());
        };
        turn.to(path::<Renderer>(())).ask(&ShapeOf::pass::<Main>(Frame::Main(window)), &Nothing)?;

        Ok(())
    }

    #[on]
    fn tick(&mut self, _: Tick, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match *self {
            Self::Drawing { window, map, texture, drawn } if drawn < SETTLED => {
                *self = Self::Drawing { window, map, texture, drawn: drawn + 1 };
            }
            Self::Drawing { window, map, texture, .. } => {
                turn.to(path::<Renderer>(()))
                    .ask(&ReadBack { of: Readable::Frame(window) }, &Of::Shown)?
                    .ask(&ReadBack { of: Readable::Texture(texture) }, &Of::Map)?
                    .send(&Release::Frame(map))?;
                *self = Self::Released { window, texture, drawn: 0 };
            }
            Self::Released { window, texture, drawn } if drawn < SETTLED => {
                *self = Self::Released { window, texture, drawn: drawn + 1 };
            }
            Self::Released { window, texture, .. } => {
                turn.to(path::<Renderer>(()))
                    .ask(&ReadBack { of: Readable::Frame(window) }, &Of::Kept)?
                    .ask(&ReadBack { of: Readable::Texture(texture) }, &Of::Released)?;
                *self = Self::Done;
            }
            Self::Making { .. } | Self::Done => {}
        }

        Ok(())
    }

    #[answer]
    fn shaped(&mut self, (answered, _): (Answered<Shaped>, Nothing), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Answered::Yes(Shaped::Shape(shape)) = answered else {
            say(format!("the window's main pass has no shape: {answered:?}"));
            return Ok(());
        };
        let Self::Making { window } = *self else {
            return Ok(());
        };
        let Some(colour) = shape.colour() else {
            say("the window's main pass has no colour target".to_owned());
            return Ok(());
        };
        let frames = match (map_frame(), main_frame(window)) {
            (Ok(map), Ok(main)) => (map, main),
            (Err(why), _) | (_, Err(why)) => {
                say(format!("a frame was not built: {why:?}"));
                return Ok(());
            }
        };
        let (bundle, asked) = match mapped(window, colour, frames, turn) {
            Ok(mapped) => mapped,
            Err(why) => {
                say(format!("nothing asked: {why}"));
                return Ok(());
            }
        };
        turn.to(path::<Renderer>(())).ask(&bundle, &asked)?;

        Ok(())
    }

    /// All of it made, both placements are listed, and the claimer is told to ask for the main frame.
    #[answer]
    fn bundled(
        &mut self,
        (answered, asked): (Answered<Bundled>, Asked),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Bundled::Made(made)) = answered else {
            say(format!("the map was not made: {answered:?}"));
            return Ok(());
        };
        let Self::Making { window } = *self else {
            return Ok(());
        };
        let frames = (made.frame(asked.map), made.frame_texture(asked.map), made.frame(asked.main));
        let placed = (made.placement(asked.mapped), made.placement(asked.shown));
        let ((Some(map), Some(texture), Some(main)), (Some(mapped), Some(shown))) = (frames, placed) else {
            say(format!("the map is not where it was asked for: {made:?}"));
            return Ok(());
        };
        say(format!("made map {map:?} {texture:?}"));
        say(format!("made main {main:?}"));
        let entries = [mapped, shown].map(|placement| Entry::Draw { placement, pointer: Pointer::Ignores });
        turn.to(path::<Renderer>(())).send(&DrawList { entries: entries.to_vec() })?;
        turn.to(path::<Claimer>(())).send(&Claim { window })?;
        say(String::from("placed map show"));
        *self = Self::Drawing { window, map, texture, drawn: 0 };

        Ok(())
    }

    #[answer]
    fn pixels(&mut self, (answered, of): (Answered<Pixels>, Of), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Answered::Yes(Pixels::Read { width, height, pixels, .. }) = answered else {
            let what = match of {
                Of::Shown | Of::Kept => "frame",
                Of::Map | Of::Released => "map",
            };
            say(format!("unread {what}={answered:?}"));
            return Ok(());
        };
        let read = turn.read(&pixels);
        let left = pixel(read, width, width * 3 / 8, height / 2);
        let right = pixel(read, width, width * 5 / 8, height / 2);
        let corner = pixel(read, width, 2, 2);
        let said = match of {
            Of::Shown => format!("frame shown width={width} left={left} right={right} corner={corner}"),
            Of::Kept => format!("frame kept width={width} left={left} right={right} corner={corner}"),
            Of::Map | Of::Released => format!("map width={width} height={height} left={left} right={right}"),
        };
        say(said);

        Ok(())
    }
}

/// The map and the quad that shows it as one bundle: `map`, the frame the map is drawn into, `main`, the main frame of
/// `window`, in place of the renderer's own and of `colour`, and a program and a placement for each, each step naming
/// those before it.
fn mapped(
    window: WindowId,
    colour: ColourFormat,
    (map, main): (CreateFrame, CreateFrame),
    turn: &mut Turn<'_, Mapper>,
) -> Result<(CreateBundle, Asked), Refused> {
    let mut bundle = BundleBuilder::new();
    let (map, main) = (bundle.frame(map), bundle.frame(main));
    let quad = bundle.fullscreen_quad(turn)?;

    let map_shape = Shape::flat(ColourFormat::Rgba8);
    let draw_map = bundle.program(program(turn.put(Vec::from(MAP))?, map_shape));
    let join = BundleJoin::to::<Mapping>(map.as_texture_frame(), draw_map, Vec::new());
    let mapped = bundle.place(BundlePlace::new(quad, BundleDrawn::Count(1), vec![join]));

    let show = program(turn.put(Vec::from(SHOW))?, Shape::with_depth(colour))
        .with_binding(0, 0, BindingKind::Texture)
        .with_binding(0, 1, BindingKind::Sampler);
    let show = bundle.program(show);
    let sampling = Sampling { filter: Filter::Nearest, wrap: Wrap::Clamp };
    let bindings = vec![BundleBind::new(0, 0, map), BundleBind::new(0, 1, sampling)];
    let join = BundleJoin::to::<Main>(BundleFrameRef::Main(window), show, bindings);
    let shown = bundle.place(BundlePlace::new(quad, BundleDrawn::Count(1), vec![join]));

    Ok((bundle.build(), Asked { map, main, mapped, shown }))
}

/// A program of the WGSL the blob `wgsl` holds over the quad, drawing into `shape`.
fn program(wgsl: Bytes, shape: Shape) -> CreateProgram {
    CreateProgram::new(wgsl, text!("place"), text!("shade"), FullscreenQuad::layout(), shape)
}

/// The map's frame: one pass, [`Mapping`], onto a texture of its own.
fn map_frame() -> Result<CreateFrame, FrameRefused> {
    FrameBuilder::on(Ends::Texture { size: MAP_SIZE, format: TextureFormat::Rgba8 })
        .finish(Mapping, Onto(depth::Off, ()))
}

/// The window's main frame: one pass, [`Main`], onto it, writing depth, as the renderer's own is.
fn main_frame(window: WindowId) -> Result<CreateFrame, FrameRefused> {
    FrameBuilder::on(Ends::Window(window)).finish(Main, Onto(depth::Write, ()))
}

/// The pixel at `x`, `y` of `pixels`, `width` across, four bytes each.
fn pixel(pixels: &[u8], width: u32, x: u32, y: u32) -> String {
    let at = ((y * width + x) * 4) as usize;
    let channels = pixels.get(at..at + 4).unwrap_or_default();

    channels.iter().map(u8::to_string).collect::<Vec<_>>().join(",")
}

/// Asks the claimer to make a main frame of `window`, which another made.
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.example.claim")]
struct Claim {
    window: WindowId,
}

/// The claimer: told to, it asks to make a main frame of a window whose main frame the mapper owns, and says what it
/// was answered.
#[derive(Bound)]
#[kind(name = "aether.example.claimer")]
struct Claimer;

/// Who told the claimer to claim: the owner it expects to be named.
#[derive(Plain)]
#[kind(name = "aether.example.told")]
struct Told {
    by: u64,
}

#[actor(depends(Renderer))]
impl Claimer {
    fn begin(_: Nothing) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn claim(&mut self, claim: Claim, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let by = turn.sender().id().bits();
        let create = match main_frame(claim.window) {
            Ok(create) => create,
            Err(why) => {
                say(format!("the claim was not built: {why:?}"));
                return Ok(());
            }
        };
        turn.to(path::<Renderer>(())).ask(&create, &Told { by })?;

        Ok(())
    }

    #[answer]
    fn framed(&mut self, (answered, told): (Answered<Framed>, Told)) -> Result<(), Fault> {
        let said = match answered {
            Answered::Yes(Framed::Refused(FrameRefused::Owned { owner })) => {
                let named = owner.bits() == told.by;
                format!("refused claim owned_by_mapper={named}")
            }
            answered => format!("claim answered={answered:?}"),
        };
        say(said);

        Ok(())
    }
}

/// The one pass of the glow's frame.
#[derive(Plain)]
#[kind(name = "aether.example.lighting")]
struct Lighting;

impl Pass for Lighting {}

/// The one pass of the frame that darkens the glow.
#[derive(Plain)]
#[kind(name = "aether.example.darkening")]
struct Darkening;

impl Pass for Darkening {}

/// An effect that reads nothing and writes a glow of 2.5, past what a byte holds.
const GLOW: &str = "
@fragment
fn glow(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    return vec4(2.5, 2.5, 2.5, 1.0);
}
";

/// An effect that samples the glow smoothly and darkens it by a quarter, to 0.625, which a byte holds.
const DARKEN: &str = "
@group(1) @binding(0) var glow: texture_2d<f32>;
@group(1) @binding(1) var smoothly: sampler;

@fragment
fn darken(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    return textureSample(glow, smoothly, uv) / 4.0;
}
";

/// The size of the glow's frame and of the frame that darkens it: a side of 8 pixels.
const GLOW_SIZE: Size = Size { width: 8, height: 8 };

/// What a byte of 0.625 reads, 0.625 of 255 rounded.
const DARKENED: u8 = 159;

/// The glower: it makes a frame that ends in floats, holding a glow past one, and a frame whose effect samples that
/// texture and darkens it into bytes. Once a few frames are drawn it reads both back.
#[derive(Bound)]
#[kind(name = "aether.example.glower")]
enum Glower {
    /// Its asks are under way.
    Making,
    /// Both frames are made: `drawn` frames have passed since.
    Drawing { glow: TextureId, darkened: TextureId, drawn: u32 },
    /// It has read back both.
    Done,
}

/// Which effect, and then which frame, was asked for, with what was made before it.
#[derive(Plain)]
#[kind(name = "aether.example.glowing")]
enum Glowing {
    /// The glow's.
    Glow,
    /// The darkening's, once the glow's frame ended on `glow`.
    Darken { glow: TextureId },
}

/// Which texture was asked to be read back.
#[derive(Plain)]
#[kind(name = "aether.example.glowed")]
enum Glowed {
    /// The glow, of floats.
    Glow,
    /// The glow darkened, of bytes.
    Darkened,
}

#[actor(depends(Renderer))]
impl Glower {
    fn begin(_: Nothing, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.subscribe::<Start>();
        turn.subscribe::<Tick>();

        Ok(Self::Making)
    }

    #[on]
    fn start(&mut self, _: Start, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let wgsl = match turn.put(Vec::from(GLOW)) {
            Ok(wgsl) => wgsl,
            Err(why) => {
                say(format!("no glow asked: {why}"));
                return Ok(());
            }
        };
        let glow = effect(wgsl, "glow", Vec::new(), ColourFormat::Rgba16Float);
        turn.to(path::<Renderer>(())).ask(&glow, &Glowing::Glow)?;

        Ok(())
    }

    #[on]
    fn tick(&mut self, _: Tick, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match *self {
            Self::Drawing { glow, darkened, drawn } if drawn < SETTLED => {
                *self = Self::Drawing { glow, darkened, drawn: drawn + 1 };
            }
            Self::Drawing { glow, darkened, .. } => {
                turn.to(path::<Renderer>(()))
                    .ask(&ReadBack { of: Readable::Texture(glow) }, &Glowed::Glow)?
                    .ask(&ReadBack { of: Readable::Texture(darkened) }, &Glowed::Darkened)?;
                *self = Self::Done;
            }
            Self::Making | Self::Done => {}
        }

        Ok(())
    }

    #[answer]
    fn effected(
        &mut self,
        (answered, glowing): (Answered<Effected>, Glowing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Effected::Made(made)) = answered else {
            say(format!("an effect was not made: {answered:?}"));
            return Ok(());
        };
        let Some(made) = EffectId::<()>::of(&made) else {
            say(format!("an effect reads what it was not asked to: {:?}", made.reads()));
            return Ok(());
        };
        let built = match glowing {
            Glowing::Glow => {
                let ends = Ends::Texture { size: GLOW_SIZE, format: TextureFormat::Rgba16Float };
                FrameBuilder::on(ends).finish(Lighting, Effect::new(&made, ()))
            }
            Glowing::Darken { glow } => {
                let smoothly = Sampling { filter: Filter::Linear, wrap: Wrap::Clamp };
                let bindings = vec![
                    Bind { group: 1, binding: 0, to: Resource::Texture(glow) },
                    Bind { group: 1, binding: 1, to: Resource::Sampler(smoothly) },
                ];
                let ends = Ends::Texture { size: GLOW_SIZE, format: TextureFormat::Rgba8 };
                FrameBuilder::on(ends).finish(Darkening, Effect::new(&made, ()).bound(bindings))
            }
        };
        let create = match built {
            Ok(create) => create,
            Err(why) => {
                say(format!("a glow frame was not built: {why:?}"));
                return Ok(());
            }
        };
        turn.to(path::<Renderer>(())).ask(&create, &glowing)?;

        Ok(())
    }

    #[answer]
    fn framed(
        &mut self,
        (answered, glowing): (Answered<Framed>, Glowing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Framed::Texture { texture, .. }) = answered else {
            say(format!("a glow frame was not made: {answered:?}"));
            return Ok(());
        };
        let glow = match glowing {
            Glowing::Glow => texture,
            Glowing::Darken { glow } => {
                say(format!("made darkened {texture:?}"));
                *self = Self::Drawing { glow, darkened: texture, drawn: 0 };
                return Ok(());
            }
        };
        say(format!("made glow {glow:?}"));
        let wgsl = match turn.put(Vec::from(DARKEN)) {
            Ok(wgsl) => wgsl,
            Err(why) => {
                say(format!("no darkening asked: {why}"));
                return Ok(());
            }
        };
        let bindings = vec![
            Binding { group: 1, binding: 0, kind: BindingKind::Texture },
            Binding { group: 1, binding: 1, kind: BindingKind::Sampler },
        ];
        let darken = effect(wgsl, "darken", bindings, ColourFormat::Rgba8);
        turn.to(path::<Renderer>(())).ask(&darken, &Glowing::Darken { glow })?;

        Ok(())
    }

    #[answer]
    fn pixels(
        &mut self,
        (answered, glowed): (Answered<Pixels>, Glowed),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Pixels::Read { format, pixels, .. }) = answered else {
            say(format!("unread glow={answered:?}"));
            return Ok(());
        };
        let read = turn.read(&pixels);
        let said = match glowed {
            Glowed::Glow => format!("glow format={format:?} bytes={} red={}", read.len(), half(read)),
            Glowed::Darkened => {
                let byte = read.first().copied().unwrap_or_default();
                let near = byte.abs_diff(DARKENED) <= 1;
                format!("darkened format={format:?} red={byte} expected={DARKENED} near={near}")
            }
        };
        say(said);

        Ok(())
    }
}

/// An effect of the WGSL the blob `wgsl` holds, its fragment stage `fragment`, reading no target, binding `bindings`,
/// and drawing into `colour`.
fn effect(wgsl: Bytes, fragment: &'static str, bindings: Vec<Binding>, colour: ColourFormat) -> CreateEffect {
    CreateEffect {
        wgsl,
        fragment: Str::from_static(fragment),
        reads: Vec::new(),
        bindings,
        blend: Blend::Opaque,
        shape: Shape::flat(colour),
    }
}

/// The finite float the first two bytes of `pixels` hold, a 16-bit float, little-endian: the red of a pixel of
/// `Rgba16Float`.
fn half(pixels: &[u8]) -> f32 {
    let bits = pixels.first_chunk::<2>().map_or(0, |bytes| u16::from_le_bytes(*bytes));
    let exponent = i32::from((bits >> 10) & 0x1f);
    let fraction = f32::from(bits & 0x3ff) / 1024.0;
    let magnitude = if exponent == 0 {
        fraction * 2.0_f32.powi(-14)
    } else {
        (1.0 + fraction) * 2.0_f32.powi(exponent - 15)
    };
    let negative = bits >> 15 == 1;

    if negative {
        -magnitude
    } else {
        magnitude
    }
}
