//! The page's entry points, and an actor that places a ring of triangles, lists it, the root list's one root, and moves
//! them at each `Tick`.

use crate::said::{Program, say};
use aethereal_actor::{Answered, Beginning, Fault, Level, Refused, Render, Start, Tick, Turn, actor, path};
use aethereal_chassis_browser::Browser;
use aethereal_data::{Bound, Plain, text};
use aethereal_render::Renderer;
use aethereal_render::bundle::{
    BundleBind, BundleBuilder, BundleDrawn, BundleFrameRef, BundleJoin, BundlePlace, Bundled, CreateBundle, Slot,
};
use aethereal_render::draw_list::{DrawList, Entry, Pointer};
use aethereal_render::frame::{Frame, ShapeOf, Shaped};
use aethereal_render::instances::{CreateInstances, InstancesId, WriteInstances};
use aethereal_render::mesh::{Attribute, CreateMesh, VertexFormat, VertexLayout};
use aethereal_render::pass::Main;
use aethereal_render::placement::PlacementId;
use aethereal_render::program::{
    Binding, BindingKind, Blend, Coverage, CreateProgram, Cull, Depth, Fixed, PerInstance,
};
use aethereal_render::shape::Shape;
use aethereal_render::uniforms::{CreateUniforms, UniformsId, WriteUniforms};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_window::{InitialWindows, WindowId, Windows};
use core::f32::consts::TAU;
use wasm_bindgen::JsError;
use wasm_bindgen::prelude::wasm_bindgen;

/// Bootstraps the program on the page with the window root, which opens the page's canvas as the one window,
/// the renderer, which opens WebGPU on it, and the drawer, the root list.
///
/// # Errors
///
/// When the canvas or WebGPU on it will not open, the page will not be listened to, or a root does not begin.
#[wasm_bindgen(wasm_bindgen_futures = aethereal_chassis_browser::wasm_bindgen_futures)]
pub async fn start() -> Result<Program, JsError> {
    let program = Browser::program()
        .with_cycle::<(Tick, Render)>()
        .root::<Windows>()
        .root::<Renderer>()
        .root::<Drawer>()
        .draws::<(Drawer,)>();

    Ok(Program::from(program.run()?.await?))
}

/// The drawer draws on the one window the window root opened.
impl<H: Host> Bootstrap<H> for Drawer {
    const SECTION: &'static str = "drawer";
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

/// An empty context.
#[derive(Plain)]
#[kind(name = "aether.example.nothing")]
struct Nothing;

/// The drawer's config: the window it draws on.
#[derive(Plain)]
#[kind(name = "aether.example.shows")]
struct Shows {
    window: WindowId,
}

/// The most triangles in the ring.
const RING: u8 = 64;

/// A program that places each corner of a triangle, drawn at the uniform scale, at its instance's place, and shades
/// it its instance's colour.
const SHADE: &str = "
@group(0) @binding(0) var<uniform> look: vec4<f32>;

struct Between {
    @builtin(position) at: vec4<f32>,
    @location(0) colour: vec4<f32>,
}

@vertex
fn place(@location(0) corner: vec2<f32>, @location(1) offset: vec2<f32>, @location(2) colour: vec4<f32>) -> Between {
    return Between(vec4(corner * look.x + offset, 0.0, 1.0), colour);
}

@fragment
fn shade(between: Between) -> @location(0) vec4<f32> {
    return between.colour;
}
";

/// The drawer: it asks the shape of its window's main pass, then for all it draws in one bundle, placed there, lists it,
/// and from then writes the ring at each `Tick`.
#[derive(Bound)]
#[kind(name = "aether.example.drawer")]
enum Drawer {
    /// Its asks are under way, and nothing is placed on `window`.
    Making { window: WindowId },
    /// The ring is placed: these are the instances and uniforms it writes.
    Drawing { instances: InstancesId, uniforms: UniformsId },
}

/// Where what the drawer writes and lists is in the bundle it asked for.
#[derive(Plain)]
#[kind(name = "aether.example.asked")]
struct Asked {
    instances: Slot<InstancesId>,
    uniforms: Slot<UniformsId>,
    placement: Slot<PlacementId>,
}

#[actor(depends(Renderer))]
impl Drawer {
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
    fn tick(&mut self, tick: Tick, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Self::Drawing { instances, uniforms } = *self else {
            return Ok(());
        };
        let millis = tick.elapsed_nanos / 1_000_000;
        // Written whole, then cut to the ring's length: a write that ends short of what they held leaves the rest.
        let (length, records) = ring(millis);
        let put = (turn.put(records), turn.put(Vec::new()), turn.put(look(millis)));
        let (Ok(records), Ok(nothing), Ok(bytes)) = put else {
            turn.log(Level::Warn, "a frame was not written: its bytes were not put");
            return Ok(());
        };
        turn.to(path::<Renderer>(()))
            .send(&WriteInstances { instances, first: 0, records })?
            .send(&WriteInstances { instances, first: length, records: nothing })?
            .send(&WriteUniforms { uniforms, first: 0, bytes })?;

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
            say(format!("the ring was not made: {answered:?}"));
            return Ok(());
        };
        let made = (made.placement(asked.placement), made.instances(asked.instances), made.uniforms(asked.uniforms));
        let (Some(placement), Some(instances), Some(uniforms)) = made else {
            say(format!("the ring is not where it was asked for: {made:?}"));
            return Ok(());
        };
        say(format!("placed {placement:?}"));
        let drawn = Entry::Draw { placement, pointer: Pointer::Ignores };
        turn.to(path::<Renderer>(())).send(&DrawList { entries: vec![drawn] })?;
        *self = Self::Drawing { instances, uniforms };

