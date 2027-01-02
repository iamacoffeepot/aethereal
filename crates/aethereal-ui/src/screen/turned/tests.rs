//! When a screen's view is built: after a turn of its actor, whichever library's handler took it, and after a layout,
//! which a view may read; and not while nothing happened to it.

use crate::harness::{Desk, SURFACE};
use crate::prelude::*;
use crate::screen::tests::{answered, screen};
use crate::{InspectScreen, Target};
use aethereal_actor::{ActorRef, Beginning, Fault, Prepare, Render, Tick, Time, actor};
use aethereal_data::{Bound, Plain};
use aethereal_render::Renderer;
use aethereal_render::frame::Frame;
use aethereal_render::pass::Interface;
use aethereal_render::text::Font;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_window::{InitialWindows, Windows};
use core::time::Duration;

/// A frame at 60 Hz.
const CYCLE: Duration = Duration::from_nanos(16_666_667);

/// The most frames a screen of one text takes to settle: its program, its font's metrics, and its draws are each asked
/// for and answered within a frame or two.
const SETTLES_WITHIN: u32 = 24;

/// Sets a gauge, taken by the gauge's own block.
#[derive(Plain)]
#[kind(name = "aether.test.gauge_set")]
pub struct Set(u32);

/// Sets a gauge, taken by the handler of the second library its block names.
#[derive(Plain)]
#[kind(name = "aether.test.gauge_remote_set")]
pub struct RemoteSet(u32);

/// The one event of a toggle a test animates, which nothing takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Flipped;

/// A screen that shows one number, and beneath it how wide the last layout made that number's text.
#[derive(Bound)]
#[kind(name = "aether.test.gauge")]
pub struct Gauge {
    value: u32,
    ui: Screen,
}

aethereal_ui::style! {
    lettered { font: Font::Mono, align_self: SelfAlign::Own(Alignment::Start) }
}

aethereal_ui::view! { Gauge, ui,
    Column {
        Text { name: reading, style: lettered, "{self.value}" }
        Text { name: measured, style: lettered, "{self.reading_width()}" }
    }
}

impl Controls for Gauge {}

impl Gauge {
    /// How wide the last layout made the reading, in whole pixels: what a view reads of its own layout.
    fn reading_width(&self) -> f32 {
        self.ui.laid(&GaugeNode::Reading.path()).map_or(0.0, |laid| laid.content.width().round())
    }
}

/// The kinds of a library beside the screen's, for a block that names both.
#[doc(hidden)]
#[macro_export]
macro_rules! gauge_remote_handles {
    ($($own:ty),* $(,)?) => { ($crate::screen::turned::tests::RemoteSet, $($own,)*) };
}

/// What that library depends on: nothing.
#[doc(hidden)]
#[macro_export]
macro_rules! gauge_remote_depends {
    ($($own:ty),* $(,)?) => { ($($own,)*) };
}

/// A second library a screen's block names beside the screen's, whose one handler sets the gauge.
mod remote {
    use super::{Gauge, RemoteSet};
    pub use crate::{gauge_remote_depends as depends, gauge_remote_handles as handles};
    use aethereal_actor::{Anyone, Carries, Fault, Handles, Takes, Turn};

    impl Takes<RemoteSet> for Gauge {
        type From = Anyone;
    }

    impl Carries<RemoteSet> for Gauge {
        type Answers = ();
    }

    impl Handles<RemoteSet> for Gauge {
        type Returns = ();

        fn handle(&mut self, RemoteSet(value): RemoteSet, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
            self.value = value;

            Ok(())
        }
    }
}

#[actor(with(crate::screen, remote))]
impl Gauge {
    fn begin(frame: Frame, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let viewport = Viewport::window(SURFACE.width, SURFACE.height, 1.0);
        let ui = Screen::begin(Target::of::<Interface>(frame), viewport, turn)?;

        Ok(Self { value: 7, ui })
    }

    #[tell]
    fn set(&mut self, Set(value): Set) -> Result<(), Fault> {
        self.value = value;

        Ok(())
    }
}

/// Begins the gauge on the window the window root opened.
impl Bootstrap<Desk> for Gauge {
    const SECTION: &'static str = "gauge";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, Desk, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), Frame::Main(windows.first().id()))?;

        Ok(())
    }
}

/// Runs one frame, settled, and answers how many times the gauge's view has been built.
fn framed(harness: &mut Harness<Desk>, gauge: ActorRef<Gauge>) -> Result<u64, Unheard> {
    harness.advance(CYCLE);
    harness.settle();

    Ok(harness.state(gauge)?.ui.views_built())
}

