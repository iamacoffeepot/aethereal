//! The stage drawn into a texture, for whoever places its picture in one of theirs.

use super::figure;
use crate::desk::{HEIGHT, Picture, Studio, WIDTH, draws};
use crate::performer::{Cue, Performer, Restage};
use crate::{Entered, EntityId, Medium, Output, Resize, SceneBindings, Share, Shared, Stage};
use aethereal_actor::{ActorRef, Actors, Answered, Render};
use aethereal_data::{Decode, Kind, KindId};
use aethereal_ichor_rig::Intent;
use aethereal_math::Vec3;
use aethereal_render::Release;
use aethereal_render::bundle::{BundleOutput, Bundled};
use aethereal_render::draw_list::DrawList;
use aethereal_render::frame::{CreateFrame, Frame, Framed, Size};
use aethereal_render::texture::{TextureFormat, TextureId};
use aethereal_substrate::harness::{Asked, Handed, Turned, Unheard};
use core::time::Duration;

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

/// A sixtieth of a second.
const FRAME: Duration = Duration::from_micros(16_667);

/// A small pane, and one of another shape.
const SMALL: Size = Size { width: 160, height: 120 };
const WIDE: Size = Size { width: 320, height: 180 };

fn pixels(size: Size) -> usize {
    (size.width * size.height) as usize
}

/// Asks `studio`'s stage for `size`, and runs no cycle.
fn ask_for(studio: &mut Studio, size: Size) -> Result<Asked<Output>, Unheard> {
    let stage = studio.harness.root::<Stage>();
    studio.harness.ask(stage, &Resize { size })
}

/// What `studio`'s stage answers when asked for `size`.
fn resize(studio: &mut Studio, size: Size) -> Result<Output, Unheard> {
    let asked = ask_for(studio, size)?;
    heard(studio, asked)
}

fn heard(studio: &mut Studio, asked: Asked<Output>) -> Result<Output, Unheard> {
    match studio.hear(asked)? {
        Answered::Yes(output) => Ok(output),
        Answered::No(why) => panic!("the stage answers: {why:?}"),
    }
}

/// The `K` that `turned` was handed, where it was handed one.
fn handed<K: Kind + Decode<Actors>>(turned: &Turned) -> Option<K> {
    match &turned.handed {
        Handed::Mail(mail) => mail.read().ok().flatten(),
        _ => None,
    }
}

/// How many frames and placements are made in `turns` and not let go of there.
fn kept(turns: &[Turned]) -> (usize, usize) {
    let (mut frames, mut placements) = (Vec::new(), Vec::new());
    for turned in turns {
        if let Some(Framed::Texture { frame, .. }) = handed(turned) {
            frames.push(frame);
        }
        if let Some(Bundled::Made(made)) = handed(turned) {
            placements.extend(made.outputs().iter().filter_map(|output| match output {
                BundleOutput::Placement(placement) => Some(*placement),
                _ => None,
            }));
        }
        match handed(turned) {
            Some(Release::Frame(released)) => frames.retain(|frame| *frame != released),
            Some(Release::Placement(released)) => placements.retain(|placement| *placement != released),
            _ => {}
        }
    }

    (frames.len(), placements.len())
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
    let Answered::Yes(Shared::Shared(SceneBindings { frame, .. })) = hidden.hear(asked)? else {
        panic!("the stage shares what it is lit by");
    };
    assert!(matches!(frame, Frame::Texture(_)), "{frame:?}");
    let texture = output(&mut hidden)?;
    assert!(texture.is_some(), "offscreen stage exposes its output texture");

    let mut shown = Studio::open()?;
    let window = shown.harness.host().kept().window();
    assert_eq!(shown.output()?, Answered::Yes(Output::Window(window)));

    let mut dark = Studio::offscreen(Size { width: 0, height: HEIGHT }, TextureFormat::Rgba8Srgb)?;
    assert_eq!(dark.output()?, Answered::Yes(Output::Renderer));

    Ok(())
}

