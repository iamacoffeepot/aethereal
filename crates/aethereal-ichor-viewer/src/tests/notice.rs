//! Layout checks for [`Viewport`]'s centered status notice card and [`Inspector`]'s drawer alert.

use super::booth::{FRAME, Showing};
use crate::driver::StageCommand;
use crate::state::{AssetStatus, ViewerState};
use crate::view::{MOST_NOTICE_WIDTH_PIXELS, Viewport, ViewportProps};
use aethereal_actor::{ActorRef, Beginning, Fault, Prepare, Render, Tick, actor};
use aethereal_data::{Bound, Plain, text};
use aethereal_ichor_render::EntityId;
use aethereal_ichor_render::desk::{Easel, Studio};
use aethereal_lattice::palette::{Opacity, Palette, Theme};
use aethereal_math::Vec2;
use aethereal_render::Renderer;
use aethereal_render::frame::Frame;
use aethereal_render::pass::Interface;
use aethereal_substrate::harness::Unheard;
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_ui::prelude::{Column, Controls, KeyPath, Resize, Screen, Segment, Target};
use aethereal_ui::{Laid, Viewport as ScreenViewport, assert_screen_clean};
use aethereal_window::{InitialWindows, WindowId, Windows};
use std::string::ToString;

const LONG_DETAIL: &str = "assets/characters/hero_long_unbroken_directory_name/sub_variant_01/form.bin: \
    EnvelopeError(SchemaMismatch { expected: ichor.sdf.form.v4_extended_layout, \
    found: ichor.sdf.form.v3_legacy_layout }): rebuild this binary asset from its source definition before opening it in the viewer.";

const SHORT_DETAIL: &str = "form.bin: corrupt header";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.viewer.test.notice_desk_config")]
struct NoticeDeskConfig {
    window: WindowId,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "ichor.viewer.test.set_notice_status")]
struct SetStatus(AssetStatus);

#[derive(Bound)]
#[kind(name = "ichor.viewer.test.notice_desk")]
struct NoticeDesk {
    viewport: Viewport,
    palette: Palette,
    ui: Screen,
}

aethereal_ui::style! {
    desk_root { width: fill, height: fill }
}

aethereal_ui::view! { NoticeDesk, ui,
    Column { style: desk_root,
        self.viewport: Viewport { palette: self.palette, out => self.command() }
    }
}

impl Controls for NoticeDesk {}

#[aethereal_ui::events]
impl NoticeDesk {
    #[expect(clippy::unused_self, reason = "a part event is handled by a method")]
    fn command(&mut self, _command: StageCommand) {}
}

#[actor(with(aethereal_ui::screen))]
impl NoticeDesk {
    fn begin(config: NoticeDeskConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let target = Target::of::<Interface>(Frame::Main(config.window));
        let ui = Screen::begin(target, ScreenViewport::window(900, 600, 1.0), turn)?;
        let viewport = Viewport::new(ViewerState::new(EntityId(1)));
        let palette = Palette::of(Theme::Lichen, Opacity::Solid);

        Ok(Self { viewport, palette, ui })
    }

    #[tell]
    fn set_status(&mut self, SetStatus(status): SetStatus) -> Result<(), Fault> {
        self.viewport.state_mut().set_asset(status);

        Ok(())
    }
}

impl Bootstrap<Easel> for NoticeDesk {
    const SECTION: &'static str = "notice_desk";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, Easel, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), NoticeDeskConfig { window: windows.first().id() })?;

        Ok(())
    }
}

struct NoticeHarness {
    studio: Studio,
    desk: ActorRef<NoticeDesk>,
}

impl NoticeHarness {
    fn open() -> Result<Self, Unheard> {
        let program = Easel::program()
            .with_cycle::<(Tick, Prepare, Render)>()
            .with_engine(Studio::engine())
            .root::<Windows>()
            .root::<Renderer>()
            .root::<NoticeDesk>();
        let built = program.build().map_err(|error| Unheard::Program(error.to_string()))?;
        let mut studio = Studio::over(built)?;
        for _ in 0..6 {
            studio.pass(FRAME);
        }
        let desk = studio.harness.root::<NoticeDesk>();

        Ok(Self { studio, desk })
    }

    fn settle(&mut self) {
        for _ in 0..6 {
            self.studio.pass(FRAME);
        }
    }

    fn resize(&mut self, width: u32, height: u32) -> Result<(), Unheard> {
        #[expect(clippy::cast_precision_loss, reason = "viewport dimensions are small")]
        let size = Vec2::new(width as f32, height as f32);
        let viewport = ScreenViewport { size, ..ScreenViewport::window(width, height, 1.0) };
        self.studio.harness.tell(self.desk, &Resize { viewport })?;
        self.settle();

        Ok(())
    }

    fn set_status(&mut self, status: AssetStatus) -> Result<(), Unheard> {
        self.studio.harness.tell(self.desk, &SetStatus(status))?;
        self.settle();

        Ok(())
    }

    fn screen(&mut self) -> Result<&Screen, Unheard> {
        Ok(&self.studio.harness.state(self.desk)?.ui)
    }

    fn laid(&mut self, path: &KeyPath) -> Result<Laid, Unheard> {
        let laid = self.screen()?.laid(path);
        Ok(laid.unwrap_or_else(|| panic!("expected layout for {path:?}")))
    }
}

