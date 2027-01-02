//! The page's entry points, and an actor that asks in one bundle for items in storage, the window's main frame with three
//! compute passes before the one that draws, the dispatches into them of the three passes of an ordered compaction that
//! culls the items into a list and a count each frame, and the placement of a program drawn as many times as the count
//! says, lists them all, the root list's one root, then reads the count and the list back to see that the GPU kept what
//! it expects, in order.

use crate::said::{Program, say};
use aethereal_actor::{Answered, Beginning, Fault, Refused, Render, Start, Tick, Turn, actor, path};
use aethereal_chassis_browser::Browser;
use aethereal_data::{Bound, Plain, Str, text};
use aethereal_render::Renderer;
use aethereal_render::bundle::{
    BundleBind, BundleBuilder, BundleDispatch, BundleDispatchTarget, BundleDrawn, BundleFrameRef, BundleInvocations,
    BundleJoin, BundlePlace, Bundled, CreateBundle, Slot,
};
use aethereal_render::compute::CreateCompute;
use aethereal_render::dispatch::{DispatchId, Runs};
use aethereal_render::draw_list::{DrawList, Entry, Pointer};
use aethereal_render::frame::builder::{FrameBuilder, Onto, depth};
use aethereal_render::frame::{CreateFrame, Ends, Frame, FrameRefused, ShapeOf, Shaped};
use aethereal_render::mesh::FullscreenQuad;
use aethereal_render::pass::{Main, Pass};
use aethereal_render::placement::PlacementId;
use aethereal_render::program::{Access, Binding, BindingKind, CreateProgram};
use aethereal_render::readback::{ReadStorage, StorageContents};
use aethereal_render::shaders::WORKGROUP_SIZE;
use aethereal_render::shape::Shape;
use aethereal_render::storage::{CreateStorage, StorageId};
use aethereal_render::timing::{TimeFrame, Timed};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Host, Unbuilt};
use aethereal_window::{InitialWindows, WindowId, Windows};
use wasm_bindgen::JsError;
use wasm_bindgen::prelude::wasm_bindgen;

/// Bootstraps the program on the page with the window root, which opens the page's canvas as the one window,
/// the renderer, which opens WebGPU on it, and the culler, the root list.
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
        .root::<Culler>()
        .draws::<(Culler,)>()
        .run()?
        .await?;

    Ok(Program::from(started))
}

