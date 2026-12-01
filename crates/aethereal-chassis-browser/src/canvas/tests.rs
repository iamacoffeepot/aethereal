//! The canvas's tests: what the page's pointer and wheel events read as, in the canvas's pixels and its buttons, the
//! text a key typed, and how many pixels the canvas is drawn at.

use super::dom::{
    Alt, Canvas, Density, Measured, Modifiers, Pointing, button_of, css_pixels, is_chord, prevents_default, typed,
};
use aethereal_window::{Button, Event};

/// Every device pixel of the screen.
const SCREEN: Density = Density::Screen;

#[test]
fn a_point_on_the_canvas_is_scaled_to_its_backing_store_on_each_axis() {
    // Catches a scale taken the wrong way up (shown over stored), one axis scaled by the other's ratio, and a canvas
    // shown with no size giving a point no number.
    let wide = Canvas::new(1600, 900, 800.0, 600.0);
    let hidden = Canvas::new(300, 150, 0.0, 0.0);

    assert_eq!(wide.pixel(400.0, 300.0), (800.0, 450.0));
    assert_eq!(wide.pixel(0.0, 0.0), (0.0, 0.0));
    assert_eq!(hidden.pixel(10.0, 20.0), (10.0, 20.0));
}

#[test]
fn the_pages_button_numbers_are_its_buttons_and_a_move_carries_none() {
    // Catches the middle and right buttons swapped, as the page numbers the wheel 1 and the right button 2, a number
    // past the five named taken for one of them, a press of no button (the page's -1) read as one, and a press or
    // release that reads no button.
    let named = [0, 1, 2, 3, 4, 7, -1].map(button_of);
    let at = (3.0, 4.0);

    let expected = [
        Some(Button::Main),
        Some(Button::Middle),
        Some(Button::Secondary),
        Some(Button::Back),
        Some(Button::Forward),
        Some(Button::Other(7)),
        None,
    ];
    assert_eq!(named, expected);
    assert_eq!(Pointing::Moved.event(at, -1), Some(Event::PointerMoved { x: 3.0, y: 4.0 }));
    assert_eq!(Pointing::Down.event(at, 2), Some(Event::PointerDown { x: 3.0, y: 4.0, button: Button::Secondary }));
    assert_eq!(Pointing::Up.event(at, 0), Some(Event::PointerUp { x: 3.0, y: 4.0, button: Button::Main }));
}

#[test]
fn a_wheel_counted_in_lines_or_pages_is_taken_in_pixels_by_its_fixed_factor() {
    // Catches a line and a page taken by each other's factor, a mode's numbers shifted by one, a delta in pixels
    // scaled at all, a sign flipped, and a mode the page has no name for read as one it has.
    let turned = [0, 1, 2, 3].map(|mode| css_pixels(-3.0, mode));

    assert_eq!(turned, [Some(-3.0), Some(-120.0), Some(-2400.0), None]);
}

#[test]
fn a_wheel_over_the_canvas_reads_its_place_and_its_turn_in_the_canvas_pixels() {
    // Catches the turn left in CSS pixels on a canvas shown smaller than its store, the axes of the place or of the
    // turn swapped, the place left unscaled, and a turn in an unnamed mode pushed.
    let small = Canvas::new(800, 600, 400.0, 150.0);

    let lines = small.wheel((100.0, 50.0), (1.0, -2.0), 1);
    assert_eq!(lines, Some(Event::Wheel { x: 200.0, y: 200.0, delta_x: 80.0, delta_y: -320.0 }));
    assert_eq!(
        small.wheel((0.0, 0.0), (0.0, 100.0), 0),
        Some(Event::Wheel { x: 0.0, y: 0.0, delta_x: 0.0, delta_y: 400.0 })
    );
    assert_eq!(small.wheel((0.0, 0.0), (0.0, 1.0), 7), None);
}

#[test]
fn a_canvas_is_drawn_at_the_screens_pixels_of_the_size_it_is_laid_out_at() {
    // Catches CSS pixels left unscaled by the screen's ratio, device pixels scaled by it a second time, a side rounded
    // down rather than to the nearest pixel, and the axes swapped.
    let css = Measured::CssPixels { width: 400.4, height: 300.6 };
    let device = Measured::DevicePixels { width: 801.0, height: 601.0 };

    assert_eq!(css.pixels(SCREEN, 2.0, 8192), (801, 601));
    assert_eq!(device.pixels(SCREEN, 2.0, 8192), (801, 601));
    assert_eq!(css.pixels(SCREEN, 1.0, 8192), (400, 301));
}

#[test]
fn a_density_draws_a_canvas_at_no_more_pixels_than_it_allows() {
    // Catches the most taken as the least, a screen of fewer pixels than the most drawn at the most, device pixels
    // left at the screen's ratio past the most, and a most of no pixels taken as one that draws.
    let at_most_two = Density::AtMost(2.0);
    let css = Measured::CssPixels { width: 400.0, height: 300.0 };
    let device = Measured::DevicePixels { width: 1200.0, height: 900.0 };

    assert_eq!(css.pixels(at_most_two, 3.0, 8192), (800, 600));
    assert_eq!(device.pixels(at_most_two, 3.0, 8192), (800, 600));
    assert_eq!(css.pixels(at_most_two, 1.5, 8192), (600, 450));
    assert_eq!(css.pixels(Density::AtMost(0.5), 1.0, 8192), (200, 150));
    assert_eq!(css.pixels(SCREEN, 3.0, 8192), (1200, 900));
    assert!(!Density::AtMost(0.0).draws());
    assert!(!Density::AtMost(f64::NAN).draws());
}