fn notice_card_path() -> KeyPath {
    KeyPath::of(&[Segment::Place(0), Segment::Place(0), Segment::Place(1), Segment::Place(1)])
}

#[test]
fn long_outdated_layout_notice_wraps_inside_card_at_normal_and_narrow_viewports() -> Result<(), Unheard> {
    // Catches a long error detail overflowing `notice_card` horizontally, truncating vertically because `max_width`
    // was ignored when sizing wrapped lines, or stretching a short notice like "Baking…" to the full max width.
    let mut harness = NoticeHarness::open()?;
    let card_path = notice_card_path();
    let title_path = card_path.child(Segment::Place(0));
    let detail_path = card_path.child(Segment::Place(1));

    harness.set_status(AssetStatus::Loading)?;
    let baking_card = harness.laid(&card_path)?;
    assert!(
        baking_card.rect.width() < MOST_NOTICE_WIDTH_PIXELS * 0.5,
        "short notice should stay compact instead of stretching: {:?}",
        baking_card.rect
    );
    assert_screen_clean(harness.screen()?);

    harness.set_status(AssetStatus::OutdatedLayout { detail: text!("{SHORT_DETAIL}") })?;
    let single_line_height = harness.laid(&detail_path)?.rect.height();

    harness.set_status(AssetStatus::OutdatedLayout { detail: text!("{LONG_DETAIL}") })?;
    for (width, height) in [(900_u32, 600_u32), (320_u32, 400_u32)] {
        harness.resize(width, height)?;
        let card = harness.laid(&card_path)?;
        let title = harness.laid(&title_path)?;
        let detail = harness.laid(&detail_path)?;
        #[expect(clippy::cast_precision_loss, reason = "viewport dimensions are small")]
        let viewport_width = width as f32;

        assert!(
            card.rect.width() <= MOST_NOTICE_WIDTH_PIXELS + 0.5,
            "viewport {width}x{height}: card width {} exceeded max {}",
            card.rect.width(),
            MOST_NOTICE_WIDTH_PIXELS
        );
        assert!(
            card.rect.width() <= viewport_width + 0.5,
            "viewport {width}x{height}: card width {} exceeded viewport {}",
            card.rect.width(),
            viewport_width
        );
        assert!(
            title.rect.min.x >= card.content.min.x - 0.5
                && title.rect.max.x <= card.content.max.x + 0.5
                && title.rect.min.y >= card.content.min.y - 0.5
                && title.rect.max.y <= card.content.max.y + 0.5,
            "viewport {width}x{height}: title {:?} overflowed card content {:?}",
            title.rect,
            card.content
        );
        assert!(
            detail.rect.min.x >= card.content.min.x - 0.5
                && detail.rect.max.x <= card.content.max.x + 0.5
                && detail.rect.min.y >= card.content.min.y - 0.5
                && detail.rect.max.y <= card.content.max.y + 0.5,
            "viewport {width}x{height}: detail {:?} overflowed card content {:?}",
            detail.rect,
            card.content
        );
        assert!(
            detail.rect.height() >= single_line_height * 3.0,
            "viewport {width}x{height}: detail did not wrap onto multiple lines ({} vs single line {})",
            detail.rect.height(),
            single_line_height
        );
        assert_screen_clean(harness.screen()?);
    }

    Ok(())
}

#[test]
fn inspector_drawer_inline_alert_wraps_long_error_cleanly() -> Result<(), Unheard> {
    // Catches `InlineAlert`'s copy column overflowing `Inspector`'s narrow drawer when an asset error carries a long
    // unbroken file path and schema message.
    let mut showing = Showing::open()?;
    let alert_path =
        KeyPath::of(&[Segment::Place(0), Segment::Place(0), Segment::Place(1), Segment::Place(0), Segment::Place(0)]);
    let copy_path = alert_path.child(Segment::Place(1));
    let detail_path = copy_path.child(Segment::Place(1));

    showing.show_status(AssetStatus::OutdatedLayout { detail: text!("{SHORT_DETAIL}") })?;
    let single_line_height =
        showing.screen()?.laid(&detail_path).unwrap_or_else(|| panic!("short alert detail is laid out")).rect.height();

    showing.show_status(AssetStatus::OutdatedLayout { detail: text!("{LONG_DETAIL}") })?;
    let screen = showing.screen()?;
    let alert = screen.laid(&alert_path).unwrap_or_else(|| panic!("inline alert is laid out"));
    let copy = screen.laid(&copy_path).unwrap_or_else(|| panic!("alert copy column is laid out"));
    let detail = screen.laid(&detail_path).unwrap_or_else(|| panic!("alert detail text is laid out"));

    assert!(
        copy.rect.min.x >= alert.content.min.x - 0.5 && copy.rect.max.x <= alert.content.max.x + 0.5,
        "alert copy {:?} overflowed alert surface {:?}",
        copy.rect,
        alert.content
    );
    assert!(
        detail.rect.min.x >= copy.content.min.x - 0.5 && detail.rect.max.x <= copy.content.max.x + 0.5,
        "alert detail {:?} overflowed alert copy {:?}",
        detail.rect,
        copy.content
    );
    assert!(
        detail.rect.height() >= single_line_height * 3.0,
        "alert detail did not wrap onto multiple lines ({} vs single line {})",
        detail.rect.height(),
        single_line_height
    );
    assert_screen_clean(screen);

    Ok(())
}
