//! The page's entry points, and an actor that places two squares and a tint over them and lists them, the root list's
//! one root, then reads back what was drawn and the storage it drew from.

use crate::said::{Program, say};
use aethereal_actor::{Answered, Beginning, Fault, Refused, Render, Start, Tick, Turn, actor, path};
use aethereal_chassis_browser::Browser;
use aethereal_data::{Bound, Plain, text};
use aethereal_render::Renderer;
use aethereal_render::bundle::{
    BundleBind, BundleBuilder, BundleDrawn, BundleFrameRef, BundleJoin, BundlePlace, Bundled, CreateBundle, Slot,
};
use aethereal_render::draw_list::{DrawList, Entry, Pointer};
use aethereal_render::frame::{Frame, ShapeOf, Shaped};
use aethereal_render::mesh::FullscreenQuad;
use aethereal_render::pass::Main;
use aethereal_render::placement::PlacementId;
use aethereal_render::program::{Access, BindingKind, Blend, CreateProgram};
use aethereal_render::readback::{Pixels, ReadBack, ReadStorage, Readable, StorageContents};
use aethereal_render::shape::Shape;
use aethereal_render::storage::{CreateStorage, StorageId};
use aethereal_render::texture::{CreateTexture, TextureFormat, TextureId};
use aethereal_render::timing::{TimeFrame, Timed};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Host, Unbuilt};
use aethereal_window::{InitialWindows, WindowId, Windows};
use wasm_bindgen::JsError;
use wasm_bindgen::prelude::wasm_bindgen;

/// Bootstraps the program on the page with the window root, which opens the page's canvas as the one window,
/// the renderer, which opens WebGPU on it, and the reader, the root list.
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
        .root::<Reader>()
        .draws::<(Reader,)>()
        .run()?
        .await?;

    Ok(Program::from(started))
}

