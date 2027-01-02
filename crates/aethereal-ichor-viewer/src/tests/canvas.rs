//! The canvas in a screen, driven by the mail a window's pointer sends one.

use super::booth::{Showing, canvas};
use crate::camera::OrbitCamera;
use aethereal_math::Vec2;
use aethereal_render::frame::Size;
use aethereal_substrate::harness::Unheard;
use aethereal_window::{Button, Over, Pointed, PointerEvent};

/// Where the drags begin, in the screen.
const FROM: Vec2 = Vec2::new(700.0, 300.0);

/// Has the pointer do `events` on the canvas, one after another, and answers with the camera it leaves.
fn point(showing: &mut Showing, events: &[PointerEvent]) -> Result<OrbitCamera, Unheard> {
    let window = showing.studio.harness.host().kept().window();
    for event in events {
        let entry = showing.studio.harness.state(showing.pane)?.ui.hit_entry(&canvas());
        let entry = entry.unwrap_or_else(|| panic!("the pointer reaches the canvas"));
        showing.studio.harness.tell(showing.pane, &Pointed { window, entry, event: *event })?;
        showing.studio.harness.settle();
    }

    Ok(*showing.state()?.camera())
}

const fn down(button: Button) -> PointerEvent {
    PointerEvent::PointerDown { x: FROM.x, y: FROM.y, button }
}

const fn moved(by: Vec2) -> PointerEvent {
    PointerEvent::PointerMoved { x: FROM.x + by.x, y: FROM.y + by.y }
}

const fn up(button: Button) -> PointerEvent {
    PointerEvent::PointerUp { x: FROM.x, y: FROM.y, button, over: Over::Nothing }
}

#[test]
fn each_button_drags_its_own_way_until_it_comes_up() -> Result<(), Unheard> {
    // Catches a button that does another's work, a move that counts the whole drag again, a camera that still follows
    // the pointer once it is let go, and a second button that takes a drag over or ends it.
    let mut showing = Showing::open()?;
    let start = *showing.state()?.camera();
    let across = Vec2::new(40.0, 10.0);

    let turned = point(&mut showing, &[down(Button::Main), moved(across)])?;
    assert_ne!(turned.yaw_radians(), start.yaw_radians());
    assert_eq!(turned.target(), start.target());
    let twice = point(&mut showing, &[moved(across + across)])?;
    let (first, second) = (turned.yaw_radians() - start.yaw_radians(), twice.yaw_radians() - turned.yaw_radians());
    assert!((first - second).abs() < 1.0e-5, "{first} and then {second}");

    let still = point(&mut showing, &[down(Button::Secondary), up(Button::Secondary)])?;
    assert_eq!(still, twice);
    let held = point(&mut showing, &[moved(Vec2::ZERO)])?;
    assert_ne!(held, twice, "the main button still holds it");
    let released = point(&mut showing, &[up(Button::Main), moved(across)])?;
    assert_eq!(released, held);

    for button in [Button::Secondary, Button::Middle] {
        let before = *showing.state()?.camera();
        let panned = point(&mut showing, &[down(button), moved(Vec2::ZERO), moved(across), up(button)])?;
        assert_ne!(panned.target(), before.target(), "{button:?}");
        assert_eq!(panned.yaw_radians(), before.yaw_radians(), "{button:?}");
    }

    Ok(())
}

#[test]
fn a_wheel_turned_away_goes_nearer() -> Result<(), Unheard> {
    // Catches a wheel that zooms the wrong way, and one whose single violent turn goes all the way.
    let wheel = |delta_y| PointerEvent::Wheel { x: FROM.x, y: FROM.y, delta_x: 0.0, delta_y };
    let mut showing = Showing::open()?;
    let start = showing.state()?.camera().distance_meters();
    let nearer = point(&mut showing, &[wheel(-40.0)])?.distance_meters();
    assert!((nearer * 1.1 - start).abs() < 1.0e-3, "{start} to {nearer}");

    let farther = point(&mut showing, &[wheel(1.0e6)])?;
    assert!(farther.distance_meters() > start);
    assert!(farther.distance_meters() < farther.distance_bounds_meters().1);

    Ok(())
}

