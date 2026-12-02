//! [`Lightbox`], a part (ADR-0056: Parts) that shows a picture magnified over the whole screen: a dark backdrop, a
//! header of its title and a close button, and a bordered frame holding the picture, fitted whole. Its holder opens it,
//! places it with `show: self.lightbox.is_open()`, as a part's root is always shown, and hands it the screen's logical
//! size, which it frames at 90% of the width and 80% of the height.

use aethereal_data::Plain;
use aethereal_lattice::controls::{ChromeTab, Tone};
use aethereal_lattice::palette::{Ink, Palette, Surface};
use aethereal_lattice::styles::{gap, pad};
use aethereal_math::Vec2;
use aethereal_render::text::{Colour, Font};
use aethereal_ui::pixels::Pixels;
use aethereal_ui::prelude::*;

/// How opaque the backdrop behind the picture is.
const BACKDROP_ALPHA: f32 = 0.92;

/// The smallest logical screen the frame is sized for, so a tiny screen still shows a usable frame.
const MIN_SCREEN: Vec2 = Vec2::new(480.0, 320.0);

/// What the frame takes from the screen's logical size, across and down.
const FRAME_SHARE: Vec2 = Vec2::new(0.90, 0.80);

/// What the frame's padding and border take from the picture's room, across and down.
const FRAME_INSET: f32 = 18.0;

/// The smallest the picture is drawn, across and down.
const MIN_PICTURE: f32 = 100.0;

/// A picture magnified over the whole screen while it is open.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.overlay.lightbox")]
pub struct Lightbox {
    open: bool,
}

aethereal_ui::style! {
    lightbox_overlay {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        justify_content: Distribute::Center,
        align_items: Alignment::Center,
        padding: pad(28.0, 28.0, 20.0, 20.0),
        gap: gap(0.0, 10.0),
    }
    lightbox_bar {
        justify_content: Distribute::SpaceBetween,
        align_items: Alignment::Center,
        gap: gap(12.0, 0.0),
        shrink: 0.0,
    }
    lightbox_title { font: Font::Mono, font_size: 13.0, text_flow: Flow::Unbroken }
    lightbox_picture { shrink: 0.0 }
    lightbox_frame {
        radius: 6.0,
        padding: pad(8.0, 8.0, 8.0, 8.0),
        justify_content: Distribute::Center,
        align_items: Alignment::Center,
        shrink: 0.0,
    }
}

aethereal_ui::part! { Lightbox, (palette: Palette, title: String, picture: Pixels, viewport: Vec2),
    Column {
        style: lightbox_overlay { background: Lightbox::backdrop(palette.surface(Surface::Deepest)) },
        Row { style: lightbox_bar { width: Lightbox::frame_width(viewport) },
            Text { style: lightbox_title { colour: palette.ink(Ink::Lichen) }, "{title}" }
            ChromeTab { palette: palette, tone: Tone::Sheet, click => || self.open = false, "Close (Esc)" }
        }
        Column {
            style: lightbox_frame {
                width: Lightbox::frame_width(viewport),
                height: Lightbox::frame_height(viewport),
                background: palette.surface(Surface::Deepest),
                border: Lightbox::frame_border(palette.ink(Ink::Lichen)),
            },
            Picture {
                style: lightbox_picture {
                    width: Lightbox::picture_width(viewport),
                    height: Lightbox::picture_height(viewport),
                },
                pixels: picture,
                fit: PictureFit::Contain,
            }
        }
    }
}

impl Lightbox {
    /// Opens it.
    pub const fn open(&mut self) {
        self.open = true;
    }

    /// Closes it.
    pub const fn close(&mut self) {
        self.open = false;
    }

    /// Whether it is open.
    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.open
    }

    /// The frame's size on a screen of logical size `screen`, no smaller than [`MIN_SCREEN`] allows, in whole pixels.
    fn frame(screen: Vec2) -> Vec2 {
        let screen = screen.max(MIN_SCREEN);

        Vec2::new((screen.x * FRAME_SHARE.x).round(), (screen.y * FRAME_SHARE.y).round())
    }

    fn frame_width(screen: Vec2) -> Length {
        Length::Pixels(Self::frame(screen).x)
    }

    fn frame_height(screen: Vec2) -> Length {
        Length::Pixels(Self::frame(screen).y)
    }

    fn picture_width(screen: Vec2) -> Length {
        Length::Pixels((Self::frame(screen).x - FRAME_INSET).max(MIN_PICTURE))
    }

    fn picture_height(screen: Vec2) -> Length {
        Length::Pixels((Self::frame(screen).y - FRAME_INSET).max(MIN_PICTURE))
    }

    /// The backdrop: `surface`, mostly opaque.
    const fn backdrop(surface: Colour) -> Colour {
        Colour { alpha: BACKDROP_ALPHA, ..surface }
    }

    /// The frame's 1px border of `ink`.
    const fn frame_border(ink: Colour) -> Border {
        Border { width: 1.0, colour: ink }
    }
}

#[cfg(test)]
mod tests {
    use super::{Lightbox, MIN_SCREEN};
    use aethereal_math::Vec2;

    #[test]
    fn opens_and_closes() {
        // Catches a close that leaves it open, which would keep swallowing every key.
        let mut lightbox = Lightbox::default();
        assert!(!lightbox.is_open());
        lightbox.open();
        assert!(lightbox.is_open());
        lightbox.close();
        assert!(!lightbox.is_open());
    }

    #[test]
    fn frames_a_share_of_the_screen_never_below_the_smallest() {
        // Catches swapped shares, unrounded sizes, or a tiny screen framing a sliver.
        assert_eq!(Lightbox::frame(Vec2::new(1001.0, 801.0)), Vec2::new(901.0, 641.0));
        assert_eq!(Lightbox::frame(Vec2::new(10.0, 2000.0)), Vec2::new(432.0, 1600.0));
        assert_eq!(Lightbox::frame(Vec2::ZERO), Lightbox::frame(MIN_SCREEN));
    }
}
