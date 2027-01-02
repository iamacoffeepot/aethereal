//! The scene of the window examples: a ring of triangles on the first window, turning, following the pointer, and
//! turning the other way while a key is held, which prints what its window hears and times the frames it was handed.
//! With `--scene.views two` the window shows two views of the one ring side by side, the right one drawn with a look of
//! its own, its triangles smaller: each view a frame that follows half the window, and the window's main frame laying
//! them out (ADR-0049). Its turn and its triangles' sizes are tuned while it runs (ADR-0050).

use aethereal_actor::{
    ActorRef, Answered, Beginning, Fault, Level, ProtocolRef, ReadTuning, Refused, Start, Tick, Tunable, Tune, Tuned,
    Tunes, Tuning, Turn, actor, path, tuning,
};
use aethereal_data::{Bound, Plain, Str, text};
use aethereal_render::Renderer;
use aethereal_render::bundle::{
    BundleBind, BundleBuilder, BundleDoes, BundleDrawn, BundleFrame, BundleFrameRef, BundleJoin, BundlePassSpec,
    BundlePlace, Bundled, CreateBundle, Slot,
};
use aethereal_render::draw_list::{DrawList, Entry, Pointer};
use aethereal_render::effect::CreateEffect;
use aethereal_render::frame::{
    Attachment, CreateFrame, DepthUse, Does, Ends, Frame, FrameId, PassSpec, Scale, ShapeOf, Shaped, Target,
};
use aethereal_render::instances::{CreateInstances, InstancesId, WriteInstances};
use aethereal_render::mesh::{Attribute, CreateMesh, VertexFormat, VertexLayout};
use aethereal_render::pass::{Main, Pass};
use aethereal_render::placement::{Filter, PlacementId, Sampling, Wrap};
use aethereal_render::program::{
    Binding, BindingKind, Blend, Coverage, CreateProgram, Cull, Depth, Fixed, PerInstance,
};
use aethereal_render::shape::{ColourFormat, Shape};
use aethereal_render::texture::TextureFormat;
use aethereal_render::uniforms::{CreateUniforms, UniformsId, WriteUniforms};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_window::{self as window, Event, InitialWindow, InitialWindows, KeyEvent, KeySet, Keyed, WindowId};
use core::f32::consts::TAU;

/// The triangles in the ring.
const RING: u8 = 48;

/// A program that places each corner of a triangle, drawn at the uniform scale about the uniform middle, at its
/// instance's place, and shades it its instance's colour.
const SHADE: &str = "
@group(0) @binding(0) var<uniform> look: vec4<f32>;

struct Between {
    @builtin(position) at: vec4<f32>,
    @location(0) colour: vec4<f32>,
}

@vertex
fn place(@location(0) corner: vec2<f32>, @location(1) offset: vec2<f32>, @location(2) colour: vec4<f32>) -> Between {
    return Between(vec4(corner * look.x + offset + look.yz, 0.0, 1.0), colour);
}

@fragment
fn shade(between: Between) -> @location(0) vec4<f32> {
    return between.colour;
}
";

/// An effect that lays two views side by side over the window, the left over its left half and the right over its
/// right, with a thin line between them.
const LAY: &str = "
@group(1) @binding(0) var left: texture_2d<f32>;
@group(1) @binding(1) var right: texture_2d<f32>;
@group(1) @binding(2) var smoothly: sampler;

@fragment
fn lay(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    let at = vec2(fract(uv.x * 2.0), uv.y);
    let near = textureSample(left, smoothly, at);
    let far = textureSample(right, smoothly, at);
    let line = abs(uv.x - 0.5) < 0.001;
    return select(select(far, near, uv.x < 0.5), vec4(1.0), line);
}
";

/// The pass the window's main frame lays the two views out in.
#[derive(Plain)]
#[kind(name = "aether.example.lay")]
pub struct Lay;

impl Pass for Lay {}

/// What the ring is tuned by while it turns (ADR-0050).
#[derive(Plain, Debug, Clone, Copy, PartialEq)]
#[kind(name = "aether.example.ring_tuning")]
#[settings]
pub struct RingTuning {
    /// How long one turn of the ring takes, in milliseconds: from 100 to 600000.
    turn_millis: u64,
    /// The scale the triangles are drawn at in the window's one view, or the left of two: above 0, at most 4.
    near: f32,
    /// The scale the triangles are drawn at in the right of two views, with `--scene.views two`: above 0, at most 4.
    far: f32,
}

impl Default for RingTuning {
    fn default() -> Self {
        Self { turn_millis: 4_000, near: 1.0, far: 0.6 }
    }
}

