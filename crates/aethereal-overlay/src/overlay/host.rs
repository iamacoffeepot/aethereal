//! A native root host for [`Overlay`] (ADR-0053): for programs that do not run `Screens` or guest `Library` and
//! want the dev overlay compiled directly into the binary. Programs with `Screens` instead bundle [`Overlay`] as a
//! hot-reloadable default guest via `Screens<(Overlay,)>`.

use super::Overlay;
use aethereal_actor::{ActorRef, Beginning, Fault, Turn, actor, child, path};
use aethereal_data::{Bound, Kind, Str};
use aethereal_render::Renderer;
use aethereal_render::draw_list::{Area, DrawList, Entry};
use aethereal_render::frame::Frame;
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_tools::Unlisted;
use aethereal_ui::{PinConfig, PinMode, PinName, Resize, Viewport};
use aethereal_window::{self as window, Event, InitialWindow, InitialWindows};

/// The child key under which [`OverlayHost`] spawns [`Overlay`].
const OVERLAY_SLOT: u64 = 0;

/// What [`OverlayHost`] is configured with: the window the overlay draws on.
#[derive(Bound)]
#[kind(name = "aether.overlay.host_config")]
pub struct OverlayHostConfig {
    pub window: InitialWindow,
}

/// Native singleton root that hosts [`Overlay`] on the program's first window without `Screens` or `Library`.
#[derive(Bound)]
#[kind(name = "aether.overlay.host")]
pub struct OverlayHost {
    overlay: ActorRef<Overlay>,
}

impl OverlayHost {
    /// The live [`Overlay`] child hosted on the window.
    #[must_use]
    pub const fn overlay(&self) -> ActorRef<Overlay> {
        self.overlay
    }
}

impl<H: Host> Bootstrap<H> for OverlayHost {
    const SECTION: &'static str = "overlay";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, H, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), OverlayHostConfig { window: windows.first() })?;

        Ok(())
    }
}

#[actor(depends(Renderer), spawns(Overlay))]
impl OverlayHost {
    /// Subscribes to the window, spawns [`Overlay`] with [`PinConfig`], and sends a draw list calling it over
    /// `Area::WINDOW`.
    fn begin(config: OverlayHostConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(config.window.actor()).send(&window::Subscribe)?;
        let pin = PinConfig {
            frame: Frame::Main(config.window.id()),
            viewport: Viewport::window(1, 1, 1.0),
            name: PinName::new("overlay"),
            mode: PinMode::Live,
        };
        let Ok(overlay) = turn.spawn::<Overlay>(&OVERLAY_SLOT, pin) else {
            return Err(Fault::new(&Unlisted::Unspawned(Str::copy_str(Overlay::NAME.as_str())))?);
        };
        turn.to(path::<Renderer>(()))
            .send(&DrawList { entries: vec![Entry::call(child::<Overlay>(OVERLAY_SLOT), Area::WINDOW)] })?;

        Ok(Self { overlay })
    }

    /// Forwards window resizes to [`Overlay`] as [`Resize`].
    #[tell]
    fn event(&mut self, event: Event, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Event::Resized(surface) = event else {
            return Ok(());
        };
        // A screen's scale is a small number that an f32 holds closely enough to lay out by.
        #[allow(clippy::cast_possible_truncation)]
        let viewport = Viewport::window(surface.width, surface.height, surface.scale as f32);
        turn.to(self.overlay).send(&Resize { viewport })?;

        Ok(())
    }
}
