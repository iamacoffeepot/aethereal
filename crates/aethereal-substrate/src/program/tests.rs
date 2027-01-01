//! A program bootstrapped on a host of the tests' own: its settings, each root's needs, its ends, and its refusals.

use super::*;
use crate::harness::{Steps, desk};
use crate::{Bootstrap, root_id};
use aethereal_actor::{Actor, Beginning, Fault, Given, Handle, Publisher, Root, Seated, actor};
use aethereal_data::config::{ConfigError, ConfigFault};
use aethereal_data::{ActorId, ActorPath, Bound, JsonFault, Kind, KindName, PathSegment, Plain};
use core::error::Error;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};

/// What a bench keeps of what its roots served it, which a test that lends it to a bootstrap of its own reads once the
/// bootstrap has come to its end, whether it built or failed.
#[derive(Default)]
struct Served {
    lights: Vec<Lit>,
    began: Vec<Began>,
    drawing: Vec<Drawing>,
}

/// A bench's hosting: what it was served, lent for the bootstrap.
type Hosted<'host> = &'host mut Served;

/// A root that began, by its name, with the values its config carried, given the host as an end once it has.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Began {
    root: KindName,
    values: Vec<u32>,
}

/// The root `T` began with `values`.
fn began<T: Kind>(values: &[u32]) -> Began {
    Began { root: T::NAME, values: values.to_vec() }
}

desk!(
    /// A desk that keeps the ends its roots serve it, and reads its own section.
    struct Bench(Served, BenchRunning);
);

/// The bench's own section.
#[derive(Plain, Debug, Clone, Default)]
#[kind(name = "test.bench.running")]
#[settings]
struct BenchRunning {
    pace: u32,
}

/// A light, which the lamp provides, and gives the host as its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Lit(u32);

impl Lit {
    /// Whether it gives no light, which a keeper does not begin from.
    const fn is_dark(self) -> bool {
        self.0 == 0
    }
}

impl Serves<Lit> for Bench {
    fn serve(hosting: &mut Hosted<'_>, end: Lit) {
        hosting.lights.push(end);
    }
}

impl Serves<Began> for Bench {
    fn serve(hosting: &mut Hosted<'_>, end: Began) {
        hosting.began.push(end);
    }
}

impl Serves<Drawing> for Bench {
    fn serve(hosting: &mut Hosted<'_>, end: Drawing) {
        hosting.drawing.push(end);
    }
}

/// A count, which the counter provides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Counted(u32);

/// A root's config: what it keeps as it begins, and whether it faults instead.
#[derive(Plain)]
#[kind(name = "test.program.line")]
struct Line {
    values: Vec<u32>,
    faults: bool,
}

