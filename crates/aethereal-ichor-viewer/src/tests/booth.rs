//! A program that shows the viewer with no window: [`Booth`] owns a frame that ends on a texture, and [`Pane`], beneath
//! it, is the screen drawn in it. The stage draws in a texture of its own.

use crate::driver::{Fitting, Laying, StageCommand, send};
use crate::inspector::{AssetOrigin, AssetSummary, Inspector, InspectorOut, InspectorProps, viewport_at};
use crate::samples::{BOUNDS, Bundle};
use crate::state::{AssetStatus, StagePicture, ViewerState};
use crate::view::{Viewport as ViewportPart, canvas_at};
use aethereal_actor::{ActorRef, Answered, Beginning, Fault, Prepare, Render, Tick, Turn, actor, child, path};
use aethereal_data::{Bound, Plain, text};
use aethereal_ichor_asset::{AssetKind, RigBinding, RigFamily, load_character};
use aethereal_ichor_mesh::{Baker, Detail};
use aethereal_ichor_render::desk::{Easel, Picture, Studio};
use aethereal_ichor_render::{Entered, EntityId, Grounded, Opens, Output, Stage, StageSettings};
use aethereal_lattice::palette::{Opacity, Palette, Theme};
use aethereal_math::{Rect2, Vec2, Vec3};
use aethereal_render::Renderer;
use aethereal_render::draw_list::{Area, DrawList, Entry};
use aethereal_render::frame::{
    Attachment, CreateFrame, DepthUse, Does, Ends, Frame, FrameId, Framed, PassSpec, Size, Target as Onto,
};
use aethereal_render::pass::Interface;
use aethereal_render::texture::{TextureFormat, TextureId};
use aethereal_substrate::harness::Unheard;
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_ui::prelude::*;
use aethereal_ui::{Laid, SandboxAction, SandboxInput, assert_screen_clean};
use aethereal_window::Windows;
use core::time::Duration;
use std::string::ToString;
use std::vec;
use std::vec::Vec;

/// A sixtieth of a second.
pub const FRAME: Duration = Duration::from_micros(16_667);

/// The entity the figure is entered as.
pub const FIGURE: EntityId = EntityId(1);

/// The size the stage opens at, which is no canvas's here.
const OPENING: Size = Size { width: 64, height: 64 };

/// The frame the screen is drawn in.
const PANE: Size = Size { width: 1100, height: 720 };

/// Owns the frame that the screen is drawn in.
#[derive(Bound)]
#[kind(name = "ichor.viewer.test.booth")]
pub struct Booth {
    stage: ActorRef<Stage>,
    shows: Shows,
}

