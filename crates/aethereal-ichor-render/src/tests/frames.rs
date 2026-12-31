//! The stage's frames, as the renderer checks them.

use crate::desk::{HEIGHT, Studio, WIDTH};
use crate::stage::{Effects, casts_frame, main_frame};
use aethereal_actor::Answered;
use aethereal_render::effect::{EffectId, Effected, MadeEffect, Reads};
use aethereal_render::frame::{
    CreateFrame, DepthUse, Does, Ends, FrameRefused, Framed, PassRefused, Size, Target, TargetKind,
};
use aethereal_render::shape::{DepthFormat, Samples};
use aethereal_render::texture::TextureFormat;
use aethereal_render::uniforms::{Uniformed, UniformsId};
use aethereal_substrate::harness::Handed;
use aethereal_substrate::harness::Unheard;

/// The effect among `made` that reads `R`: the stage's six each read something else.
fn reading<R: Reads>(made: &[MadeEffect]) -> EffectId<R> {
    made.iter().find_map(EffectId::of).unwrap_or_else(|| panic!("the stage made an effect that reads this"))
}

/// The main frame, drawn with the effects and uniforms the stage was answered with as it began.
fn frame(studio: &mut Studio) -> CreateFrame {
    let (mut effects, mut uniforms): (Vec<MadeEffect>, Vec<UniformsId>) = (Vec::new(), Vec::new());
    for turned in studio.turned() {
        let Handed::Mail(mail) = &turned.handed else {
            continue;
        };
        if let Ok(Some(Effected::Made(made))) = mail.read() {
            effects.push(made);
        }
        if let Ok(Some(Uniformed::Made(id))) = mail.read() {
            uniforms.push(id);
        }
    }
    let effects = Effects {
        inked: reading(&effects),
        glare: reading(&effects),
        soften: reading(&effects),
        glow: reading(&effects),
        halo: reading(&effects),
        compose: reading(&effects),
        // The stage asks for its scene first, and is answered in order.
        scene: uniforms[0],
        across: uniforms[1],
        down: uniforms[2],
        across_wide: uniforms[3],
        down_wide: uniforms[4],
    };
    // The window's main frame is the stage's, and no other's, so this one ends on a texture of the window's format.
    let size = Size { width: WIDTH, height: HEIGHT };
    let ends = Ends::Texture { size, format: TextureFormat::Rgba8Srgb };

    main_frame(ends, &effects).unwrap_or_else(|refused| panic!("it is built: {refused:?}"))
}

fn asked(studio: &mut Studio, frame: &CreateFrame) -> Result<Answered<Framed>, Unheard> {
    let renderer = studio.harness.root::<aethereal_render::Renderer>();
    let asked = studio.harness.ask(renderer, frame)?;
    studio.hear(asked)
}

#[test]
fn both_frames_pass_the_renderers_check() -> Result<(), Unheard> {
    // Catches a target of the wrong size, samples, or format for the effect that reads it.
    let mut studio = Studio::open()?;
    let main = frame(&mut studio);
    let casts = casts_frame().unwrap_or_else(|refused| panic!("it is built: {refused:?}"));
    assert_eq!(casts.ends, Ends::Depth { size: Size { width: 2048, height: 2048 }, format: DepthFormat::Depth32Float });
    assert!(casts.targets.is_empty(), "depth-only shadow map needs no auxiliary colour or depth targets");
    assert!(
        matches!(casts.passes.as_slice(), [pass] if matches!(pass.does, Does::Depth { depth: DepthUse::Write(Target::End), .. })),
        "casts frame writes depth directly to Target::End: {:?}",
        casts.passes
    );
    for frame in [casts, main] {
        let answered = asked(&mut studio, &frame)?;
        assert!(matches!(answered, Answered::Yes(Framed::Texture { .. })), "{answered:?}");
    }

    Ok(())
}

#[test]
fn a_line_that_reads_the_four_sample_depth_is_refused() -> Result<(), Unheard> {
    // Catches a line that finds its owner by the depth the surfaces are drawn with, which no effect can read.
    let mut studio = Studio::open()?;
    let mut main = frame(&mut studio);
    let is_shading_depth = |samples, kind| kind == TargetKind::Depth && samples == Samples::Four;
    let four = main.targets.iter().position(|target| is_shading_depth(target.samples, target.kind));
    let four = four.and_then(|at| u32::try_from(at).ok()).unwrap_or_else(|| panic!("surfaces have a depth"));
    let Does::Effect { reads, .. } = &mut main.passes[2].does else {
        panic!("the third pass inks");
    };
    reads[2] = Target::Texture(four);

    let refused = FrameRefused::Pass { pass: 2, why: PassRefused::ReadsSamples };
    assert_eq!(asked(&mut studio, &main)?, Answered::Yes(Framed::Refused(refused)));

    Ok(())
}