/// Begins the root `A` from `line`, and gives the host its name and values once it has.
fn begin<H, A>(cx: &mut Bootstrapping<'_, H, A>, line: Line) -> Result<(), Unbuilt>
where
    H: Host + Serves<Began>,
    A: Root<Key = ()> + Actor<Config = Line> + Kind,
{
    let values = line.values.clone();
    cx.begin(&(), line)?;
    cx.serve(Began { root: A::NAME, values });

    Ok(())
}

/// The lamp's settings.
#[derive(Plain, Debug, Default)]
#[kind(name = "test.program.lamp_settings")]
#[settings]
struct LampSettings {
    seconds: u32,
}

/// The scene's settings, and its config.
#[derive(Plain, Debug, Default)]
#[kind(name = "test.program.scene_settings")]
#[settings]
struct SceneSettings {
    seconds: u32,
}

/// A root that keeps its config's values as it begins, or faults.
macro_rules! root {
    ($name:ident, $named:literal) => {
        #[derive(Plain)]
        #[kind(name = $named)]
        struct $name {
            values: Vec<u32>,
        }

        #[actor]
        impl $name {
            fn begin(line: Line) -> Result<Self, Fault> {
                if line.faults {
                    return Err(Fault::new(&line)?);
                }

                Ok(Self { values: line.values })
            }
        }
    };
}

root!(Lamp, "test.program.lamp");
root!(Counter, "test.program.counter");
root!(Keeper, "test.program.keeper");
root!(Dimmer, "test.program.dimmer");
root!(Waiter, "test.program.waiter");

/// A root whose config is its settings, read from `scene`.
#[derive(Plain, Bootstrap)]
#[kind(name = "test.program.scene")]
struct Scene {
    seconds: u32,
}

#[actor]
impl Scene {
    fn begin(settings: SceneSettings) -> Result<Self, Fault> {
        Ok(Self { seconds: settings.seconds })
    }
}

impl<H: Host + Serves<Lit> + Serves<Began>> Bootstrap<H> for Lamp {
    const SECTION: &'static str = "lamp";
    type Settings = LampSettings;
    type Needs = ();
    type Provides = (Lit,);

    async fn bootstrap(settings: LampSettings, (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(Lit,), Unbuilt> {
        let lit = Lit(settings.seconds);
        begin(cx, Line { values: vec![lit.0], faults: false })?;
        cx.serve(lit);

        Ok((lit,))
    }
}

impl<H: Host + Serves<Began>> Bootstrap<H> for Counter {
    const SECTION: &'static str = "counter";
    type Settings = ();
    type Needs = ();
    type Provides = (Counted,);

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(Counted,), Unbuilt> {
        begin(cx, Line { values: Vec::new(), faults: false })?;

        Ok((Counted(2),))
    }
}

impl<H: Host + Serves<Began>> Bootstrap<H> for Keeper {
    // It names the lamp's section, but reads none, so the name is not repeated.
    const SECTION: &'static str = "lamp";
    type Settings = ();
    type Needs = (Counted, Lit);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (counted, lit): (Counted, Lit),
        cx: &mut Bootstrapping<'_, H, Self>,
    ) -> Result<(), Unbuilt> {
        let faults = lit.is_dark();
        begin(cx, Line { values: vec![counted.0, lit.0], faults })
    }
}

impl<H: Host + Serves<Began>> Bootstrap<H> for Dimmer {
    const SECTION: &'static str = "lamp";
    type Settings = SceneSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(_: SceneSettings, (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        begin(cx, Line { values: Vec::new(), faults: false })
    }
}

/// What a bootstrap that awaits the host's setup waits on: pending as it is first polled, as a GPU opening is, and
/// ready after.
struct Opening {
    polled: bool,
}

impl Future for Opening {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.polled {
            return Poll::Ready(());
        }
        self.polled = true;
        cx.waker().wake_by_ref();

        Poll::Pending
    }
}

impl<H: Host + Serves<Began>> Bootstrap<H> for Waiter {
    const SECTION: &'static str = "waiter";
    type Settings = ();
    type Needs = (Lit,);
    type Provides = ();

    async fn bootstrap((): (), (lit,): (Lit,), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        Opening { polled: false }.await;
        begin(cx, Line { values: vec![lit.0], faults: false })
    }
}

/// What a publishing root is made from: the program's one publisher.
#[derive(Bound)]
#[kind(name = "test.program.publishes")]
struct Publishes {
    publisher: Given<Publisher>,
}

/// A root that asks for the program's one publisher as it bootstraps and takes it from its config as it begins, as the
/// root that holds a program's code does (ADR-0054).
macro_rules! publishing {
    ($name:ident, $named:literal) => {
        #[derive(Bound)]
        #[kind(name = $named)]
        struct $name {
            publisher: Handle<Publisher>,
        }

        #[actor]
        impl $name {
            fn begin(config: Publishes, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
                Ok(Self { publisher: turn.take(config.publisher)? })
            }
        }

        impl<H: Host + Serves<Began>> Bootstrap<H> for $name {
            const SECTION: &'static str = $named;
            type Settings = ();
            type Needs = ();
            type Provides = ();

            async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
                let publisher = cx.publisher()?;
                cx.begin(&(), Publishes { publisher })?;
                cx.serve(Began { root: Self::NAME, values: Vec::new() });

                Ok(())
            }
        }
    };
}

publishing!(Shelf, "test.program.shelf");
publishing!(Press, "test.program.press");

/// What the canvas draws: the mail a root sends it to be drawn, as a draw list is the renderer's.
#[derive(Plain)]
#[kind(name = "test.program.stroke")]
struct Stroke;

/// The root list the canvas was handed as it bootstrapped, as the renderer's config carries it (ADR-0055).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Drawing(Vec<ActorId>);

/// A root that draws what it is sent, and reads the program's root list as it bootstraps, as the renderer does: each
/// root of it must send it a stroke.
#[derive(Plain)]
#[kind(name = "test.program.canvas")]
struct Canvas;

/// A root that sends the canvas a stroke from a handler.
#[derive(Plain)]
#[kind(name = "test.program.painter")]
struct Painter;

/// A root that strokes the canvas.
#[derive(Plain)]
#[kind(name = "test.program.sketcher")]
struct Sketcher;

/// A root that strokes the canvas, which it depends on.
macro_rules! drawing {
    ($name:ident) => {
        #[actor(depends(Canvas))]
        impl $name {
            fn begin(_: Line) -> Result<Self, Fault> {
                Ok(Self)
            }

            #[tell]
            fn stroke(&mut self, _: Stroke) -> Result<(), Fault> {
                Ok(())
            }
        }

        impl<H: Host + Serves<Began>> Bootstrap<H> for $name {
            const SECTION: &'static str = stringify!($name);
            type Settings = ();
            type Needs = ();
            type Provides = ();

            async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
                begin(cx, Line { values: Vec::new(), faults: false })
            }
        }
    };
}