#[test]
fn a_canvas_laid_out_at_no_size_or_past_the_longest_side_is_drawn_at_a_size_the_gpu_makes() {
    // Catches a canvas laid out at no pixels drawn at none, which no surface is configured to, a side past the GPU's
    // longest left past it, and a screen that gives no ratio drawing at none.
    let hidden = Measured::CssPixels { width: 0.0, height: 0.3 };
    let wide = Measured::DevicePixels { width: 20_000.0, height: 100.0 };

    assert_eq!(hidden.pixels(SCREEN, 2.0, 8192), (1, 1));
    assert_eq!(wide.pixels(SCREEN, 2.0, 8192), (8192, 100));
    assert_eq!(Measured::CssPixels { width: 40.0, height: 30.0 }.pixels(SCREEN, 0.0, 8192), (40, 30));
}

#[test]
fn a_key_types_its_one_character_unless_named_composing_or_in_a_chord() {
    // Catches a named key's word (`Enter`, `Dead`) sent as text; a character of several bytes, such as `é`, taken for
    // a word by counting bytes; and a key pressed while the input method composes, or in a chord such as Ctrl+C, typing
    // its character.
    assert_eq!(typed("w", false, false), Some(String::from("w")));
    assert_eq!(typed("é", false, false), Some(String::from("é")));
    assert_eq!(typed(" ", false, false), Some(String::from(" ")));
    assert_eq!(typed("Enter", false, false), None);
    assert_eq!(typed("Dead", false, false), None);
    assert_eq!(typed("w", true, false), None);
    assert_eq!(typed("c", false, true), None);
}

#[test]
fn alt_gr_is_not_a_chord_while_plain_ctrl_and_meta_are() {
    // Catches `ctrl || meta` dropping characters typed with AltGr (`@`, `{`, `[`, `|`) on layouts where AltGr
    // reports Ctrl and Alt together or `AltGraph`.
    assert!(is_chord(true, false, false), "plain Ctrl is a chord");
    assert!(is_chord(false, true, false), "plain Meta is a chord");
    assert!(is_chord(false, true, true), "Meta with Alt is still a chord");
    assert!(!is_chord(false, false, false), "no modifier is not a chord");
    assert!(!is_chord(false, false, true), "Alt or AltGraph alone is not a chord");
    assert!(!is_chord(true, false, true), "Ctrl with Alt or AltGraph (AltGr) is not a chord");

    assert_eq!(typed("@", false, is_chord(true, false, true)), Some(String::from("@")));
    assert_eq!(typed("{", false, is_chord(true, false, true)), Some(String::from("{")));
    assert_eq!(typed("c", false, is_chord(true, false, false)), None);
}

#[test]
fn browser_defaults_are_prevented_for_canvas_navigation_keys_unless_composing_or_in_a_browser_chord() {
    // Catches Tab moving focus off the canvas, Space/arrows/PageUp/PageDown/Home/End scrolling the page,
    // Backspace/slash/apostrophe triggering browser navigation or quick-find, or preventDefault interfering with
    // IME composition, browser shortcut chords (Ctrl/Meta/Alt), or function keys.
    let plain = Modifiers::default();
    let ctrl = Modifiers { ctrl: true, ..plain };
    let meta = Modifiers { meta: true, ..plain };
    let alt = Modifiers { alt: Alt::of(true, false), ..plain };
    let alt_gr = Modifiers { ctrl: true, alt: Alt::of(true, false), ..plain };
    let alt_graph = Modifiers { alt: Alt::of(false, true), ..plain };
    assert_eq!(Alt::of(false, false), Alt::None);
    assert_eq!(Alt::of(true, true), Alt::Graph);

    for key in [
        "Tab",
        " ",
        "ArrowUp",
        "ArrowDown",
        "ArrowLeft",
        "ArrowRight",
        "PageUp",
        "PageDown",
        "Home",
        "End",
        "Backspace",
        "/",
        "'",
    ] {
        assert!(prevents_default(key, false, plain.is_browser_chord()), "{key} prevents default on focused canvas");
        assert!(!prevents_default(key, true, plain.is_browser_chord()), "{key} keeps default while IME composes");
        assert!(!prevents_default(key, false, ctrl.is_browser_chord()), "Ctrl+{key} keeps browser shortcut");
        assert!(!prevents_default(key, false, meta.is_browser_chord()), "Meta+{key} keeps browser shortcut");
        assert!(!prevents_default(key, false, alt.is_browser_chord()), "Alt+{key} keeps browser shortcut");
    }

    for key in ["w", "`", "Enter", "Escape", "F5", "F11", "F12"] {
        assert!(!prevents_default(key, false, plain.is_browser_chord()), "{key} leaves default untouched");
    }

    assert!(!alt_gr.is_browser_chord(), "AltGr (Ctrl+Alt) is not a browser chord");
    assert!(!alt_graph.is_browser_chord(), "AltGraph is not a browser chord");
    assert!(!alt_gr.is_typing_chord(), "AltGr types characters");
    assert!(!alt_graph.is_typing_chord(), "AltGraph types characters");
    assert!(alt.is_browser_chord(), "plain Alt is a browser chord");
    assert!(!alt.is_typing_chord(), "plain Alt does not block typed characters");
    assert!(prevents_default("/", false, alt_gr.is_browser_chord()), "AltGr+/ still prevents quick-find");
}