#[test]
fn a_texture_resized_shows_what_a_stage_begun_at_that_size_does() -> Result<(), Unheard> {
    // Catches performers left joined to the last frame, a camera of the last shape, targets of the last size, an
    // `OutputTexture` that hands out a texture let go of, and a frame or a placement never let go of.
    if !draws() {
        return Ok(());
    }
    let mut resized = Studio::offscreen(SMALL, TextureFormat::Rgba8Srgb)?;
    enter(&mut resized)?;
    let Some(first) = output(&mut resized)? else {
        panic!("a stage in a texture hands it out");
    };
    let small = resized.picture_in(first)?;
    assert_eq!(small.0.len(), pixels(SMALL));
    assert!(!is_blank(&small), "the figure shows before");

    let Some(second) = resize(&mut resized, WIDE)?.texture() else {
        panic!("the renderer makes the new size");
    };
    assert_ne!(second, first);
    assert_eq!(output(&mut resized)?, Some(second));
    let wide = resized.picture_in(second)?;
    assert_eq!(wide.0.len(), pixels(WIDE));
    assert!(!is_blank(&wide), "the figure shows after");

    let mut begun = Studio::offscreen(WIDE, TextureFormat::Rgba8Srgb)?;
    enter(&mut begun)?;
    let Some(texture) = output(&mut begun)? else {
        panic!("a stage in a texture hands it out");
    };
    // As many frames pass here, so that the figure stands as she does there.
    begun.picture_in(texture)?;
    output(&mut begun)?;
    output(&mut begun)?;
    let apart = begun.picture_in(texture)?.most_apart(&wide);
    assert!(apart.is_some_and(|(most, _)| most <= 1), "{apart:?}");

    assert_eq!(kept(&resized.turned()), kept(&begun.turned()));

    Ok(())
}

#[test]
fn a_paused_stage_is_resized_and_nobody_in_it_moves() -> Result<(), Unheard> {
    // Catches a swap that waits for the stage's own time to pass, whose asker is never answered, and one that moves her
    // on by the engine's time or draws her in the last frame's shape.
    let mut resized = Studio::offscreen(SMALL, TextureFormat::Rgba8Srgb)?;
    let mut begun = Studio::offscreen(WIDE, TextureFormat::Rgba8Srgb)?;
    for studio in [&mut resized, &mut begun] {
        enter(studio)?;
        studio.direct(1, Intent { velocity: Vec3::X, facing: Vec3::X, ..Intent::REST })?;
        (0..30).for_each(|_| studio.pass(FRAME));
        studio.pace(0.0)?;
        studio.pass(FRAME);
    }
    let first = output(&mut resized)?;
    let before = resized.stage()?.scene.footprints.clone();
    assert_eq!(before.len(), 1, "she stands there, a step half taken");

    let second = resize(&mut resized, WIDE)?.texture();
    assert!(second.is_some() && second != first);
    assert_eq!(output(&mut resized)?, second);
    let scene = &resized.stage()?.scene;
    assert_eq!((scene.width, scene.height), (WIDE.width, WIDE.height));
    assert_eq!(scene.footprints, before);

    if draws() {
        let (Some(second), Some(texture)) = (second, output(&mut begun)?) else {
            panic!("a stage in a texture hands it out");
        };
        let wide = resized.picture_in(second)?;
        assert_eq!(wide.0.len(), pixels(WIDE));
        assert!(!is_blank(&wide), "she is drawn in the new frame");
        let apart = begun.picture_in(texture)?.most_apart(&wide);
        assert!(apart.is_some_and(|(most, _)| most <= 1), "as a stage of that size paused there: {apart:?}");
    }

    resized.pace(1.0)?;
    (0..10).for_each(|_| resized.pass(FRAME));
    assert_ne!(resized.stage()?.scene.footprints, before, "she walks on");

    Ok(())
}