#[derive(Debug, Clone, Copy, PartialEq, Bound)]
enum Shows {
    Nothing,
    Pane { texture: TextureId, pane: ActorRef<Pane> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.viewer.test.framing")]
pub struct Framing;

/// What a booth begins with: the stage it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "ichor.viewer.test.curtain")]
pub struct Curtain {
    stage: ActorRef<Stage>,
}

#[actor(depends(Renderer), spawns(Pane))]
impl Booth {
    fn begin(curtain: Curtain, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let interface = PassSpec::of::<Interface>(Does::Draw {
            into: vec![Attachment::clear(Onto::End)],
            depth: DepthUse::Off,
            reads: Vec::new(),
        });
        let frame = CreateFrame {
            ends: Ends::Texture { size: PANE, format: TextureFormat::Rgba8Srgb },
            targets: Vec::new(),
            passes: vec![interface],
        };
        turn.to(path::<Renderer>(())).ask(&frame, &Framing)?;

        Ok(Self { stage: curtain.stage, shows: Shows::Nothing })
    }

    #[answer]
    fn framed(&mut self, (answered, _): (Answered<Framed>, Framing), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Answered::Yes(Framed::Texture { frame, texture }) = answered else {
            return Ok(());
        };
        let Ok(pane) = turn.spawn::<Pane>(&(), PaneConfig { stage: self.stage, frame }) else {
            return Ok(());
        };

        turn.to(path::<Renderer>(()))
            .send(&DrawList { entries: vec![Entry::call(child::<Pane>(()), Area::WINDOW)] })?;
        self.shows = Shows::Pane { texture, pane };

        Ok(())
    }
}

impl Bootstrap<Easel> for Booth {
    const SECTION: &'static str = "booth";
    type Settings = ();
    type Needs = (ActorRef<Stage>,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (stage,): (ActorRef<Stage>,),
        cx: &mut Bootstrapping<'_, Easel, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), Curtain { stage })?;

        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "ichor.viewer.test.pane_config")]
pub struct PaneConfig {
    stage: ActorRef<Stage>,
    frame: FrameId,
}

/// The screen: an inspector, held as any program would hold one.
#[derive(Bound)]
#[kind(name = "ichor.viewer.test.pane")]
pub struct Pane {
    stage: ActorRef<Stage>,
    pub inspector: Inspector,
    /// The bundles that were asked for, in order.
    pub opened: Vec<Str>,
    palette: Palette,
    pub ui: Screen,
}

aethereal_ui::style! {
    pane_root { width: fill, height: fill }
}

aethereal_ui::view! { Pane, ui,
    Column { style: pane_root,
        self.inspector: Inspector { palette: self.palette, out => self.heard() }
    }
}

impl Controls for Pane {}

#[aethereal_ui::events]
impl Pane {
    fn heard(&mut self, turn: &mut Turn<'_, Self>, out: InspectorOut) -> Result<(), Fault> {
        match out {
            InspectorOut::Stage(command) => send(self.stage, &command, turn),
            InspectorOut::Open { bundle } => {
                self.opened.push(bundle);

                Ok(())
            }
        }
    }
}

/// Where the inspector is placed in the pane.
fn inspector_at() -> KeyPath {
    KeyPath::of(&[Segment::Place(0), Segment::Place(0)])
}

/// Where the canvas is.
pub fn canvas() -> KeyPath {
    canvas_at(&viewport_at(&inspector_at()))
}

#[actor(parent = Booth, with(aethereal_ui::screen))]
impl Pane {
    fn begin(config: PaneConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.subscribe::<Tick>();
        let target = Target::of::<Interface>(Frame::Texture(config.frame));
        let ui = Screen::begin(target, Viewport::window(PANE.width, PANE.height, 1.0), turn)?;

        let mut state = ViewerState::new(FIGURE);
        state.set_detail(Detail { cell_meters: 0.02, halvings: 1 });
        let mut inspector = Inspector::new(ViewportPart::new(state));
        inspector.list(vec![AssetSummary {
            bundle: text!("cast/figure"),
            name: text!("Sample figure"),
            kind: AssetKind::Character,
            rig_family: RigBinding::Family(RigFamily::Humanoid),
            origin: AssetOrigin::Local,
        }]);

        let palette = Palette::of(Theme::Lichen, Opacity::Solid);

        Ok(Self { stage: config.stage, inspector, opened: Vec::new(), palette, ui })
    }

    #[on]
    fn tick(&mut self, tick: Tick, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let laid = self.inspector.laid_out(&self.ui, &inspector_at());
        let advanced = self.inspector.viewport_mut().advance(tick.delta_nanos);
        for command in [laid, advanced].into_iter().flatten() {
            send(self.stage, &command, turn)?;
        }

        Ok(())
    }

    #[answer]
    fn fitted(&mut self, (answered, fitting): (Answered<Output>, Fitting)) -> Result<(), Fault> {
        self.inspector.viewport_mut().state_mut().fitted(&answered, fitting);

        Ok(())
    }

    #[answer]
    fn grounded(&mut self, (answered, laying): (Answered<Grounded>, Laying)) -> Result<(), Fault> {
        self.inspector.viewport_mut().state_mut().grounded(&answered, laying);

        Ok(())
    }

    /// A character was entered: it is framed, and the stage told all that the viewer shows.
    #[tell]
    fn entered(&mut self, _: FigureEntered, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.inspector.set_status(AssetStatus::Loaded);
        let state = self.inspector.viewport_mut().state_mut();
        let _: StageCommand = state.frame(BOUNDS);
        for command in state.opening() {
            send(self.stage, &command, turn)?;
        }

        Ok(())
    }

    #[tell]
    fn show_status(&mut self, ShowStatus(status): ShowStatus) -> Result<(), Fault> {
        self.inspector.set_status(status);

        Ok(())
    }
}

/// Told to the pane once the figure is on the stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.viewer.test.figure_entered")]
pub struct FigureEntered;

/// Told to the pane: what became of the asset, as its loader would say.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "ichor.viewer.test.show_status")]
pub struct ShowStatus(AssetStatus);

/// The program, and a word for each thing a test does with it.
pub struct Showing {
    pub studio: Studio,
    pub pane: ActorRef<Pane>,
    texture: TextureId,
}

impl Showing {
    /// The viewer over an empty stage in a texture, once both have drawn.
    pub fn open() -> Result<Self, Unheard> {
        Self::over(Opens::Offscreen { size: OPENING, format: TextureFormat::Rgba8Srgb })
    }

    /// The viewer over an empty stage that `opens` says where to draw.
    pub fn over(opens: Opens) -> Result<Self, Unheard> {
        let program = Easel::program()
            .with_cycle::<(Tick, Prepare, Render)>()
            .with_engine(Studio::engine())
            .root::<Windows>()
            .root::<Renderer>()
            .root::<Baker>()
            .root_with::<Stage>(StageSettings { opens })
            .root::<Booth>()
            .draws::<(Stage,)>();
        let built = program.build().map_err(|error| Unheard::Program(error.to_string()))?;
        let mut studio = Studio::over(built)?;
        for _ in 0..4 {
            studio.pass(FRAME);
        }

        let booth = studio.harness.root::<Booth>();
        let Shows::Pane { texture, pane } = studio.harness.state(booth)?.shows else {
            panic!("the renderer makes the pane's frame");
        };
        let mut showing = Self { studio, pane, texture };
        showing.settle();

        Ok(showing)
    }

    /// The viewer with the figure of the samples in it, loaded from its bundle.
    pub fn with_figure() -> Result<Self, Unheard> {
        let mut showing = Self::open()?;
        let detail = showing.state()?.detail();
        let bundle = Bundle::figure().unwrap_or_else(|error| panic!("the bundle is written: {error}"));
        let engine = &mut showing.studio.harness;
        let put = |bytes| engine.put(bytes).map_err(|refused| panic!("the engine has room: {refused:?}"));
        let character = load_character(&bundle, detail, put).unwrap_or_else(|error| panic!("it is read: {error}"));
        let entered = showing.studio.enter(FIGURE.0, Vec3::ZERO, character)?;
        assert_eq!(entered, Answered::Yes(Entered::Entered(FIGURE)));

        showing.studio.harness.tell(showing.pane, &FigureEntered)?;
        showing.settle();

        Ok(showing)
    }

    /// Runs frames until what was asked is laid out, resized, and drawn.
    pub fn settle(&mut self) {
        for _ in 0..10 {
            self.studio.pass(FRAME);
        }
    }

    pub fn state(&mut self) -> Result<&ViewerState, Unheard> {
        Ok(self.studio.harness.state(self.pane)?.inspector.viewport().state())
    }

    pub fn screen(&mut self) -> Result<&Screen, Unheard> {
        Ok(&self.studio.harness.state(self.pane)?.ui)
    }

    /// The bundles that were asked for, in order.
    pub fn opened(&mut self) -> Result<&[Str], Unheard> {
        Ok(&self.studio.harness.state(self.pane)?.opened)
    }

    pub fn show_status(&mut self, status: AssetStatus) -> Result<(), Unheard> {
        self.studio.harness.tell(self.pane, &ShowStatus(status))?;
        self.settle();

        Ok(())
    }

    /// The size of the picture the viewer shows.
    pub fn picture_size(&mut self) -> Result<Size, Unheard> {
        match self.state()?.picture() {
            StagePicture::Live { size, .. } => Ok(size),
            other => panic!("the stage's picture is shown: {other:?}"),
        }
    }

    /// Where the canvas was last laid out.
    pub fn canvas(&mut self) -> Result<Laid, Unheard> {
        let laid = self.studio.harness.state(self.pane)?.ui.laid(&canvas());
        Ok(laid.unwrap_or_else(|| panic!("the canvas is laid out")))
    }

    /// Does `action` on the screen, as a person would, and lets it be drawn.
    pub fn act(&mut self, action: SandboxAction) -> Result<(), Unheard> {
        let asked = self.studio.harness.ask(self.pane, &SandboxInput { action })?;
        let Answered::Yes(applied) = self.studio.hear(asked)? else {
            panic!("the screen answers");
        };
        assert!(applied.applied, "{applied:?}");
        self.settle();

        Ok(())
    }

    /// Presses the control that `label` is written on.
    pub fn press(&mut self, label: &'static str) -> Result<(), Unheard> {
        self.act(SandboxAction::ClickLabel { text: Str::from_static(label) })
    }

    /// Presses where `text` is written, for a control that holds more than its label.
    pub fn press_text(&mut self, text: &str) -> Result<(), Unheard> {
        let inspected = assert_screen_clean(self.screen()?);
        let written = inspected.nodes.iter().find(|node| node.text.as_str() == text);
        let rect = written.unwrap_or_else(|| panic!("`{text}` is written")).rect;

        self.act(SandboxAction::ClickAt { at: (rect.min + rect.max) * 0.5 })
    }

    /// Makes the screen `width` by `height`, in the corner of its frame.
    pub fn resize(&mut self, width: u32, height: u32) -> Result<(), Unheard> {
        #[expect(clippy::cast_precision_loss, reason = "a screen's sides are small")]
        let size = Vec2::new(width as f32, height as f32);
        let viewport = Viewport { size, ..Viewport::window(PANE.width, PANE.height, 1.0) };
        self.studio.harness.tell(self.pane, &Resize { viewport })?;
        self.settle();

        Ok(())
    }

    /// What the screen shows, the stage's picture in it.
    pub fn picture(&mut self) -> Result<Picture, Unheard> {
        self.studio.picture_in(self.texture)
    }

    /// The part of `picture` that is on the canvas.
    pub fn on_canvas(&mut self, picture: &Picture) -> Result<Vec<[u8; 4]>, Unheard> {
        let Rect2 { min, max } = self.canvas()?.content;
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a layout is within its screen")]
        let [left, top, right, bottom] = [min.x, min.y, max.x, max.y].map(|side| side as u32);
        let pixels = (top..bottom).flat_map(|row| (left..right).map(move |column| (column, row)));

        Ok(pixels.map(|(column, row)| picture.0[(row * PANE.width + column) as usize]).collect())
    }
}
