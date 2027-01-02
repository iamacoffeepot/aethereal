//! How the void makes its pipeline, and what it leaves with the renderer when it is refused one or moved onto new code
//! (ADR-0021, ADR-0054): read from the renderer's count of what it holds and from the mail the harness records.

use crate::VoidBackdrop;
use crate::tests::{Bench, program, run};
use aethereal_actor::{ActorRef, Answered};
use aethereal_bloomery_backdrop::Pipeline;
use aethereal_render::Renderer;
use aethereal_render::frame::{Attachment, CreateFrame, DepthUse, Does, Ends, Frame, Framed, PassSpec, Size, Target};
use aethereal_render::pass::Interface;
use aethereal_render::stats::{FrameStats, SubscribeFrameStats, UnsubscribeFrameStats};
use aethereal_render::texture::TextureFormat;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_ui::{PinConfig, PinMode, PinName, Viewport};

/// What the renderer counts of the next cycle, and of all it holds.
fn counted(harness: &mut Harness<Bench>) -> Result<FrameStats, Unheard> {
    let renderer = harness.root::<Renderer>();
    harness.tell(renderer, &SubscribeFrameStats)?;
    run(harness, 1);
    let stats = harness.heard()?;
    harness.tell(renderer, &UnsubscribeFrameStats)?;
    harness.settle();

    Ok(stats)
}

/// A void pinned in `frame` over `viewport`, beside the one the bench draws.
fn pinned(harness: &mut Harness<Bench>, frame: Frame, viewport: Viewport) -> Result<ActorRef<VoidBackdrop>, Unheard> {
    let config = PinConfig { frame, viewport, name: PinName::new("void"), mode: PinMode::Live };
    harness.add_root::<VoidBackdrop>(&1, config)?;

    Ok(harness.keyed(&1))
}

#[test]
fn a_void_refused_partway_leaves_nothing_made() -> Result<(), Unheard> {
    // Catches a refusal partway through the pipeline that leaves what was made before it with the renderer, held until
    // the void ends though nothing draws it: its effect, its uniforms, and the glyph atlas, which it makes apart.
    let mut harness = program()?;
    let renderer = harness.root::<Renderer>();
    let drawn = Does::Draw { into: vec![Attachment::clear(Target::End)], depth: DepthUse::Off, reads: Vec::new() };
    let ends = Ends::Texture { size: Size { width: 64, height: 64 }, format: TextureFormat::Rgba8 };
    let frame = CreateFrame { ends, targets: Vec::new(), passes: vec![PassSpec::of::<Interface>(drawn)] };
    let asked = harness.ask(renderer, &frame)?;
    let Answered::Yes(Framed::Texture { frame, .. }) = harness.answer(asked)? else {
        return Err(Unheard::Program(String::from("the frame the void fills was not made")));
    };
    let bare = counted(&mut harness)?;

    // A quarter of its side is past the longest texture a GPU makes, so the field's frame is refused, after the atlas,
    // the uniforms, and the field's effect are made.
    let void = pinned(&mut harness, Frame::Texture(frame), Viewport::window(1 << 20, 64, 1.0))?;
    run(&mut harness, 2);

    assert!(
        matches!(harness.state(void)?.pipeline(), Pipeline::Unmade { .. }),
        "{:?}",
        harness.state(void)?.pipeline()
    );
    let left = counted(&mut harness)?;
    assert_eq!((left.alive, left.memory), (bare.alive, bare.memory));

    Ok(())
}

/// The void as the guest it ships as, moved onto code made from another recipe.
#[cfg(feature = "bundled")]
mod moving {
    use super::counted;
    use crate::tests::{Bench, run};
    use crate::{StageBus, VoidBackdrop};
    use aethereal_actor::{Answered, Prepare, Render, Services, Tick};
    use aethereal_bloomery_backdrop::RECIPE;
    use aethereal_chassis_headless::guest::Runtime;
    use aethereal_data::{Kind, KindId};
    use aethereal_files::Files;
    use aethereal_library::{BytesPublished, Library, PublishBytes};
    use aethereal_render::uniforms::WriteUniforms;
    use aethereal_render::{Release, Renderer};
    use aethereal_substrate::harness::{Handed, Harness, Steps, Turned, Unheard};
    use aethereal_substrate::{EngineSettings, Host, Inline, InlineBlocking};
    use aethereal_ui::{DefaultPin, Screens};
    use aethereal_window::Windows;
    use std::sync::Arc;

    /// A board that pins the void alone.
    type Board = Screens<(VoidBackdrop,)>;