/// How long the scene runs: its section, `scene`.
#[derive(Plain, Default)]
#[kind(name = "aether.example.show")]
#[settings]
pub struct Show {
    /// How long the scene runs: `forever`, until its window is closed or Escape is pressed, or `for:3`, three
    /// seconds, then the program quits.
    #[flag]
    runs: Runs,
    /// How many views of the ring the window shows: `one`, or `two`, side by side, the right one's triangles smaller.
    #[flag]
    views: Views,
}

/// How many views of the ring the window shows.
#[derive(Plain, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Views {
    /// One, the window's own frame.
    #[default]
    One,
    /// Two side by side, each a frame that follows half the window.
    Two,
}

/// How long the scene runs.
#[derive(Plain, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Runs {
    /// For as long as it is let: until its window is closed or Escape is pressed.
    #[default]
    Forever,
    /// For this many seconds, then the program quits itself.
    For { seconds: u64 },
}

impl Runs {
    /// Whether a run `elapsed_nanos` long is over.
    const fn over(self, elapsed_nanos: u64) -> bool {
        match self {
            Self::Forever => false,
            Self::For { seconds } => elapsed_nanos >= seconds.saturating_mul(1_000_000_000),
        }
    }
}

/// The scene draws on the first window the window root opened, for as long as its settings say.
impl<H: Host> Bootstrap<H> for Scene {
    const SECTION: &'static str = "scene";
    type Settings = Show;
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        show: Show,
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, H, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), Shows { window: windows.first(), runs: show.runs, views: show.views })?;

        Ok(())
    }
}

/// An empty context.
#[derive(Plain)]
#[kind(name = "aether.example.nothing")]
pub struct Nothing;

/// The scene's config: the window it draws on, how long it runs, and how many views of the ring it shows.
#[derive(Bound)]
#[kind(name = "aether.example.shows")]
pub struct Shows {
    window: InitialWindow,
    runs: Runs,
    views: Views,
}

/// The scene: it asks the shape of its window's main pass, then for all it draws in one bundle, placed there, lists it,
/// and from then writes the ring at each `Tick`, about the pointer. It subscribes to its window, declares every key of it in its draw list, as the program's root list names it
/// (ADR-0055), prints what it hears, and keeps the time between each `Tick` and the last.
#[derive(Bound)]
#[kind(name = "aether.example.scene")]
pub struct Scene {
    window: WindowId,
    runs: Runs,
    views: Views,
    ring: Ring,
    /// The window's surface, in its pixels, as it was last heard.
    width: u32,
    height: u32,
    /// The ring's middle, in clip space.
    middle_x: f32,
    middle_y: f32,
    /// Keys held down: the ring turns the other way while any is.
    held: u32,
    /// How far the ring has turned, in milliseconds of turning.
    turned_millis: u64,
    /// What the ring is tuned by.
    tuning: RingTuning,
    /// The nanoseconds between each `Tick` and the last.
    intervals: Vec<u64>,
}

/// What the scene has made of what it draws.
#[derive(Bound)]
enum Ring {
    /// Its asks are under way, and nothing is placed.
    Making,
    /// The ring is placed, and listed: these are the placement, and the instances and uniforms it writes, a look for
    /// each view, the left one's first.
    Drawing { placement: PlacementId, instances: InstancesId, looks: Vec<UniformsId> },
}

/// Where what the scene writes and lists is in the bundle it asked for.
#[derive(Plain)]
#[kind(name = "aether.example.asked")]
pub struct Asked {
    instances: Slot<InstancesId>,
    looks: Vec<Slot<UniformsId>>,
    placement: Slot<PlacementId>,
}

#[actor(depends(Renderer))]
impl Scene {
    fn begin(shows: Shows, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.subscribe::<Start>();
        turn.subscribe::<Tick>();
        turn.to(shows.window.actor()).send(&window::Subscribe)?;
        let scene = Self {
            window: shows.window.id(),
            runs: shows.runs,
            views: shows.views,
            ring: Ring::Making,
            width: 1,
            height: 1,
            middle_x: 0.0,
            middle_y: 0.0,
            held: 0,
            turned_millis: 0,
            tuning: RingTuning::default(),
            intervals: Vec::new(),
        };
        turn.to(path::<Renderer>(())).send(&scene.list())?;

        Ok(scene)
    }

    #[on]
    fn start(&mut self, _: Start, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path::<Renderer>(())).ask(&ShapeOf::pass::<Main>(Frame::Main(self.window)), &Nothing)?;