#[test]
fn a_canvas_laid_out_anew_is_told_once() -> Result<(), Unheard> {
    // Catches a size read in logical pixels or with the canvas's surroundings, one asked for again every frame, which has
    // the stage make a frame every frame, and a picture left at its old size.
    let mut showing = Showing::open()?;
    let laid = showing.canvas()?;
    let opened = showing.state()?.canvas_size();
    let asked = Vec2::new(asked_pixels(opened.width), asked_pixels(opened.height));
    let apart = laid.content.size() - asked;
    assert!(apart.x.abs() <= 0.5 && apart.y.abs() <= 0.5, "{opened:?} for {:?}", laid.content);
    assert_eq!(showing.picture_size()?, opened);

    let asked = resizes(&mut showing);
    assert_eq!(asked, 0, "nothing was laid out anew");

    showing.resize(900, 600)?;
    let narrower = showing.state()?.canvas_size();
    assert!(narrower.width < opened.width && narrower.height < opened.height, "{narrower:?}");
    assert_eq!(showing.picture_size()?, narrower);

    Ok(())
}

#[expect(clippy::cast_precision_loss, reason = "a canvas's sides are small")]
const fn asked_pixels(side: u32) -> f32 {
    side as f32
}

/// How many sizes the stage is asked for in some frames in which nothing changes.
fn resizes(showing: &mut Showing) -> usize {
    use aethereal_ichor_render::Resize;
    use aethereal_substrate::harness::Handed;

    let _ = showing.studio.turned();
    showing.settle();
    let turned = showing.studio.turned();
    let sizes = turned.iter().filter_map(|turned| match &turned.handed {
        Handed::Mail(mail) => mail.read::<Resize>().ok().flatten(),
        _ => None,
    });

    sizes.map(|resize| resize.size).filter(|size: &Size| size.width > 0).count()
}

#[test]
fn viewport_canvas_uv_at_subtracts_toolbar_and_drawer_origin_and_rejects_outside_points() {
    // Catches pin coordinates using raw stage origin instead of the laid-out 3D canvas rect (toolbar/drawer offsets).
    use crate::{ViewerState, Viewport};
    use aethereal_ichor_render::EntityId;
    use aethereal_math::{Rect2, Vec2};

    let mut viewport = Viewport::new(ViewerState::new(EntityId(1)));
    assert_eq!(viewport.canvas_uv_at(Vec2::new(200.0, 150.0)), None);

    // Simulate a left drawer (240px wide) and top toolbar (44px tall) around an 800x500 canvas.
    let canvas = Rect2 { min: Vec2::new(240.0, 44.0), max: Vec2::new(1040.0, 544.0) };
    viewport.state_mut().set_canvas_rect(canvas);

    // Clicks on the top toolbar or left drawer are rejected.
    assert_eq!(viewport.canvas_uv_at(Vec2::new(500.0, 20.0)), None);
    assert_eq!(viewport.canvas_uv_at(Vec2::new(120.0, 300.0)), None);
    assert_eq!(viewport.canvas_uv_at(Vec2::new(1050.0, 300.0)), None);
    assert_eq!(viewport.canvas_uv_at(Vec2::new(500.0, 560.0)), None);

    // Top-left, center, and bottom-right of the 3D canvas map cleanly to (0, 0), (0.5, 0.5), and (1, 1).
    let top_left = viewport.canvas_uv_at(Vec2::new(240.0, 44.0)).expect("top-left inside");
    assert!((top_left - Vec2::ZERO).length() < 1e-6);

    let center = viewport.canvas_uv_at(Vec2::new(640.0, 294.0)).expect("center inside");
    assert!((center - Vec2::new(0.5, 0.5)).length() < 1e-6);

    let bottom_right = viewport.canvas_uv_at(Vec2::new(1040.0, 544.0)).expect("bottom-right inside");
    assert!((bottom_right - Vec2::ONE).length() < 1e-6);
}