drawing!(Painter);
drawing!(Sketcher);

#[actor]
impl Canvas {
    fn begin(_: Line) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    fn stroke(&mut self, _: Stroke) -> Result<(), Fault> {
        Ok(())
    }
}

/// The canvas reads the program's root list, each root of which must stroke it, and gives the host what it read.
impl<H: Host + Serves<Began> + Serves<Drawing>> Bootstrap<H> for Canvas {
    const SECTION: &'static str = "canvas";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        let roots = cx.root_list();
        cx.serve(Drawing(roots));

        begin(cx, Line { values: Vec::new(), faults: false })
    }
}

/// The roots of the program the tests run, the last listed first.
type Roots = (Scene, (Keeper, (Counter, (Lamp, ()))));

/// The program of the lamp, the counter, the keeper, which needs both, and the scene.
fn program() -> Program<Bench, Roots> {
    Bench::program().root::<Lamp>().root::<Counter>().root::<Keeper>().root::<Scene>()
}

/// A layer of the program `program`, setting each `--set` text.
fn layer<R>(program: &Program<Bench, R>, sets: &[&str]) -> Result<Overlay, Box<dyn Error>> {
    let parts = program.parts()?;
    let mut overlay = Overlay::new("file");
    for text in sets {
        overlay.set(&parts, text)?;
    }

    Ok(overlay)
}

/// The state of the root `T` of `engine`, a singleton.
fn root<T: Actor + Kind>(engine: &Engine) -> Option<&T> {
    let id = crate::path_id(&ActorPath::from_root(&PathSegment::new(T::NAME, &())));

    engine.state(Seated { id, seat: engine.table().seat(id)? })
}

type Outcome = Result<(), Box<dyn Error>>;

#[test]
fn each_root_bootstraps_in_order_from_its_settings_and_what_earlier_roots_provide() -> Outcome {
    // Catches a layer that does not reach a root's section, a need handed another root's value or a value of the
    // wrong type, roots bootstrapped out of their order, and an end that does not reach the host.
    let program = program();
    let code = layer(&program, &["lamp.seconds=7", "scene.seconds=3"])?;

    let mut bench = program.layer(code).build()?;

    let expected = [began::<Lamp>(&[7]), began::<Counter>(&[]), began::<Keeper>(&[2, 7])];
    assert_eq!(bench.kept().began, expected);
    assert_eq!(root::<Lamp>(bench.engine()).map(|lamp| lamp.values.as_slice()), Some(&[7][..]));
    assert_eq!(root::<Keeper>(bench.engine()).map(|keeper| keeper.values.as_slice()), Some(&[2, 7][..]));
    assert_eq!(root::<Scene>(bench.engine()).map(|scene| scene.seconds), Some(3));
    assert_eq!(bench.kept().lights, [Lit(7)]);
    let scene = ActorPath::from_root(&PathSegment::new(Scene::NAME, &()));
    assert!(bench.engine().table().resolve(&scene).is_some());
    Ok(())
}