/// A program with a gauge that was laid out and then left alone until a frame built no view of it.
fn settled() -> Result<(Harness<Desk>, ActorRef<Gauge>), Unheard> {
    let program =
        Desk::program().with_cycle::<(Tick, Prepare, Render)>().root::<Windows>().root::<Renderer>().root::<Gauge>();
    let mut harness = Harness::of(program)?;
    let gauge = harness.root::<Gauge>();
    let mut built = framed(&mut harness, gauge)?;
    for _ in 0..SETTLES_WITHIN {
        let next = framed(&mut harness, gauge)?;
        let is_laid = harness.state(gauge)?.reading_width() > 0.0;
        if is_laid && next == built {
            return Ok((harness, gauge));
        }
        built = next;
    }

    panic!("the gauge never settled: its view was built {built} times");
}

/// The text the gauge's last layout shows in the widget its markup names `name`.
fn shown(harness: &mut Harness<Desk>, gauge: ActorRef<Gauge>, name: &str) -> Result<Str, Unheard> {
    let whole = InspectScreen { focus_path: None, include_non_interactive: true };
    let inspected = harness.state(gauge)?.ui.inspect(&whole);
    let found = inspected.nodes.iter().find(|node| node.name.as_ref().is_some_and(|named| named.as_str() == name));

    Ok(found.map_or_else(Str::empty, |node| node.text.clone()))
}

#[test]
fn a_settled_screen_s_view_is_built_once_more_only_after_a_turn_of_its_actor() -> Result<(), Unheard> {
    // Catches a view built in every `Prepare` of a screen nothing happened to, which costs an idle program most of a
    // core, and a turn of the block's own handler that the screen is not told of, so what it changed never shows.
    let (mut harness, gauge) = settled()?;
    let before = harness.state(gauge)?.ui.views_built();
    for _ in 0..10 {
        framed(&mut harness, gauge)?;
    }
    assert_eq!(harness.state(gauge)?.ui.views_built(), before, "ten frames with no turn but `Prepare` build no view");

    harness.tell(gauge, &Set(1234))?;
    framed(&mut harness, gauge)?;

    assert_eq!(shown(&mut harness, gauge, "reading")?, "1234", "the frame after the turn shows what it changed");

    Ok(())
}

#[test]
fn a_turn_another_library_s_handler_takes_builds_the_view_as_the_block_s_own_does() -> Result<(), Unheard> {
    // Catches a screen told only of the turns its own library's list dispatches: in a block that names two libraries,
    // what the other's handlers change would show only once something else happened to the screen.
    let (mut harness, gauge) = settled()?;

    harness.tell(gauge, &RemoteSet(56))?;
    framed(&mut harness, gauge)?;

    assert_eq!(shown(&mut harness, gauge, "reading")?, "56");

    Ok(())
}

#[test]
fn a_view_that_reads_its_last_layout_is_built_again_after_one() -> Result<(), Unheard> {
    // Catches a view built only after turns: one that reads where its last layout put a widget is built before that
    // layout, so without one more build it shows the width of the reading before, for good.
    let (mut harness, gauge) = settled()?;
    let narrow = shown(&mut harness, gauge, "measured")?;

    harness.tell(gauge, &Set(1_234_567))?;
    framed(&mut harness, gauge)?;
    framed(&mut harness, gauge)?;

    let wide = text!("{}", harness.state(gauge)?.reading_width());
    assert_ne!(wide, narrow, "seven digits are wider than one");
    assert_eq!(shown(&mut harness, gauge, "measured")?, wide);

    Ok(())
}

#[test]
fn an_animation_builds_no_view_as_it_runs_and_one_as_it_settles() {
    // Catches an animation that builds the whole view at each of its frames though the library repaints it alone, and
    // one whose end a view that reads `Screen::has_active_animations` is never told of.
    let mut screen = screen();
    let build = |on: bool| {
        let style = Style { font_size: 16.0, colour: rgb(80, 200, 140), ..Style::default() };
        let toggle = Node::new(Segment::Place(0), Toggle::new(on, Flipped), style, Vec::new());

        Tree::new(Node::new(Segment::Place(0), Column, Style::default(), vec![toggle]))
    };
    let at = |millis: u64| Time::from_nanos(millis * 1_000_000);
    for (on, millis) in [(false, 0), (true, 10)] {
        let prepared = screen.prepare_at(build(on), &[], at(millis));
        answered(&mut screen, &prepared.orders, false);
    }
    assert!(screen.wants_view(), "a layout has the view built again");
    let _ = screen.prepare_at(build(true), &[], at(20));

    let mut millis = 20;
    while screen.has_active_animations() {
        assert!(!screen.wants_view(), "no view is built {millis} milliseconds into the animation");
        millis += 16;
        assert!(millis < 5_000, "a toggle's spring settles");
        let _ = screen.prepare_last_at(&[], at(millis));
    }

    assert!(screen.wants_view(), "the frame it settles in has the view built again");
    let _ = screen.prepare_at(build(true), &[], at(millis + 16));
    assert!(!screen.wants_view());
}