/// The culler draws on the one window the window root opened.
impl<H: Host> Bootstrap<H> for Culler {
    const SECTION: &'static str = "culler";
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

/// The culler's config: the window it draws on.
#[derive(Plain)]
#[kind(name = "aether.example.shows")]
struct Shows {
    window: WindowId,
}

/// The compaction's first pass: each workgroup counts the items inside the disc it keeps.
#[derive(Plain)]
#[kind(name = "aether.example.tally")]
struct Tally;

impl Pass for Tally {}

/// The compaction's second pass: one workgroup scans the counts into where each workgroup's kept items begin, and
/// writes how many were kept into the draw's arguments.
#[derive(Plain)]
#[kind(name = "aether.example.offsets")]
struct Offsets;

impl Pass for Offsets {}

/// The compaction's third pass: each kept item's index is written at its place in the list.
#[derive(Plain)]
#[kind(name = "aether.example.scatter")]
struct Scatter;

impl Pass for Scatter {}

/// The cull, `cull.wesl`, linked to WGSL by the build script with the shared `scan` and `compact` pieces: an entry
/// point for each of the compaction's three passes.
const CULL: &str = include_str!(concat!(env!("OUT_DIR"), "/indirect_cull.wgsl"));

/// A program that draws the quad, small, at the item the visible list names for its instance, coloured by the item's
/// place among all of them.
const DOTS: &str = "
@group(0) @binding(0) var<storage, read> items: array<vec2<f32>>;
@group(0) @binding(1) var<storage, read> visible: array<u32>;

struct Between {
    @builtin(position) at: vec4<f32>,
    @location(0) colour: vec4<f32>,
}

@vertex
fn place(@location(0) corner: vec2<f32>, @builtin(instance_index) at: u32) -> Between {
    let item = visible[at];
    let hue = f32(item) / f32(arrayLength(&items));
    return Between(vec4(corner * 0.02 + items[item], 0.0, 1.0), vec4(hue, 0.7, 1.0 - hue, 1.0));
}

@fragment
fn shade(between: Between) -> @location(0) vec4<f32> {
    return between.colour;
}
";

/// The items along each side of the grid they lie on.
const SIDE: u32 = 32;

/// The items: each a place of two floats, eight bytes. They span four of the compaction's workgroups.
const ITEMS: u32 = SIDE * SIDE;

/// The workgroups of the first and third passes, one for each [`WORKGROUP_SIZE`] items: the words of the totals.
const GROUPS: u32 = ITEMS.div_ceil(WORKGROUP_SIZE);

/// The square of the disc's radius, 0.75: an item is kept when the square of its distance from the middle is less.
const RADIUS_SQUARED: f32 = 0.5625;

/// The quad's indices, the first word of the arguments.
const QUAD_INDICES: u32 = 6;

/// The frames drawn before the arguments and the list are read back.
const SETTLED: u32 = 3;

/// The culler: it asks for all it runs and draws in one bundle, the frame among it, dispatched and placed there, lists
/// it, and reads the arguments and the list back once a few frames have passed.
#[derive(Bound)]
#[kind(name = "aether.example.culler")]
enum Culler {
    /// Its asks are under way, and nothing runs on `window`.
    Making { window: WindowId },
    /// The dispatches run and the placement draws, counted from `arguments`, the list `visible`: `drawn` frames have
    /// passed since.
    Running { arguments: StorageId, visible: StorageId, drawn: u32 },
    /// It has asked for the arguments and the list.
    Reading,
}

/// The bytes of `values`, as a blob is put.
fn bytes(values: impl IntoIterator<Item = u32>) -> Vec<u8> {
    values.into_iter().flat_map(u32::to_ne_bytes).collect()
}

/// The bytes of `values`, floats, as a blob is put.
fn floats(values: impl IntoIterator<Item = f32>) -> Vec<u8> {
    bytes(values.into_iter().map(f32::to_bits))
}

/// The place of each item: the middles of a grid of [`SIDE`] by [`SIDE`] cells over the canvas, each a whole number of
/// thirty-seconds, so its square and the cull's test of it are exact on the CPU and the GPU alike.
fn places() -> impl Iterator<Item = [f32; 2]> {
    (0..ITEMS).map(|at| {
        let cell = |along: u32| (f32::from(u16::try_from(along).unwrap_or(0)) + 0.5) / 16.0 - 1.0;
        [cell(at % SIDE), cell(at / SIDE)]
    })
}

/// The index of each item inside the disc, in the items' order, as the compaction lists them.
fn expected() -> Vec<u32> {
    (0..).zip(places()).filter(|(_, [x, y])| x * x + y * y < RADIUS_SQUARED).map(|(at, _)| at).collect()
}

/// The words of `bytes`, as storage is read back.
fn words(bytes: &[u8]) -> Vec<u32> {
    bytes.chunks_exact(4).filter_map(|word| word.try_into().ok()).map(u32::from_ne_bytes).collect()
}

/// Where what the culler lists and reads back is in the bundle it asked for.
#[derive(Plain)]
#[kind(name = "aether.example.asked")]
struct Asked {
    arguments: Slot<StorageId>,
    visible: Slot<StorageId>,
    placement: Slot<PlacementId>,
    /// The dispatches of the compaction's passes, in their order.
    dispatches: Vec<Slot<DispatchId>>,
}

/// Which storage a reading is of.
#[derive(Debug, Plain)]
#[kind(name = "aether.example.read")]
enum Read {
    Arguments,
    Visible,
}

#[actor(depends(Renderer))]
impl Culler {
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
        let Self::Running { arguments, visible, drawn } = *self else {
            return Ok(());
        };
        if drawn < SETTLED {
            *self = Self::Running { arguments, visible, drawn: drawn + 1 };
            return Ok(());
        }
        turn.to(path::<Renderer>(()))
            .ask(&ReadStorage::whole(arguments), &Read::Arguments)?
            .ask(&ReadStorage::whole(visible), &Read::Visible)?
            .ask(&TimeFrame, &Nothing)?;
        *self = Self::Reading;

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
        let main = match main_frame(window) {
            Ok(main) => main,
            Err(why) => {
                say(format!("the frame was not built: {why:?}"));
                return Ok(());
            }
        };
        let (bundle, asked) = match culled((window, main), shape, turn) {
            Ok(culled) => culled,
            Err(why) => {
                say(format!("nothing asked: {why}"));
                return Ok(());
            }
        };
        turn.to(path::<Renderer>(())).ask(&bundle, &asked)?;