        Ok(())
    }

    #[on]
    fn tick(&mut self, tick: Tick, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.intervals.push(tick.delta_nanos);
        let ran = self.runs.over(tick.elapsed_nanos);
        if ran {
            self.print_intervals();
            turn.quit();
        }

        let step_millis = tick.delta_nanos / 1_000_000;
        let turn_millis = self.tuning.turn_millis;
        self.turned_millis = if self.held > 0 {
            self.turned_millis.wrapping_add(turn_millis).saturating_sub(step_millis) % turn_millis
        } else {
            self.turned_millis.wrapping_add(step_millis) % turn_millis
        };
        let Ring::Drawing { instances, looks, .. } = &self.ring else {
            return Ok(());
        };
        let Ok(records) = turn.put(ring(self.turned_millis, turn_millis)) else {
            turn.log(Level::Warn, "a frame was not written: its bytes were not put");
            return Ok(());
        };
        turn.to(path::<Renderer>(())).send(&WriteInstances { instances: *instances, first: 0, records })?;
        for (uniforms, scale) in looks.iter().zip([self.tuning.near, self.tuning.far]) {
            let Ok(bytes) = turn.put(self.look(scale)) else {
                turn.log(Level::Warn, "a look was not written: its bytes were not put");
                return Ok(());
            };
            turn.to(path::<Renderer>(())).send(&WriteUniforms { uniforms: *uniforms, first: 0, bytes })?;
        }

        Ok(())
    }

    #[tell]
    fn event(&mut self, event: Event) -> Result<(), Fault> {
        match event {
            Event::PointerMoved { x, y } => {
                // A surface is some thousands of pixels across, which an f32 holds exactly.
                #[allow(clippy::cast_precision_loss)]
                let (width, height) = (self.width.max(1) as f32, self.height.max(1) as f32);
                // Two views each follow the pointer across their own half.
                let (x, width) = match self.views {
                    Views::One => (x, width),
                    Views::Two => (x % (width / 2.0), width / 2.0),
                };
                self.middle_x = (x / width).mul_add(2.0, -1.0);
                self.middle_y = (y / height).mul_add(-2.0, 1.0);
            }
            Event::PointerDown { x, y, button } => println!("pointer_down x={x} y={y} button={button:?}"),
            Event::PointerUp { x, y, button } => println!("pointer_up x={x} y={y} button={button:?}"),
            Event::Wheel { x, y, delta_x, delta_y } => {
                println!("wheel x={x} y={y} delta_x={delta_x} delta_y={delta_y}");
            }
            Event::Resized(surface) => {
                println!("resized width={} height={} scale={}", surface.width, surface.height, surface.scale);
                (self.width, self.height) = (surface.width, surface.height);
            }
            Event::Moded(mode) => println!("moded mode={mode:?}"),
            Event::FocusGained => println!("focus=gained"),
            Event::FocusLost => {
                println!("focus=lost");
                self.held = 0;
            }
            Event::FileDropped { path } => println!("file_dropped={path}"),
            Event::CloseRequested => println!("close=requested"),
            Event::Closed => println!("closed"),
            // Keys and text come through the scene's list, never raw (ADR-0055).
            Event::KeyDown { .. } | Event::KeyUp { .. } | Event::Text { .. } | Event::Composing { .. } => {}
        }

        Ok(())
    }

    /// Each key and text its list hears is printed; a key held turns the ring the other way, and Escape quits.
    #[tell]
    fn keyed(&mut self, keyed: Keyed, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match keyed.event {
            KeyEvent::KeyDown { code, key, repeat } => {
                println!("key_down code={code} key={key:?} repeat={repeat}");
                if !repeat {
                    self.held += 1;
                }
                if code == "Escape" {
                    turn.quit();
                }
            }
            KeyEvent::KeyUp { code, key } => {
                println!("key_up code={code} key={key:?}");
                self.held = self.held.saturating_sub(1);
            }
            KeyEvent::Text { text } => println!("text text={text:?}"),
            KeyEvent::Composing { text, caret } => println!("composing text={text:?} caret={caret}"),
        }

        Ok(())
    }

    #[request]
    fn read_tuning(&mut self, _: ReadTuning, turn: &mut Turn<'_, Self>) -> Result<Tuning, Fault> {
        tuning::read(self, turn)
    }

    #[request]
    fn tune(&mut self, tune: Tune, turn: &mut Turn<'_, Self>) -> Result<Tuned, Fault> {
        tuning::tune(self, &tune, turn)
    }

    #[answer]
    fn shaped(&mut self, (answered, _): (Answered<Shaped>, Nothing), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Answered::Yes(Shaped::Shape(shape)) = answered else {
            turn.log(Level::Error, format_args!("the window's main pass has no shape: {answered:?}"));
            return Ok(());
        };
        let Some(colour) = shape.colour() else {
            turn.log(Level::Error, "the window's main pass has no colour target");
            return Ok(());
        };
        let (bundle, asked) = match self.drawn((shape, colour), turn) {
            Ok(drawn) => drawn,
            Err(why) => {
                turn.log(Level::Error, format_args!("the ring was not asked for: {why}"));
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
            turn.log(Level::Error, format_args!("the ring was not made: {answered:?}"));
            return Ok(());
        };
        let looks = asked.looks.iter().filter_map(|look| made.uniforms(*look)).collect();
        let held = (made.placement(asked.placement), made.instances(asked.instances));
        let (Some(placement), Some(instances)) = held else {
            turn.log(Level::Error, format_args!("the ring is not where it was asked for: {made:?}"));
            return Ok(());
        };
        self.ring = Ring::Drawing { placement, instances, looks };
        turn.to(path::<Renderer>(())).send(&self.list())?;

        Ok(())
    }
}

