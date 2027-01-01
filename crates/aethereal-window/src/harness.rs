//! What a test that bootstraps the window root on a desk is given: its bootstrap on any host, with one window open or
//! none (ADR-0036).

use crate::{Hosting, InitialWindows, Mode, Opening, Surface, WindowFeed, Windows};
use aethereal_data::text;
use aethereal_substrate::{Bootstrapping, Host, Unbuilt};

/// Opens one focused window of `surface`, begins the window root with it, and answers with the window and its actor,
/// the feed its events are pushed onto, and the chassis's end of the root, which the test keeps while its program runs.
///
/// # Errors
///
/// [`Unbuilt::Refused`] when the window root was refused as it began.
pub fn open_one<H: Host>(
    cx: &mut Bootstrapping<'_, H, Windows>,
    surface: Surface,
) -> Result<(InitialWindows, WindowFeed, Hosting), Unbuilt> {
    let mut opening = Opening::new(cx.source(), cx.controller());
    let window = opening.open(text!("desk"), surface, Mode::Windowed, true);
    let (config, hosting) = opening.config();
    cx.begin(&(), config)?;
    let windows = InitialWindows::found(cx, window.window(), &[])?;

    Ok((windows, window, hosting))
}

/// Begins the window root with no window open, and answers with the chassis's end of it, which the test keeps while its
/// program runs.
///
/// # Errors
///
/// [`Unbuilt::Refused`] when the window root was refused as it began.
pub fn open_none<H: Host>(cx: &mut Bootstrapping<'_, H, Windows>) -> Result<Hosting, Unbuilt> {
    let (config, hosting) = Opening::new(cx.source(), cx.controller()).config();
    cx.begin(&(), config)?;

    Ok(hosting)
}