        Ok(())
    }
}

/// The ring as one bundle, drawn into the main pass of `window`, which is of `shape`: a triangle, the program that draws
/// it, the ring's records, its look, and the placement that draws them all, each step naming those before it.
fn drawn(window: WindowId, shape: Shape, turn: &mut Turn<'_, Drawer>) -> Result<(CreateBundle, Asked), Refused> {
    let corners = [0.0_f32, 0.05, -0.04, -0.03, 0.04, -0.03].map(f32::to_bits);
    let position = Attribute { location: 0, format: VertexFormat::Float32x2, offset: 0 };
    let layout = VertexLayout { stride: 8, attributes: vec![position] };
    let mut bundle = BundleBuilder::new();
    let triangle = bundle.mesh(CreateMesh {
        layout: layout.clone(),
        vertices: turn.put(bytes(corners))?,
        indices: turn.put(bytes([0, 1, 2]))?,
    });
    let shade = bundle.program(CreateProgram {
        wgsl: turn.put(Vec::from(SHADE))?,
        vertex: text!("place"),
        fragment: text!("shade"),
        layout,
        instances: PerInstance::Records(record()),
        bindings: vec![Binding { group: 0, binding: 0, kind: BindingKind::Uniform { bytes: 16 } }],
        reads: Vec::new(),
        state: Fixed::uniform(Blend::Opaque, Depth::Off, Cull::None, Coverage::Off),
        shape,
    });
    let records = turn.put(ring(0).1)?;
    let instances = bundle.instances(CreateInstances { layout: record(), capacity: u32::from(RING), records });
    let uniforms = bundle.uniforms(CreateUniforms { bytes: turn.put(look(0))? });
    let bindings = vec![BundleBind::new(0, 0, uniforms)];
    let join = BundleJoin::to::<Main>(BundleFrameRef::Main(window), shade, bindings);
    let placement = bundle.place(BundlePlace::new(triangle, BundleDrawn::Records(instances.into()), vec![join]));

    Ok((bundle.build(), Asked { instances, uniforms, placement }))
}

/// The bytes of `values`, as a blob is put.
fn bytes(values: impl IntoIterator<Item = u32>) -> Vec<u8> {
    values.into_iter().flat_map(u32::to_ne_bytes).collect()
}

/// The ring `millis` into the program: how many triangles it has then, from 32 to 63, one more each tenth of a
/// second, and their records, each a place of two floats and a colour of four bytes, turning about the middle once in
/// twenty seconds.
fn ring(millis: u64) -> (u32, Vec<u8>) {
    let count = 32 + u8::try_from(millis / 100 % 32).unwrap_or(0);
    let turned = f32::from(u16::try_from(millis % 20_000).unwrap_or(0)) / 20_000.0 * TAU;
    let records = (0..count)
        .flat_map(|at| {
            let angle = (f32::from(at) / f32::from(RING)).mul_add(TAU, turned);
            let colour = u32::from_ne_bytes([255, at * 4, 255 - at * 4, 255]);
            bytes([(angle.cos() * 0.6).to_bits(), (angle.sin() * 0.6).to_bits(), colour])
        })
        .collect();

    (u32::from(count), records)
}

/// The uniforms `millis` into the program: the scale the triangles are drawn at, and three floats the program does
/// not read.
fn look(millis: u64) -> Vec<u8> {
    let seconds = f32::from(u16::try_from(millis % 6283).unwrap_or(0)) / 1000.0;
    let scale = 0.3_f32.mul_add(seconds.sin(), 1.0);

    bytes([scale.to_bits(), 0, 0, 0])
}

/// How a record of the ring is laid out: a place, then a colour.
fn record() -> VertexLayout {
    let offset = Attribute { location: 1, format: VertexFormat::Float32x2, offset: 0 };
    let colour = Attribute { location: 2, format: VertexFormat::Unorm8x4, offset: 8 };

    VertexLayout { stride: 12, attributes: vec![offset, colour] }
}