/// The bytes of `values`, as a blob is put.
fn bytes(values: impl IntoIterator<Item = u32>) -> Vec<u8> {
    values.into_iter().flat_map(u32::to_ne_bytes).collect()
}

/// The ring turned `turned_millis` of a turn `turn_millis` long: each triangle's record, a place of two floats and a
/// colour of four bytes, about the middle.
fn ring(turned_millis: u64, turn_millis: u64) -> Vec<u8> {
    // A turn is at most ten minutes of milliseconds, which an f64 holds exactly, and a fraction of a turn an f32 holds
    // closely enough to draw.
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    let turned = ((turned_millis % turn_millis) as f64 / turn_millis as f64) as f32 * TAU;
    (0..RING)
        .flat_map(|at| {
            let angle = (f32::from(at) / f32::from(RING)).mul_add(TAU, turned);
            let colour = u32::from_ne_bytes([255, at * 5, 255 - at * 5, 255]);
            bytes([(angle.cos() * 0.4).to_bits(), (angle.sin() * 0.4).to_bits(), colour])
        })
        .collect()
}

impl Scene {
    /// The uniforms: the scale the triangles are drawn at, `scale`, the ring's middle, and a float the program does
    /// not read.
    fn look(&self, scale: f32) -> Vec<u8> {
        bytes([scale.to_bits(), self.middle_x.to_bits(), self.middle_y.to_bits(), 0])
    }

    /// Prints the time between the frames it was handed, in milliseconds.
    fn print_intervals(&self) {
        // The first `Tick`'s delta runs from `Start`, not from a frame before it.
        let mut sorted = self.intervals.get(1..).unwrap_or_default().to_vec();
        sorted.sort_unstable();
        let count = sorted.len();
        let at = |percent: usize| sorted.get((count * percent / 100).min(count.saturating_sub(1))).copied();
        let millis = |nanos: u64| {
            // Nanoseconds of a few seconds, which an f64 holds exactly.
            #[allow(clippy::cast_precision_loss)]
            let millis = nanos as f64 / 1e6;
            millis
        };
        let sum: u64 = sorted.iter().sum();
        let mean = u64::try_from(count).map_or(0, |count| sum.checked_div(count).unwrap_or(0));
        let (median, tail, longest) = (at(50).unwrap_or(0), at(99).unwrap_or(0), sorted.last().copied().unwrap_or(0));
        println!(
            "frames={count} mean_millis={:.3} p50_millis={:.3} p99_millis={:.3} max_millis={:.3}",
            millis(mean),
            millis(median),
            millis(tail),
            millis(longest)
        );
    }
}

/// The format of a view's texture.
const VIEWED: TextureFormat = TextureFormat::Rgba8;

/// A view of the ring: a frame that follows half the window, drawing the ring onto its texture in its one pass,
/// `Main`, from black.
fn view(window: WindowId) -> CreateFrame {
    let ring = Does::Draw { into: vec![Attachment::clear(Target::End)], depth: DepthUse::Off, reads: Vec::new() };

    CreateFrame {
        ends: Ends::Follows { window, width: Scale::Half, height: Scale::Full, format: VIEWED },
        targets: Vec::new(),
        passes: vec![PassSpec::of::<Main>(ring)],
    }
}

/// How a record of the ring is laid out: a place, then a colour.
fn record() -> VertexLayout {
    let offset = Attribute { location: 1, format: VertexFormat::Float32x2, offset: 0 };
    let colour = Attribute { location: 2, format: VertexFormat::Unorm8x4, offset: 8 };

    VertexLayout { stride: 12, attributes: vec![offset, colour] }
}