#[test]
fn a_repeated_section_is_refused_naming_both_roots_before_any_begins() -> Outcome {
    // Catches two roots handed one section, a root that reads no section counted as reading its name, and a refusal
    // found only once roots have begun.
    let program = Bench::program().root::<Lamp>().root::<Counter>().root::<Keeper>().root::<Dimmer>();

    // Refused as it settles, before there is an engine for a root to begin on.
    let refused = program.settle();

    let Err(ProgramError::Repeated { name, readers }) = refused else {
        return Err("two sections named lamp are refused".into());
    };
    assert_eq!(name, "lamp");
    assert_eq!(readers, [Reader::Root(Lamp::NAME), Reader::Root(Dimmer::NAME)]);
    Ok(())
}

#[test]
fn a_setting_that_does_not_exist_stops_the_program_before_any_root_begins() -> Outcome {
    // Catches a bad setting found only as the root that reads it is stood up, after the roots before it began.
    let program = program();
    let code = layer(&program, &["scene.bogus=1"])?;

    // Refused as it settles, before there is an engine for a root to begin on.
    let refused = program.layer(code).settle();

    let Err(ProgramError::Configuration(error)) = refused else {
        return Err("an unknown setting is refused".into());
    };
    let unknown = ConfigFault::Json(JsonFault::UnknownField);
    assert!(matches!(error, ConfigError::Layer { fault, .. } if fault == unknown));
    Ok(())
}

#[test]
fn a_failed_bootstrap_names_its_root() -> Outcome {
    // Catches a failure blamed on another root, or one that lets the roots after it bootstrap.
    // The waiter comes after the keeper, and serves what it began as the derived scene cannot.
    let mut hosted = Served::default();

    let refused = pollster::block_on(program().root::<Waiter>().settle()?.bootstrap(&mut hosted));

    let Err(ProgramError::Root { root, why: Unbuilt::Refused(_) }) = refused else {
        return Err("the keeper is refused as it begins".into());
    };
    assert_eq!(root, Keeper::NAME);
    assert_eq!(hosted.began, [began::<Lamp>(&[0]), began::<Counter>(&[])]);
    Ok(())
}

#[test]
fn the_host_reads_its_own_sections() -> Outcome {
    // Catches a host section left out of the composite, or read from another section's name.
    let program = Bench::program().root::<Scene>();
    let code = layer(&program, &["running.pace=5", "engine.hops=2"])?;

    let bench = program.layer(code).build()?;

    assert_eq!((bench.running().pace, bench.settings().hops), (5, 2));
    Ok(())
}

#[test]
fn a_host_that_waits_bootstraps_each_root_after_the_one_it_awaits() -> Outcome {
    // Catches roots after a waiting one bootstrapped before it is done, or an end given before the wait lost after it.
    // The counter comes after the waiter, and serves what it began as the derived scene cannot. Each root is served
    // what it began as its bootstrap is done, so a root bootstrapped before the waiter was done is served before it.
    let settled = Bench::program().root::<Lamp>().root::<Waiter>().root::<Counter>().root::<Scene>().settle()?;
    let mut hosted = Served::default();
    let mut booting = Box::pin(settled.bootstrap(&mut hosted));
    let mut cx = Context::from_waker(Waker::noop());

    let first = booting.as_mut().poll(&mut cx);
    assert!(first.is_pending());
    let Poll::Ready(made) = booting.as_mut().poll(&mut cx) else {
        return Err("the bootstrap is done once what it awaited is".into());
    };

    let (engine, served) = made?;
    assert_eq!(served.began, [began::<Lamp>(&[0]), began::<Waiter>(&[0]), began::<Counter>(&[])]);
    assert_eq!(root::<Scene>(&engine).map(|scene| scene.seconds), Some(0));
    assert_eq!(served.lights, [Lit(0)]);
    let scene = ActorPath::from_root(&PathSegment::new(Scene::NAME, &()));
    assert!(engine.table().resolve(&scene).is_some());
    Ok(())
}

#[test]
fn the_programs_defaults_reach_their_sections_beneath_every_layer() -> Outcome {
    // Catches the program's defaults for a root or the host put in another section than the one the root or the host
    // names, left out in favour of the kind's `Default`, or put above a layer rather than beneath it.
    let program = Bench::program()
        .with_engine(EngineSettings { hops: 2, ..Default::default() })
        .with_running(BenchRunning { pace: 5 })
        .root_with::<Lamp>(LampSettings { seconds: 7 })
        .root::<Counter>()
        .root::<Keeper>()
        .root_with::<Scene>(SceneSettings { seconds: 3 });
    let file = layer(&program, &["scene.seconds=4", "engine.hops=1"])?;

    let mut bench = program.layer(file).build()?;

    let expected = [began::<Lamp>(&[7]), began::<Counter>(&[]), began::<Keeper>(&[2, 7])];
    assert_eq!(bench.kept().began, expected);
    assert_eq!(root::<Scene>(bench.engine()).map(|scene| scene.seconds), Some(4));
    assert_eq!((bench.running().pace, bench.settings().hops), (5, 1));
    Ok(())
}