#[test]
fn no_frame_falls_inside_a_resize() -> Result<(), Unheard> {
    // Catches a new frame drawn before every performer lists what it placed there, which shows as a flash of bare paper,
    // and a last frame let go of a `Render` before the new is drawn.
    let mut studio = Studio::offscreen(SMALL, TextureFormat::Rgba8Srgb)?;
    enter(&mut studio)?;
    let ground = studio.lay(&figure::slope(0.0), &figure::plain(Medium::Stone))?;
    assert_eq!(ground, Answered::Yes(crate::Grounded::Set));
    drop(studio.turned());
    assert!(resize(&mut studio, WIDE)?.texture().is_some());

    let turns = studio.turned();
    let at = |is: fn(&Turned) -> bool| (0..turns.len()).filter(|at| is(&turns[*at])).collect::<Vec<_>>();
    let cued = at(|turned| handed::<Cue>(turned) == Some(Cue::Swap));
    let listed = at(|turned| matches!(&turned.handed, Handed::Mail(mail) if mail.kind() == KindId::of::<DrawList>()));
    let freed = at(|turned| matches!(handed(turned), Some(Release::Frame(_) | Release::Placement(_))));
    assert_eq!((cued.len(), listed.len()), (2, 2), "she and the ground are each told once, and each list once");

    let changes = || cued.iter().chain(&listed).chain(&freed).copied();
    let (Some(from), Some(until)) = (changes().min(), changes().max()) else {
        panic!("the frame is swapped");
    };
    let rendered = at(|turned| handed::<Render>(turned).is_some());
    assert_eq!(rendered.into_iter().filter(|at| (from..until).contains(at)).count(), 0);

    Ok(())
}

#[test]
fn a_size_a_performer_cannot_be_placed_at_is_given_up_whole() -> Result<(), Unheard> {
    // Catches an asker never answered when a performer gives up the new frame, that frame or a placement in it never let
    // go of, and a stage or a performer that can move to no other after.
    let mut studio = Studio::offscreen(SMALL, TextureFormat::Rgba8Srgb)?;
    enter(&mut studio)?;
    let first = output(&mut studio)?;
    let mut turns = studio.turned();
    let stood = kept(&turns);

    let asked = ask_for(&mut studio, WIDE)?;
    let restaged = |turned: &Turned| handed::<Restage>(turned).map(|_| ActorRef::<Performer>::found(turned.actor));
    let performer = loop {
        let stepped = studio.harness.step_turns();
        assert!(!stepped.is_empty(), "she is asked to move before the stage has nothing left to do");
        let found = stepped.iter().find_map(restaged);
        turns.extend(stepped);
        if let Some(performer) = found {
            break performer;
        }
    };
    // As when the renderer refuses her a placement, which it does for none that the stage asks for.
    studio.harness.tell(performer, &Cue::Strike)?;
    assert_eq!(heard(&mut studio, asked)?, Output::Renderer);
    assert_eq!(output(&mut studio)?, first);
    turns.extend(studio.turned());
    assert_eq!(kept(&turns), stood);

    let after = resize(&mut studio, WIDE)?.texture();
    assert!(after.is_some() && after != first);
    turns.extend(studio.turned());
    assert_eq!(kept(&turns), stood);

    Ok(())
}