impl Scene {
    /// The ring as one bundle, drawn into its window's main pass, which is of `shape` and ends on `colour`, or into two
    /// views laid out there: a triangle, the program that draws it, the ring's records, a look for each view, and the
    /// placement that draws them all, each step naming those before it.
    fn drawn(
        &self,
        (shape, colour): (Shape, ColourFormat),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(CreateBundle, Asked), Refused> {
        let mut bundle = BundleBuilder::new();
        let (near, far) = (self.tuning.near, self.tuning.far);
        let (shape, onto) = match self.views {
            Views::One => (shape, vec![(BundleFrameRef::Main(self.window), near)]),
            Views::Two => {
                let (left, right) = self.laid_out(colour, &mut bundle, turn)?;
                let onto = vec![(left.as_texture_frame(), near), (right.as_texture_frame(), far)];
                (Shape::flat(VIEWED.colour()), onto)
            }
        };

        let corners = [0.0_f32, 0.05, -0.04, -0.03, 0.04, -0.03].map(f32::to_bits);
        let position = Attribute { location: 0, format: VertexFormat::Float32x2, offset: 0 };
        let layout = VertexLayout { stride: 8, attributes: vec![position] };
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
        let records = turn.put(ring(0, self.tuning.turn_millis))?;
        let instances = bundle.instances(CreateInstances { layout: record(), capacity: u32::from(RING), records });

        let (mut looks, mut joins) = (Vec::new(), Vec::new());
        for (frame, scale) in onto {
            let look = bundle.uniforms(CreateUniforms { bytes: turn.put(self.look(scale))? });
            joins.push(BundleJoin::to::<Main>(frame, shade, vec![BundleBind::new(0, 0, look)]));
            looks.push(look);
        }
        let placement = bundle.place(BundlePlace::new(triangle, BundleDrawn::Records(instances.into()), joins));

        Ok((bundle.build(), Asked { instances, looks, placement }))
    }

    /// Adds the left and the right view to `bundle`, and the window's main frame, which lays both out onto `colour`.
    fn laid_out(
        &self,
        colour: ColourFormat,
        bundle: &mut BundleBuilder,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(Slot<FrameId>, Slot<FrameId>), Refused> {
        let (left, right) = (bundle.frame(view(self.window)), bundle.frame(view(self.window)));
        let wgsl = turn.put(Vec::from(LAY))?;
        let lay = bundle.effect(
            CreateEffect::new(wgsl, text!("lay"), Shape::flat(colour))
                .with_binding(1, 0, BindingKind::Texture)
                .with_binding(1, 1, BindingKind::Texture)
                .with_binding(1, 2, BindingKind::Sampler),
        );
        let lay = BundleDoes::Effect {
            program: lay.into(),
            reads: Vec::new(),
            into: Target::End,
            bindings: vec![
                BundleBind::new(1, 0, left),
                BundleBind::new(1, 1, right),
                BundleBind::new(1, 2, Sampling { filter: Filter::Linear, wrap: Wrap::Clamp }),
            ],
        };
        let passes = vec![BundlePassSpec::of::<Lay>(lay)];
        bundle.frame(BundleFrame::new(Ends::Window(self.window), Vec::new(), passes));

        Ok((left, right))
    }

    /// Its draw list: the ring, once it is placed, in every frame it joins, then every key of its window, heard and let
    /// through.
    fn list(&self) -> DrawList {
        let hears = Entry::Keys { frame: Frame::Main(self.window), keys: KeySet::All, blocks: false };
        let entries = match self.ring {
            Ring::Making => vec![hears],
            Ring::Drawing { placement, .. } => vec![Entry::Draw { placement, pointer: Pointer::Ignores }, hears],
        };

        DrawList { entries }
    }
}

/// The ring is tuned by its turn and its triangles' sizes, each held to what it can draw.
impl Tunable for Scene {
    type Tuning = RingTuning;

    fn tuning(&self) -> RingTuning {
        self.tuning
    }

    fn tune(&mut self, tuning: RingTuning) -> Result<(), Str> {
        let turns = (100..=600_000).contains(&tuning.turn_millis);
        let sized = |scale: f32| scale > 0.0 && scale <= 4.0;
        let fits = sized(tuning.near) && sized(tuning.far);
        match (turns, fits) {
            (false, _) => Err(text!("`turn_millis` is from 100 to 600000")),
            (_, false) => Err(text!("`near` and `far` are above 0 and at most 4")),
            (true, true) => {
                self.tuning = tuning;
                Ok(())
            }
        }
    }

    fn tunes(me: ActorRef<Self>) -> ProtocolRef<Tunes> {
        me.protocol()
    }
}
