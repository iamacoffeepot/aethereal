//! The stage drawn into a texture, for whoever places its picture in one of theirs.

use super::figure;
use crate::desk::{HEIGHT, Picture, Studio, WIDTH, draws};
use crate::{Entered, EntityId, Output, SceneBindings, Share, Shared, Stage};
use aethereal_actor::Answered;
use aethereal_math::Vec3;
use aethereal_render::frame::{Frame, Size};
use aethereal_render::texture::{TextureFormat, TextureId};
use aethereal_substrate::harness::Unheard;

/// The easel's own size, so that the two pictures are pixel for pixel of one view.
const PANE: Size = Size { width: WIDTH, height: HEIGHT };

/// The texture `studio`'s stage draws into.
fn output(studio: &mut Studio) -> Result<Option<TextureId>, Unheard> {
    match studio.output()? {
        Answered::Yes(output) => Ok(output.texture()),
        Answered::No(why) => panic!("the stage answers: {why:?}"),
    }
}

/// Enters the figure of the tests at the origin.
fn enter(studio: &mut Studio) -> Result<(), Unheard> {
    let figure = studio.character(&figure::woman(), &figure::walker(), &figure::materials())?;
    let entered = studio.enter(1, Vec3::ZERO, figure)?;
    assert_eq!(entered, Answered::Yes(Entered::Entered(EntityId(1))));

    Ok(())
}

/// Whether every pixel is of one colour.
fn is_blank(picture: &Picture) -> bool {
    picture.0.iter().all(|pixel| *pixel == picture.0[0])
}

#[test]
fn a_stage_in_a_texture_paints_what_a_window_would_and_leaves_the_window_alone() -> Result<(), Unheard> {
    // Catches a pass or a performer that still joins the window's frame, a texture's view of one pixel by one as no
    // window ever told its size, a picture encoded as sRGB twice or never, and a stage that takes the window too.
    if !draws() {
        return Ok(());
    }
    let mut shown = Studio::open()?;
    enter(&mut shown)?;
    let on_window = shown.picture()?;
    assert!(!is_blank(&on_window), "the window shows the figure");

    for format in [TextureFormat::Rgba8Srgb, TextureFormat::Rgba8] {
        let mut hidden = Studio::offscreen(PANE, format)?;
        enter(&mut hidden)?;
        let Some(texture) = output(&mut hidden)? else {
            panic!("a stage in a texture hands it out");
        };
        let in_texture = hidden.picture_in(texture)?;
        let apart = in_texture.most_apart(&on_window);
        assert!(apart.is_some_and(|(most, _)| most <= 1), "{format:?}: {apart:?}");

        assert!(is_blank(&hidden.picture()?), "{format:?}: nothing is drawn on the window");
    }

    Ok(())
}

#[test]
fn a_stage_says_where_it_draws_and_shares_that_frame() -> Result<(), Unheard> {
    // Catches a stage that hands out its shadow's texture for its picture's, dressing sent to join the window's frame
    // of a stage that has none, and an asker left waiting by a stage whose texture the renderer refused.
    let mut hidden = Studio::offscreen(PANE, TextureFormat::Rgba8Srgb)?;
    let stage = hidden.harness.root::<Stage>();
    let asked = hidden.harness.ask(stage, &Share)?;
    let Answered::Yes(Shared::Shared(SceneBindings { frame, casts, .. })) = hidden.hear(asked)? else {
        panic!("the stage shares what it is lit by");
    };
    assert!(matches!(frame, Frame::Texture(_)), "{frame:?}");
    let texture = output(&mut hidden)?;
    assert!(texture.is_some_and(|texture| texture != casts), "{texture:?} beside the shadow's {casts:?}");

    let mut shown = Studio::open()?;
    let window = shown.harness.host().kept().window();
    assert_eq!(shown.output()?, Answered::Yes(Output::Window(window)));

    let mut dark = Studio::offscreen(Size { width: 0, height: HEIGHT }, TextureFormat::Rgba8Srgb)?;
    assert_eq!(dark.output()?, Answered::Yes(Output::Renderer));

    Ok(())
}