#[test]
fn sizes_asked_for_at_once_settle_at_the_last() -> Result<(), Unheard> {
    // Catches a size made for each asker, a first frame orphaned as a later size takes its place, an asker between never
    // answered, and a size asked for again after another that is taken for the one between.
    let mut studio = Studio::offscreen(SMALL, TextureFormat::Rgba8Srgb)?;
    enter(&mut studio)?;
    let before = studio.turned();
    let sizes = [(200, 120), (240, 140), (280, 160), (320, 180)].map(|(width, height)| Size { width, height });
    let mut asked = Vec::new();
    for size in sizes {
        asked.push(ask_for(&mut studio, size)?);
    }
    let mut answers = Vec::new();
    for asked in asked {
        answers.push(heard(&mut studio, asked)?);
    }
    let last = output(&mut studio)?.map(Output::Texture);
    assert_eq!(answers.last().copied(), last);
    assert!(answers.iter().all(|answer| answer.texture().is_some()), "{answers:?}");

    let after = studio.turned();
    let made = after.iter().filter(|turned| handed::<CreateFrame>(turned).is_some()).count();
    assert!(made < sizes.len(), "{made} frames for {} sizes", sizes.len());
    let (stood, all) = (kept(&before), kept(&before.into_iter().chain(after).collect::<Vec<_>>()));
    assert_eq!(all, stood);

    let scene = &studio.stage()?.scene;
    assert_eq!((scene.width, scene.height), (WIDE.width, WIDE.height));

    // Back to where it was while another size is made: the texture is of that size again, and not of the other's.
    let (away, back) = (ask_for(&mut studio, SMALL)?, ask_for(&mut studio, WIDE)?);
    let (away, back) = (heard(&mut studio, away)?, heard(&mut studio, back)?);
    assert!(away.texture().is_some());
    assert_eq!(output(&mut studio)?, back.texture());
    let scene = &studio.stage()?.scene;
    assert_eq!((scene.width, scene.height), (WIDE.width, WIDE.height));

    Ok(())
}

#[test]
fn who_enters_as_a_pane_is_dragged_is_drawn() -> Result<(), Unheard> {
    // Catches one placed again for each size and swapped in at none, one that comes as the frame is swapped and joins
    // the last, and a resize that waits for ever on one that left.
    let mut studio = Studio::offscreen(SMALL, TextureFormat::Rgba8Srgb)?;
    enter(&mut studio)?;
    let ball = studio.character(&figure::ball(0.2), &figure::still(), &figure::plain(Medium::Stone))?;
    let entered = studio.ask_to_enter(2, Vec3::Y, 0.0, ball)?;
    let mut asked = Vec::new();
    for step in 1..=16 {
        asked.push(ask_for(&mut studio, Size { width: 160 + step * 4, height: 120 })?);
        studio.cycle(FRAME);
    }
    // No cycle more than those of the drag.
    assert_eq!(studio.harness.answer(entered)?, Answered::Yes(Entered::Entered(EntityId(2))));

    asked.push(ask_for(&mut studio, WIDE)?);
    studio.leave(2)?;
    for asked in asked {
        assert!(heard(&mut studio, asked)?.texture().is_some());
    }
    let turns = studio.turned();
    let mut still = Studio::offscreen(WIDE, TextureFormat::Rgba8Srgb)?;
    enter(&mut still)?;
    assert_eq!(kept(&turns).0, kept(&still.turned()).0);

    Ok(())
}

#[test]
fn a_size_it_has_or_cannot_have_leaves_the_texture_as_it_was() -> Result<(), Unheard> {
    // Catches a frame made again for the size it has, a stage gone dark or changed at a size refused, and a good size
    // refused with the bad one asked for before it.
    let mut studio = Studio::offscreen(SMALL, TextureFormat::Rgba8Srgb)?;
    enter(&mut studio)?;
    let first = output(&mut studio)?;
    assert!(first.is_some());
    drop(studio.turned());

    assert_eq!(resize(&mut studio, SMALL)?.texture(), first);
    let bare = [Size { width: 0, height: 120 }, Size { width: 160, height: 0 }];
    for size in bare {
        assert_eq!(resize(&mut studio, size)?, Output::Renderer);
    }
    assert!(studio.turned().iter().all(|turned| handed::<CreateFrame>(turned).is_none()), "nothing is made");

    let huge = Size { width: 1 << 20, height: 120 };
    assert_eq!(resize(&mut studio, huge)?, Output::Renderer);
    assert_eq!(output(&mut studio)?, first);
    let scene = &studio.stage()?.scene;
    assert_eq!((scene.width, scene.height), (SMALL.width, SMALL.height));
    if draws() {
        let Some(texture) = first else {
            panic!("a stage in a texture hands it out");
        };
        assert!(!is_blank(&studio.picture_in(texture)?), "she is still drawn there");
    }

    let (refused, made) = (ask_for(&mut studio, huge)?, ask_for(&mut studio, WIDE)?);
    assert_eq!(heard(&mut studio, refused)?, Output::Renderer);
    let made = heard(&mut studio, made)?.texture();
    assert!(made.is_some() && made != first);
    assert_eq!(output(&mut studio)?, made);

    Ok(())
}