        Ok(())
    }

    /// All of it made, the placement and the three dispatches are listed.
    #[answer]
    fn bundled(
        &mut self,
        (answered, asked): (Answered<Bundled>, Asked),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Bundled::Made(made)) = answered else {
            say(format!("the cull was not made: {answered:?}"));
            return Ok(());
        };
        let held = (made.storage(asked.arguments), made.storage(asked.visible), made.placement(asked.placement));
        let (Some(arguments), Some(visible), Some(placement)) = held else {
            say(format!("the cull is not where it was asked for: {made:?}"));
            return Ok(());
        };
        let ran = asked.dispatches.iter().filter_map(|dispatch| made.dispatch(*dispatch)).map(Entry::Run);
        let drawn = Entry::Draw { placement, pointer: Pointer::Ignores };
        let entries = [drawn].into_iter().chain(ran).collect();
        turn.to(path::<Renderer>(())).send(&DrawList { entries })?;
        say(format!("placed dispatched items={ITEMS} workgroups={GROUPS}"));
        *self = Self::Running { arguments, visible, drawn: 0 };

        Ok(())
    }

    #[answer]
    fn storage_contents(
        &mut self,
        (answered, read): (Answered<StorageContents>, Read),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(StorageContents::Read { bytes }) = answered else {
            say(format!("{read:?} was not read: {answered:?}"));
            return Ok(());
        };
        let words = words(turn.read(&bytes));
        let expected = expected();
        let said = match read {
            Read::Arguments => {
                let (Some(indices), Some(visible)) = (words.first(), words.get(1)) else {
                    say(format!("the arguments were short: words={}", words.len()));
                    return Ok(());
                };
                let wanted = expected.len();
                let same = usize::try_from(*visible).is_ok_and(|visible| visible == wanted);
                format!("read indices={indices} visible={visible} expected={wanted} of={ITEMS} same={same}")
            }
            Read::Visible => {
                let in_order = words.get(..expected.len()).is_some_and(|kept| kept == expected);
                format!("read listed={} in_order={in_order}", expected.len())
            }
        };
        say(said);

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

/// Storage bound at `binding` as `access` says, of which the program binds at least `bytes`.
const fn stored(binding: u32, bytes: u32, access: Access) -> Binding {
    Binding { group: 0, binding, kind: BindingKind::Storage { bytes, access } }
}

/// The window's main frame: the compaction's three passes, each run after the one before, then the one that draws what
/// they kept, onto the window with depth, as the renderer's own `Main` is.
fn main_frame(window: WindowId) -> Result<CreateFrame, FrameRefused> {
    let mut frame = FrameBuilder::on(Ends::Window(window));
    frame.compute(Tally, ());
    frame.compute(Offsets, ());
    frame.compute(Scatter, ());

    frame.finish(Main, Onto(depth::Write, ()))
}

/// The cull as one bundle, in `main`, the main frame of `window`, whose main pass is of `shape`: the storage it reads
/// and writes, the frame, the dispatch of each of its passes, and the placement of what it keeps, each step naming those
/// before it. It binds the items at 0, the totals at 1, the visible list at 2, the arguments at 3, and the totals again
/// at 4, to read the offsets.
fn culled(
    (window, main): (WindowId, CreateFrame),
    shape: Shape,
    turn: &mut Turn<'_, Culler>,
) -> Result<(CreateBundle, Asked), Refused> {
    let mut bundle = BundleBuilder::new();
    let items = bundle.storage(CreateStorage { bytes: turn.put(floats(places().flatten()))? });
    // A word for each workgroup of the first and third passes.
    let totals = bundle.storage(CreateStorage { bytes: turn.put(bytes((0..GROUPS).map(|_| 0)))? });
    // Room for every item, as many as the cull could keep.
    let visible = bundle.storage(CreateStorage { bytes: turn.put(bytes((0..ITEMS).map(|_| 0)))? });
    // The quad's indices, and a count the second pass writes at every `Render`.
    let arguments = bundle.storage(CreateStorage { bytes: turn.put(bytes([QUAD_INDICES, 0, 0, 0, 0]))? });
    bundle.frame(main);

    let main = BundleFrameRef::Main(window);
    let bound = |bindings: &[(u32, Slot<StorageId>)]| {
        bindings.iter().map(|(binding, storage)| BundleBind::new(0, *binding, *storage)).collect::<Vec<BundleBind>>()
    };
    let each_item = BundleInvocations::PerElement(items.into());

    let tally = vec![stored(0, 8, Access::Read), stored(1, 4, Access::Write)];
    let tally = bundle.compute(cull("tally", tally, turn)?);
    let tally = BundleDispatchTarget::to::<Tally>(main, tally, bound(&[(0, items), (1, totals)]));
    let tally = bundle.dispatch(BundleDispatch::new(tally, each_item, Runs::UntilReleased));

    let offsets = vec![stored(1, 4, Access::Write), stored(3, 20, Access::Write)];
    let offsets = bundle.compute(cull("offsets", offsets, turn)?);
    let offsets = BundleDispatchTarget::to::<Offsets>(main, offsets, bound(&[(1, totals), (3, arguments)]));
    let once = BundleInvocations::Workgroups([1, 1, 1]);
    let offsets = bundle.dispatch(BundleDispatch::new(offsets, once, Runs::UntilReleased));

    let scatter = vec![stored(0, 8, Access::Read), stored(2, 4, Access::Write), stored(4, 4, Access::Read)];
    let scatter = bundle.compute(cull("scatter", scatter, turn)?);
    let bindings = bound(&[(0, items), (2, visible), (4, totals)]);
    let scatter = BundleDispatchTarget::to::<Scatter>(main, scatter, bindings);
    let scatter = bundle.dispatch(BundleDispatch::new(scatter, each_item, Runs::UntilReleased));

    let quad = bundle.fullscreen_quad(turn)?;
    let wgsl = turn.put(Vec::from(DOTS))?;
    // Nothing per instance: the shader reads the item its instance names from storage.
    let dots = CreateProgram::new(wgsl, text!("place"), text!("shade"), FullscreenQuad::layout(), shape);
    let dots = bundle.program(dots.with_bindings(vec![stored(0, 8, Access::Read), stored(1, 4, Access::Read)]));
    let join = BundleJoin::to::<Main>(main, dots, bound(&[(0, items), (1, visible)]));
    let drawn = BundleDrawn::Indirect { storage: arguments.into(), at: 0 };
    let placement = bundle.place(BundlePlace::new(quad, drawn, vec![join]));

    Ok((bundle.build(), Asked { arguments, visible, placement, dispatches: vec![tally, offsets, scatter] }))
}

/// The compute program of the cull's entry point `entry`, binding `bindings`.
fn cull(entry: &'static str, bindings: Vec<Binding>, turn: &mut Turn<'_, Culler>) -> Result<CreateCompute, Refused> {
    let wgsl = turn.put(Vec::from(CULL))?;

    Ok(CreateCompute { wgsl, entry: Str::from_static(entry), bindings, reads: Vec::new() })
}