#[test]
fn a_second_root_that_asks_for_the_publisher_fails_the_bootstrap() -> Outcome {
    // Catches a program that hands out a second publisher, so two roots could each say which blob a kind is, and a
    // first one handed to no root's config, which its root could then not take.
    let mut hosted = Served::default();

    let refused = pollster::block_on(Bench::program().root::<Shelf>().root::<Press>().settle()?.bootstrap(&mut hosted));

    let Err(ProgramError::Root { root, why: Unbuilt::SecondPublisher }) = refused else {
        return Err("the press is refused the publisher the shelf was handed".into());
    };
    assert_eq!(root, Press::NAME);
    assert_eq!(hosted.began, [began::<Shelf>(&[])]);
    Ok(())
}

#[test]
fn the_renderer_is_handed_the_root_list_in_draw_order() -> Outcome {
    // Catches the root list read in the order the roots are listed, the order they are made in, rather than the order
    // it names them (ADR-0055).
    let roots = || Bench::program().root::<Canvas>().root::<Painter>().root::<Sketcher>().root::<Lamp>();
    let id = |name| root_id(&PathSegment::new(name, &()));

    let bench = roots().draws::<(Sketcher, Painter)>().build()?;
    assert_eq!(bench.kept().drawing, [Drawing(vec![id(Sketcher::NAME), id(Painter::NAME)])]);
    Ok(())
}

/// A root with no settings, needs, or provisions that records itself on [`Bench`] as it begins.
macro_rules! plain_root {
    ($name:ident, $named:literal) => {
        root!($name, $named);

        impl<H: Host + Serves<Began>> Bootstrap<H> for $name {
            const SECTION: &'static str = "plain";
            type Settings = ();
            type Needs = ();
            type Provides = ();

            async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
                begin(cx, Line { values: Vec::new(), faults: false })
            }
        }
    };
}

plain_root!(Step01, "test.program.step_01");
plain_root!(Step02, "test.program.step_02");
plain_root!(Step03, "test.program.step_03");
plain_root!(Step04, "test.program.step_04");
plain_root!(Step05, "test.program.step_05");
plain_root!(Step06, "test.program.step_06");
plain_root!(Step07, "test.program.step_07");
plain_root!(Step08, "test.program.step_08");
plain_root!(Step09, "test.program.step_09");
plain_root!(Step10, "test.program.step_10");
plain_root!(Step11, "test.program.step_11");
plain_root!(Step12, "test.program.step_12");
plain_root!(Step13, "test.program.step_13");
plain_root!(Step14, "test.program.step_14");
plain_root!(Step15, "test.program.step_15");
plain_root!(Step16, "test.program.step_16");

type OneStepRoot = (Step01, ());
type SixteenStepRoots = (
    Step16,
    (
        Step15,
        (
            Step14,
            (
                Step13,
                (
                    Step12,
                    (
                        Step11,
                        (
                            Step10,
                            (
                                Step09,
                                (Step08, (Step07, (Step06, (Step05, (Step04, (Step03, (Step02, (Step01, ())))))))),
                            ),
                        ),
                    ),
                ),
            ),
        ),
    ),
);

fn bootstrap_future_size<R: Bootstraps<Bench, I>, I: 'static>() -> Result<usize, ProgramError> {
    let mut hosted = Served::default();
    let configuration = Bench::program().configuration()?;
    let stage = Stage::new(EngineSettings::default().setup().ready(), &mut hosted, configuration, Vec::new());
    let future = R::bootstrap(stage);
    Ok(size_of_val(&future))
}