/// The reader draws on the one window the window root opened.
impl<H: Host> Bootstrap<H> for Reader {
    const SECTION: &'static str = "reader";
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

/// The context of an ask that needs none.
#[derive(Plain)]
#[kind(name = "aether.example.nothing")]
struct Nothing;

/// The reader's config: the window it draws on.
#[derive(Plain)]
#[kind(name = "aether.example.shows")]
struct Shows {
    window: WindowId,
}

/// A program that draws the quad at each splat it reads from storage, by its instance: its place, its size, and its
/// colour.
const SPLATS: &str = "
struct Splat { at: vec2<f32>, size: vec2<f32>, colour: vec4<f32> }

@group(0) @binding(0) var<storage, read> splats: array<Splat>;

struct Between {
    @builtin(position) at: vec4<f32>,
    @location(0) colour: vec4<f32>,
}

@vertex
fn place(@location(0) corner: vec2<f32>, @builtin(instance_index) at: u32) -> Between {
    let splat = splats[at];
    return Between(vec4(corner * splat.size + splat.at, 0.0, 1.0), splat.colour);
}

@fragment
fn shade(between: Between) -> @location(0) vec4<f32> {
    return between.colour;
}
";

/// A program that draws the quad over the left half of the canvas, halving the red of what it covers.
const TINT: &str = "
@vertex
fn cover(@location(0) corner: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4(corner.x * 0.5 - 0.5, corner.y, 0.0, 1.0);
}

@fragment
fn tint() -> @location(0) vec4<f32> {
    return vec4(0.5, 1.0, 1.0, 1.0);
}
";

/// The splats the storage holds, and is read back: a red square left of the middle, under the tint, and a green one
/// right of it, each a place, a size, a colour.
const SPLATS_HELD: [f32; 16] = [-0.5, 0.0, 0.3, 0.3, 1.0, 0.0, 0.0, 1.0, 0.5, 0.0, 0.3, 0.3, 0.0, 1.0, 0.0, 1.0];

/// The texture read back: two by two, each byte its own.
const TEXELS: [u8; 16] = [10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120, 130, 140, 150, 160];

/// The frames drawn before the reader reads one back, so both placements are drawn.
const SETTLED: u32 = 3;

/// The reader: it asks for all it draws and reads back in one bundle, placed there, lists it, and once a few frames are
/// drawn reads back a frame, its texture, its storage, and a frame's time.
#[derive(Bound)]
#[kind(name = "aether.example.reader")]
enum Reader {
    /// Its asks are under way, and nothing is placed on `window`.
    Making { window: WindowId },
    /// Both are placed on `window` and the texture made: `drawn` frames have passed since.
    Drawing { window: WindowId, texture: TextureId, storage: StorageId, drawn: u32 },
    /// It has asked for what it reads back.
    Asked,
}

/// Where what the reader lists and reads back is in the bundle it asked for.
#[derive(Plain)]
#[kind(name = "aether.example.asked")]
struct Asked {
    storage: Slot<StorageId>,
    texture: Slot<TextureId>,
    splats: Slot<PlacementId>,
    tint: Slot<PlacementId>,
}

/// What was asked to be read back.
#[derive(Plain)]
#[kind(name = "aether.example.of")]
enum Of {
    Frame,
    Texture,
}

#[actor(depends(Renderer))]
impl Reader {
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
        let Self::Drawing { window, texture, storage, drawn } = *self else {
            return Ok(());
        };
        if drawn < SETTLED {
            *self = Self::Drawing { window, texture, storage, drawn: drawn + 1 };
            return Ok(());
        }
        turn.to(path::<Renderer>(()))
            .ask(&ReadBack { of: Readable::Frame(window) }, &Of::Frame)?
            .ask(&ReadBack { of: Readable::Texture(texture) }, &Of::Texture)?
            .ask(&ReadStorage::whole(storage), &Nothing)?
            .ask(&TimeFrame, &Nothing)?;
        *self = Self::Asked;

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
        let (bundle, asked) = match drawn(window, shape, turn) {
            Ok(drawn) => drawn,
            Err(why) => {
                say(format!("nothing asked: {why}"));
                return Ok(());
            }
        };
        turn.to(path::<Renderer>(())).ask(&bundle, &asked)?;

        Ok(())
    }

    #[answer]
    fn bundled(
        &mut self,
        (answered, asked): (Answered<Bundled>, Asked),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Bundled::Made(made)) = answered else {
            say(format!("nothing was made: {answered:?}"));
            return Ok(());
        };
        let Self::Making { window } = *self else {
            return Ok(());
        };
        let placed = (made.placement(asked.splats), made.placement(asked.tint));
        let held = (made.storage(asked.storage), made.texture(asked.texture));
        let ((Some(splats), Some(tint)), (Some(storage), Some(texture))) = (placed, held) else {
            say(format!("what was made is not where it was asked for: {made:?}"));
            return Ok(());
        };
        // The tint is listed after the splats, so it is drawn over them.
        let entries = [splats, tint].map(|placement| Entry::Draw { placement, pointer: Pointer::Ignores });
        turn.to(path::<Renderer>(())).send(&DrawList { entries: entries.to_vec() })?;
        say(String::from("placed splats tint texture"));
        *self = Self::Drawing { window, texture, storage, drawn: 0 };