#[test]
fn a_stage_on_a_window_answers_a_resize_with_the_window() -> Result<(), Unheard> {
    // Catches a window's stage that takes a size of its own, or leaves its asker waiting.
    let mut shown = Studio::open()?;
    let window = shown.harness.host().kept().window();
    for size in [WIDE, Size { width: 0, height: 0 }] {
        assert_eq!(resize(&mut shown, size)?, Output::Window(window));
    }
    let scene = &shown.stage()?.scene;
    assert_ne!((scene.width, scene.height), (WIDE.width, WIDE.height));

    Ok(())
}

#[test]
fn live_stages_share_one_casts_and_scratch_set_and_release_them_when_paused() -> Result<(), Unheard> {
    // Catches folding `Casts` into `main_frame` or pooling transient targets in `ScratchPool` failing to share 1x
    // shadow + scratch VRAM across concurrent stages, or failing to reclaim scratch VRAM back to 0 B when all stages
    // pause and go idle.
    use super::closing::counted;
    use super::spawned::{OWNED, hung};
    use crate::{StageConfig, StageTarget, StorybookMood};

    let config = || StageConfig {
        target: StageTarget::Texture { size: SMALL, format: TextureFormat::Rgba8Srgb },
        mood: StorybookMood::default(),
        look: crate::Look::default(),
        baker: OWNED,
    };
    let output_bytes = u64::from(SMALL.width) * u64::from(SMALL.height) * 4;
    let casts_bytes = 2048_u64 * 2048_u64 * 4;

    let (mut empty, _) = hung(Vec::new())?;
    let bare_active = counted(&mut empty)?.memory.targets_bytes;
    for _ in 0..65 {
        empty.cycle(FRAME);
    }
    let bare_idle = counted(&mut empty)?.memory.targets_bytes;

    let (mut one, stages_one) = hung(vec![config()])?;
    super::spawned::enter(&mut one, stages_one[0])?;
    let one_active = counted(&mut one)?.memory.targets_bytes;

    let (mut four, stages_four) = hung(vec![config(), config(), config(), config()])?;
    for &stage in &stages_four {
        super::spawned::enter(&mut four, stage)?;
    }
    let four_active = counted(&mut four)?.memory.targets_bytes;

    assert!(
        one_active >= bare_active + casts_bytes + output_bytes,
        "one live stage allocates casts + scratch + output: one={one_active}, bare={bare_active}",
    );
    assert_eq!(
        four_active,
        one_active + output_bytes * 3,
        "four concurrent stages share 1x casts + 1x scratch VRAM and add only 3 output textures",
    );

    // Pause all four stages (time_scale = 0 -> settles after one draw and pauses offscreen frames) and advance past
    // the 60-cycle scratch idle TTL: scratch + shadow map drop to 0 B, leaving only the four frozen output textures.
    for stage in stages_four {
        four.harness.tell(stage, &crate::SetTimeScale { scale: 0.0 })?;
    }
    for _ in 0..65 {
        four.cycle(FRAME);
    }
    let four_paused = counted(&mut four)?.memory.targets_bytes;
    assert_eq!(
        four_paused,
        bare_idle + output_bytes * 4,
        "pausing all four stages drops shared casts + scratch VRAM to 0 B, keeping only the four frozen output textures",
    );

    Ok(())
}