#[test]
fn bootstrapping_many_roots_keeps_a_constant_sized_future_and_order() -> Outcome {
    // Catches `Bootstraps::bootstrap` nesting one future per root on the stack (`O(N^2)` stack growth in unoptimized
    // builds that overflows the 2 MiB test thread stack on programs with ~20 roots), and checks that flat step
    // dispatch preserves exact registration order and provisions across many roots.
    assert_eq!(
        bootstrap_future_size::<OneStepRoot, _>()?,
        bootstrap_future_size::<SixteenStepRoots, _>()?,
        "bootstrap future size must stay constant as roots are added"
    );

    let bench = Bench::program()
        .root_with::<Lamp>(LampSettings { seconds: 5 })
        .root::<Step01>()
        .root::<Step02>()
        .root::<Step03>()
        .root::<Step04>()
        .root::<Step05>()
        .root::<Step06>()
        .root::<Step07>()
        .root::<Step08>()
        .root::<Counter>()
        .root::<Step09>()
        .root::<Step10>()
        .root::<Step11>()
        .root::<Step12>()
        .root::<Step13>()
        .root::<Step14>()
        .root::<Step15>()
        .root::<Step16>()
        .root::<Keeper>()
        .build()?;

    let expected = [
        began::<Lamp>(&[5]),
        began::<Step01>(&[]),
        began::<Step02>(&[]),
        began::<Step03>(&[]),
        began::<Step04>(&[]),
        began::<Step05>(&[]),
        began::<Step06>(&[]),
        began::<Step07>(&[]),
        began::<Step08>(&[]),
        began::<Counter>(&[]),
        began::<Step09>(&[]),
        began::<Step10>(&[]),
        began::<Step11>(&[]),
        began::<Step12>(&[]),
        began::<Step13>(&[]),
        began::<Step14>(&[]),
        began::<Step15>(&[]),
        began::<Step16>(&[]),
        began::<Keeper>(&[2, 5]),
    ];
    assert_eq!(bench.kept().began, expected);
    Ok(())
}

#[test]
fn flat_provisions_bag_skips_unit_roots_and_preserves_shadowing_order() -> Outcome {
    let mut hosted = Served::default();
    let configuration = Bench::program().configuration()?;
    let stage: Stage<'_, Bench> =
        Stage::new(EngineSettings::default().setup().ready(), &mut hosted, configuration, Vec::new());
    let mut steps = Vec::new();
    // The host is named rather than inferred: with it unknown as the call is resolved, the time the compiler takes to
    // check this one call grows exponentially with the number of roots.
    <SixteenStepRoots as Bootstraps<Bench, _>>::collect_steps(&mut steps);
    let (_, provisions) = pollster::block_on(listed::run_steps(steps, stage))?;
    assert_eq!(
        provisions.len(),
        0,
        "roots whose `Provides` is `()` must store zero entries in the runtime provisions bag"
    );

    let mut bag = provided::Provisions::default();
    <(&str, u32) as Provision<()>>::store_into(("first", 1), &mut bag);
    <(&str,) as Provision<(&str, (u32, ()))>>::store_into(("later",), &mut bag);
    assert_eq!(bag.len(), 3);
    assert_eq!((bag.get::<&str>(), bag.get::<u32>()), ("later", 1), "later roots shadow earlier ones of the same type");

    let mut tuple_bag = provided::Provisions::default();
    <(u32, u32) as Provision<()>>::store_into((10, 20), &mut tuple_bag);
    assert_eq!(tuple_bag.get::<u32>(), 10, "leftmost element of a tuple shadows later elements of the same type");

    Ok(())
}

#[test]
fn external_boot_adapter_preserves_root_ordering_provisions_and_sections() -> Outcome {
    struct ExternalLamp;

    impl<H: Host + Serves<Lit> + Serves<Began>> Boot<H> for ExternalLamp {
        type Root = Lamp;
        const SECTION: &'static str = "lamp";
        type Settings = SceneSettings;
        type Needs = ();
        type Provides = (Lit,);

        async fn bootstrap(
            settings: SceneSettings,
            (): (),
            cx: &mut Bootstrapping<'_, H, Lamp>,
        ) -> Result<(Lit,), Unbuilt> {
            let lit = Lit(settings.seconds);
            begin(cx, Line { values: vec![lit.0], faults: false })?;
            cx.serve(lit);

            Ok((lit,))
        }
    }

    struct ExternalCounter;

    impl<H: Host + Serves<Began>> Boot<H> for ExternalCounter {
        type Root = Counter;
        const SECTION: &'static str = "counter";
        type Settings = ();
        type Needs = ();
        type Provides = (Counted,);

        async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Counter>) -> Result<(Counted,), Unbuilt> {
            begin(cx, Line { values: Vec::new(), faults: false })?;

            Ok((Counted(7),))
        }
    }

    // `Keeper` needs `(Counted, Lit)` provided by the two external `Boot` adapters, while `Ordered` checks `(Lamp, Counter)`.
    let bench = Bench::program()
        .root_by::<ExternalLamp>(SceneSettings { seconds: 9 })
        .root_by_default::<ExternalCounter>()
        .root::<Keeper>()
        .build()?;
    assert_eq!(bench.kept().began, [began::<Lamp>(&[9]), began::<Counter>(&[]), began::<Keeper>(&[7, 9])]);

    Ok(())
}