        Ok(())
    }

    #[answer]
    fn pixels(&mut self, (answered, of): (Answered<Pixels>, Of), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Answered::Yes(Pixels::Read { width, height, format, pixels }) = answered else {
            say(format!("nothing was read: {answered:?}"));
            return Ok(());
        };
        let read = turn.read(&pixels);
        let said = match of {
            Of::Frame => {
                let tinted = pixel(read, width, width / 4, height / 2);
                let green = pixel(read, width, width * 3 / 4, height / 2);
                let corner = pixel(read, width, 2, 2);
                let bytes = read.len();
                format!(
                    "frame width={width} height={height} format={format:?} bytes={bytes} tinted_red={tinted} \
                     green={green} corner={corner}"
                )
            }
            Of::Texture => {
                let same = read == TEXELS;
                format!("texture width={width} height={height} same={same} bytes={read:?}")
            }
        };
        say(said);

        Ok(())
    }

    #[answer]
    fn storage_contents(
        &mut self,
        (answered, _): (Answered<StorageContents>, Nothing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(StorageContents::Read { bytes }) = answered else {
            say(format!("the storage was not read: {answered:?}"));
            return Ok(());
        };
        let read = turn.read(&bytes);
        let same = read == floats(SPLATS_HELD);
        let bytes = read.len();
        say(format!("storage bytes={bytes} same={same}"));

        Ok(())
    }

    #[answer]
    fn timed(&mut self, (answered, _): (Answered<Timed>, Nothing)) -> Result<(), Fault> {
        let said = match answered {
            Answered::Yes(Timed::Took { passes }) => format!("timed passes_nanos={passes:?}"),
            Answered::Yes(Timed::Refused(why)) => format!("refused timing={why:?}"),
            Answered::No(why) => format!("unanswered timing={why:?}"),
        };
        say(said);

        Ok(())
    }
}

/// What the reader draws and reads back as one bundle, drawn into the main pass of `window`, which is of `shape`: the
/// splats' storage, the texture, and over one quad the program of each of the two placements, each step naming those
/// before it.
fn drawn(window: WindowId, shape: Shape, turn: &mut Turn<'_, Reader>) -> Result<(CreateBundle, Asked), Refused> {
    let main = BundleFrameRef::Main(window);
    let mut bundle = BundleBuilder::new();
    let storage = bundle.storage(CreateStorage { bytes: turn.put(floats(SPLATS_HELD))? });
    let pixels = turn.put(TEXELS.to_vec())?;
    let texture = bundle.texture(CreateTexture { width: 2, height: 2, format: TextureFormat::Rgba8, pixels });
    let quad = bundle.fullscreen_quad(turn)?;

    let wgsl = turn.put(Vec::from(SPLATS))?;
    let splats = CreateProgram::new(wgsl, text!("place"), text!("shade"), FullscreenQuad::layout(), shape);
    let held = BindingKind::Storage { bytes: 32, access: Access::Read };
    let splats = bundle.program(splats.with_binding(0, 0, held));
    let join = BundleJoin::to::<Main>(main, splats, vec![BundleBind::new(0, 0, storage)]);
    let splats = bundle.place(BundlePlace::new(quad, BundleDrawn::Count(2), vec![join]));

    let wgsl = turn.put(Vec::from(TINT))?;
    let tint = CreateProgram::new(wgsl, text!("cover"), text!("tint"), FullscreenQuad::layout(), shape);
    let tint = bundle.program(tint.with_blend(Blend::Multiply));
    let join = BundleJoin::to::<Main>(main, tint, Vec::new());
    let tint = bundle.place(BundlePlace::new(quad, BundleDrawn::Count(1), vec![join]));

    Ok((bundle.build(), Asked { storage, texture, splats, tint }))
}

/// The bytes of `values`, as a blob is put.
fn bytes(values: impl IntoIterator<Item = u32>) -> Vec<u8> {
    values.into_iter().flat_map(u32::to_ne_bytes).collect()
}

/// The bytes of `values`, floats, as a blob is put.
fn floats(values: impl IntoIterator<Item = f32>) -> Vec<u8> {
    bytes(values.into_iter().map(f32::to_bits))
}

/// The pixel at `x`, `y` of `pixels`, `width` across, four bytes each.
fn pixel(pixels: &[u8], width: u32, x: u32, y: u32) -> String {
    let at = ((y * width + x) * 4) as usize;
    let channels = pixels.get(at..at + 4).unwrap_or_default();

    channels.iter().map(u8::to_string).collect::<Vec<_>>().join(",")
}