    /// The board and what it runs on, the void pinned as a guest.
    fn launch() -> Result<Harness<Bench>, Unheard> {
        let settings = EngineSettings { read_limit: 1 << 24, mail_bytes: 0, blob_bytes: 1 << 28, ..Default::default() };
        let program = Bench::program()
            .with_cycle::<(Tick, Prepare, Render)>()
            .with_guests(Arc::new(Runtime::default()))
            .with_engine(settings)
            .root::<Files>()
            .root::<Library>()
            .root::<Windows>()
            .root::<Renderer>()
            .root::<StageBus>()
            .root::<Board>()
            .draws::<(Board,)>();
        let built = program.build().map_err(|error| Unheard::Program(error.to_string()))?;
        let mut harness = Harness::over(built)?;
        Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(Services::none()))));
        Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
        run(&mut harness, 3);

        Ok(harness)
    }

    /// `value` as a module writes a 64-bit constant: signed LEB128.
    fn constant(mut value: i64) -> Vec<u8> {
        let mut bytes = Vec::new();
        loop {
            let low = value.to_le_bytes()[0] & 0x7f;
            value >>= 7;
            let is_last = (value == 0 && low & 0x40 == 0) || (value == -1 && low & 0x40 != 0);
            if is_last {
                bytes.push(low);
                return bytes;
            }
            bytes.push(low | 0x80);
        }
    }

    /// The void's module as code made from another recipe builds it: the lowest bit of each constant that is
    /// [`RECIPE`] the other way, which changes the length of nothing.
    fn of_another_recipe() -> Vec<u8> {
        let mut module = VoidBackdrop::WASM.to_vec();
        let recipe = constant(RECIPE.cast_signed());
        let found = module.windows(recipe.len()).enumerate().filter(|(_, bytes)| *bytes == recipe);
        let places: Vec<usize> = found.map(|(at, _)| at).collect();
        assert!(!places.is_empty(), "the module compares its pipeline with its recipe");
        for at in places {
            module[at] ^= 1;
        }

        module
    }

    /// What the renderer was told over the next `cycles` cycles.
    fn told(harness: &mut Harness<Bench>, cycles: u32) -> Vec<Turned> {
        let renderer = harness.root::<Renderer>().id();
        let mut turns = Vec::new();
        for _ in 0..cycles {
            harness.advance(crate::tests::CYCLE);
            turns.extend(harness.settle_turns());
        }
        turns.retain(|turn| turn.actor.id == renderer);

        turns
    }

    /// How many times `turns` wrote uniforms, as the void does for each step of its ocean once its pipeline is made.
    /// They are told by their kind, as a record holds no blob for what they wrote to be read from.
    fn strokes(turns: &[Turned]) -> usize {
        let wrote = KindId::of::<WriteUniforms>();

        turns.iter().filter(|turn| matches!(&turn.handed, Handed::Mail(mail) if mail.kind() == wrote)).count()
    }

    #[test]
    fn a_void_moved_onto_another_recipe_makes_its_pipeline_again_and_draws_on() -> Result<(), Unheard> {
        // Catches a move that leaves the old pipeline with the renderer beside the new one, and a void that draws
        // nothing after it, as its new pipeline is refused or its answer is not read.
        let mut harness = launch()?;
        let drawing = told(&mut harness, 6);
        assert!(strokes(&drawing) > 0, "the void draws before it moves");
        let before = counted(&mut harness)?;

        let library = harness.root::<Library>();
        let module = harness.put(of_another_recipe())?;
        let published = harness.ask(library, &PublishBytes { modules: vec![module] })?;
        let Answered::Yes(BytesPublished::Published { .. }) = harness.answer(published)? else {
            return Err(Unheard::Program(String::from("the module of another recipe was not published")));
        };
        let remaking = told(&mut harness, 3);

        let moves = Steps::engine(harness.host()).moves();
        let moved = moves.heads.iter().find(|head| head.kind == VoidBackdrop::NAME).map(|head| head.moved);
        assert_eq!(moved, Some(1), "{moves:?}");
        let unplaced = |turn: &&Turned| matches!(turn.read::<Release>(), Ok(Release::Placement(_)));
        assert_eq!(remaking.iter().filter(unplaced).count(), 1, "its last pipeline is let go of");
        assert!(strokes(&told(&mut harness, 6)) > 0, "the void draws on");
        let after = counted(&mut harness)?;
        assert_eq!((after.alive, after.memory), (before.alive, before.memory));

        Ok(())
    }
}