/// Bootstraps the counter with a lamp beside it, which is refused when its settings give no light.
struct LitCounter;

impl<H: Host + Serves<Began>> Boot<H> for LitCounter {
    type Root = Counter;
    const SECTION: &'static str = "counter";
    type Settings = SceneSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(settings: SceneSettings, (): (), cx: &mut Bootstrapping<'_, H, Counter>) -> Result<(), Unbuilt> {
        let is_dark = Lit(settings.seconds).is_dark();
        cx.begin_beside::<Lamp>(&(), Line { values: vec![settings.seconds], faults: is_dark })?;

        begin(cx, Line { values: vec![settings.seconds + 1], faults: false })
    }
}

#[test]
fn a_root_begun_beside_another_stands_unlisted_and_its_refusal_is_its_bootstraps() -> Outcome {
    // Catches a root begun beside another that never stands in the engine, or stands in the other's place; and one
    // refused that lets the root it serves begin without it, or is blamed on no root the program lists.
    let mut bench = Bench::program().root_by::<LitCounter>(SceneSettings { seconds: 4 }).build()?;

    assert_eq!(root::<Lamp>(bench.engine()).map(|lamp| lamp.values.as_slice()), Some(&[4][..]));
    assert_eq!(root::<Counter>(bench.engine()).map(|counter| counter.values.as_slice()), Some(&[5][..]));

    let mut hosted = Served::default();
    let dark = Bench::program().root_by::<LitCounter>(SceneSettings { seconds: 0 });
    let refused = pollster::block_on(dark.settle()?.bootstrap(&mut hosted));
    let Err(ProgramError::Root { root, why: Unbuilt::Refused(_) }) = refused else {
        return Err("the lamp is refused as it begins".into());
    };
    assert_eq!((root, hosted.began), (Counter::NAME, Vec::new()));

    Ok(())
}

#[test]
fn nested_needs_gather_recursively_through_provisions() -> Outcome {
    // Catches recursive `Nested` gathering dropping inner provisions, mishandling empty groups, or losing
    // shadowing order across multi-level `Gathers::gather` and `Gathers::gather_from`.
    type LeftGroup = Nested<((Lit,), ())>;
    type RightGroup = Nested<((), (Counted, Lit))>;
    type NestedNeeds = Nested<((), LeftGroup, RightGroup)>;

    struct NestedReader;

    impl<H: Host + Serves<Began>> Boot<H> for NestedReader {
        type Root = Keeper;
        const SECTION: &'static str = "nested_reader";
        type Settings = ();
        type Needs = NestedNeeds;
        type Provides = ();

        async fn bootstrap(
            (): (),
            Nested(((), Nested(((first_lit,), ())), Nested(((), (counted, second_lit))))): Self::Needs,
            cx: &mut Bootstrapping<'_, H, Keeper>,
        ) -> Result<(), Unbuilt> {
            begin(cx, Line { values: vec![first_lit.0, counted.0, second_lit.0], faults: false })
        }
    }

    let bench = Bench::program()
        .root_with::<Lamp>(LampSettings { seconds: 11 })
        .root::<Counter>()
        .root_by_default::<NestedReader>()
        .build()?;
    assert_eq!(bench.kept().began.last(), Some(&began::<Keeper>(&[11, 2, 11])));

    let list = (Counted(2), (Lit(11), ()));
    let Nested(((), Nested(((lit,), ())), Nested(((), (counted, lit_again))))): NestedNeeds = list.gather();
    assert_eq!((lit, counted, lit_again), (Lit(11), Counted(2), Lit(11)));

    Ok(())
}
