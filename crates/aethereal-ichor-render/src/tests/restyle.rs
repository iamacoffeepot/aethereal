//! Zero-bake slot-granular live reload and [`Restyle`] on [`Stage`] and [`Performer`].

use super::figure;
use super::media::plain;
use crate::desk::{Easel, HEIGHT, Studio, WIDTH, draws, pixel};
use crate::{
    Character, CharacterRefused, Entered, EntityId, Grounded, Likeness, Look, Material, Medium, Opens, Prop, Replaced,
    RestyleTarget, Restyled, SetBaker, SlotChange, Stage, StageSettings, StorybookMood,
};
use aethereal_actor::{ActorRef, Answered, Fault, Held, Prepare, Render, Reply, Tick, Turn, actor};
use aethereal_data::{Bound, Kind, KindId, Plain};
use aethereal_ichor_mesh::{Bake, BakeGround, BakeRefused, Baked, Baker, BakerConfig, Detail, Pace};
use aethereal_ichor_rig::{GazeJoint, RigSpec};
use aethereal_ichor_sdf::{BoneId, MaterialId};
use aethereal_math::Vec3;
use aethereal_render::Renderer;
use aethereal_render::bundle::CreateBundle;
use aethereal_render::frame::Size;
use aethereal_render::storage::WriteStorage;
use aethereal_render::texture::TextureFormat;
use aethereal_render::uniforms::WriteUniforms;
use aethereal_substrate::harness::{Handed, Turned, Unheard};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_window::Windows;
use core::time::Duration;

const FRAME: Duration = Duration::from_micros(16_667);

/// Counting proxy speaking [`Baking`](aethereal_ichor_mesh::Baking) that records every form and ground bake request
/// before forwarding to the real [`Baker`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.test.spy_bake_id")]
pub struct SpyBakeId {
    id: u64,
}

#[derive(Bound)]
pub struct PendingSpyBake {
    id: u64,
    held: Held<Baked>,
}

#[derive(Bound)]
#[kind(name = "ichor.render.test.counting_baker")]
pub struct CountingBaker {
    inner: ActorRef<Baker>,
    pending: Vec<PendingSpyBake>,
    next_id: u64,
    pub form_bakes: u32,
    pub ground_bakes: u32,
}

#[derive(Debug, Clone, Copy, Bound)]
#[kind(name = "ichor.render.test.counting_baker_config")]
pub struct CountingBakerConfig {
    inner: ActorRef<Baker>,
}

#[actor]
impl CountingBaker {
    fn begin(config: CountingBakerConfig) -> Result<Self, Fault> {
        Ok(Self { inner: config.inner, pending: Vec::new(), next_id: 0, form_bakes: 0, ground_bakes: 0 })
    }

    #[request]
    fn bake(&mut self, bake: Bake, turn: &mut Turn<'_, Self>) -> Result<Reply<Baked>, Fault> {
        self.form_bakes += 1;
        let id = self.next_id;
        self.next_id += 1;
        let (held, later) = turn.hold();
        self.pending.push(PendingSpyBake { id, held });
        turn.to(self.inner).ask(&bake, &SpyBakeId { id })?;
        Ok(Reply::Later(later))
    }

    #[request]
    fn bake_ground(&mut self, bake: BakeGround, turn: &mut Turn<'_, Self>) -> Result<Reply<Baked>, Fault> {
        self.ground_bakes += 1;
        let id = self.next_id;
        self.next_id += 1;
        let (held, later) = turn.hold();
        self.pending.push(PendingSpyBake { id, held });
        turn.to(self.inner).ask(&bake, &SpyBakeId { id })?;
        Ok(Reply::Later(later))
    }

    #[answer]
    fn baked(
        &mut self,
        (answered, SpyBakeId { id }): (Answered<Baked>, SpyBakeId),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(place) = self.pending.iter().position(|pending| pending.id == id) else {
            return Ok(());
        };
        let pending = self.pending.remove(place);
        let reply = match answered {
            Answered::Yes(baked) => baked,
            Answered::No(_) => Baked::Refused(BakeRefused::Interrupted),
        };
        turn.answer(pending.held, &reply)?;
        Ok(())
    }
}

impl<H: Host> Bootstrap<H> for CountingBaker {
    const SECTION: &'static str = "counting_baker";
    type Settings = ();
    type Needs = (ActorRef<Baker>,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (inner,): (ActorRef<Baker>,),
        cx: &mut Bootstrapping<'_, H, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), CountingBakerConfig { inner })?;
        Ok(())
    }
}

fn open_with_spy() -> Result<Studio, Unheard> {
    let stage_settings = StageSettings {
        opens: Opens::Offscreen { size: Size { width: 128, height: 128 }, format: TextureFormat::Rgba8Srgb },
    };
    let baker_settings = BakerConfig { pace: Pace::EachTick, slab_cells: 1 << 22, cache_bytes: 0 };
    let program = Easel::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_engine(Studio::engine())
        .root::<Windows>()
        .root::<Renderer>()
        .root_with::<Baker>(baker_settings)
        .root::<CountingBaker>()
        .root_with::<Stage>(stage_settings)
        .draws::<(Stage,)>();
    let mut studio = Studio::over(program.build().map_err(|error| Unheard::Program(error.to_string()))?)?;
    let stage = studio.harness.root::<Stage>();
    let spy = studio.harness.root::<CountingBaker>();
    studio.harness.tell(stage, &SetBaker { baker: spy.protocol() })?;
    studio.cycle(FRAME);
    Ok(studio)
}

fn spy_counts(studio: &mut Studio) -> (u32, u32) {
    let spy = studio.harness.root::<CountingBaker>();
    let state = studio.harness.state(spy).expect("spy baker runs");
    (state.form_bakes, state.ground_bakes)
}

fn count_mail<K: Kind>(turns: &[Turned]) -> usize {
    turns
        .iter()
        .filter(|turned| matches!(&turned.handed, Handed::Mail(mail) if mail.kind() == KindId::of::<K>()))
        .count()
}

#[test]
fn fast_replace_updates_character_prop_and_ground_with_zero_extra_bakes() -> Result<(), Unheard> {
    // Catches material, likeness, or rig edits unnecessarily invoking the mesh baker, or geometry edits wrongly
    // skipping a rebake.
    let mut studio = open_with_spy()?;

    let ball_form = figure::ball(0.25);
    let red = Material { base: Vec3::new(0.85, 0.15, 0.15), ..plain(Medium::Cloth) };
    let blue = Material { base: Vec3::new(0.15, 0.25, 0.85), ..plain(Medium::Cloth) };
    let tinted = Likeness { skin: crate::Complexion { blush: 0.4, ..Likeness::PLAIN.skin }, ..Likeness::PLAIN };

    // 1. Character enter -> 1 form bake.
    let initial = studio.character(&ball_form, &figure::still(), &[red])?;
    assert_eq!(studio.enter(1, Vec3::Y, initial.clone())?, Answered::Yes(Entered::Entered(EntityId(1))));
    assert_eq!(spy_counts(&mut studio), (1, 0));

    // Replace character with changed materials + likeness (same form/sculpts/detail) -> 0 additional bakes.
    drop(studio.turned());
    let restyled_char = Character { materials: vec![blue], likeness: tinted, ..initial.clone() };
    assert_eq!(studio.replace(1, restyled_char)?, Answered::Yes(Replaced::Replaced(EntityId(1))));
    assert_eq!(spy_counts(&mut studio), (1, 0), "material and likeness change must not invoke baker");
    let turns = studio.turned();
    assert!(count_mail::<WriteStorage>(&turns) >= 1, "material rows storage must be updated in place");
    assert!(count_mail::<WriteUniforms>(&turns) >= 1, "entity likeness uniforms must be updated in place");
    assert_eq!(count_mail::<CreateBundle>(&turns), 0, "no new GPU bundle should be created on fast path");

    // Replace character with changed rig (same form/sculpts/detail) -> 0 additional bakes.
    let alt_rig =
        RigSpec { gaze: vec![GazeJoint { bone: BoneId(0), share: 0.5, lag_nanos: 40_000_000 }], ..figure::still() };
    let rig_changed = Character { rig: studio.document(&alt_rig)?, materials: vec![blue], likeness: tinted, ..initial };
    drop(studio.turned());
    assert_eq!(studio.replace(1, rig_changed)?, Answered::Yes(Replaced::Replaced(EntityId(1))));
    assert_eq!(spy_counts(&mut studio), (1, 0), "rig-only change must not invoke baker");
    let turns = studio.turned();
    assert!(count_mail::<WriteStorage>(&turns) >= 1, "rig swap must write updated palette storage");
    assert_eq!(count_mail::<CreateBundle>(&turns), 0, "rig swap must not recreate GPU bundle");

    // Replace character with changed geometry -> invokes baker (bake_count == 2).
    let slab_form = figure::slab(Vec3::splat(0.2), 0.4);
    let slab_char = Character { likeness: tinted, ..studio.character(&slab_form, &figure::still(), &[blue])? };
    assert_eq!(studio.replace(1, slab_char)?, Answered::Yes(Replaced::Replaced(EntityId(1))));
    assert_eq!(spy_counts(&mut studio), (2, 0), "geometry change must invoke baker");

    // 2. Prop enter -> 3 form bakes; fast replace materials + likeness -> stays at 3 form bakes.
    let prop_initial = studio.prop(&ball_form, &[red])?;
    assert_eq!(studio.enter(2, Vec3::Y, prop_initial.clone())?, Answered::Yes(Entered::Entered(EntityId(2))));
    assert_eq!(spy_counts(&mut studio), (3, 0));

    let prop_recolored = Prop { materials: vec![blue], likeness: tinted, ..prop_initial.clone() };
    assert_eq!(studio.replace(2, prop_recolored)?, Answered::Yes(Replaced::Replaced(EntityId(2))));
    assert_eq!(spy_counts(&mut studio), (3, 0), "prop material/likeness change must not invoke baker");

    // Change prop detail -> invokes baker (bake_count == 4).
    let fine_prop = Prop {
        detail: Detail { cell_meters: 0.03, halvings: 1 },
        materials: vec![blue],
        likeness: tinted,
        ..prop_initial
    };
    assert_eq!(studio.replace(2, fine_prop)?, Answered::Yes(Replaced::Replaced(EntityId(2))));
    assert_eq!(spy_counts(&mut studio), (4, 0), "detail change must invoke baker");

    // 3. Ground SetGround -> 1 ground bake; recolor ground -> stays at 1 ground bake; change terrain -> 2 ground bakes.
    let flat = figure::slope(0.0);
    assert_eq!(studio.lay(&flat, &[red])?, Answered::Yes(Grounded::Set));
    assert_eq!(spy_counts(&mut studio), (4, 1));

    assert_eq!(studio.lay(&flat, &[blue])?, Answered::Yes(Grounded::Set));
    assert_eq!(spy_counts(&mut studio), (4, 1), "ground material-only change must not invoke baker");

    let sloped = figure::slope(0.15);
    assert_eq!(studio.lay(&sloped, &[blue])?, Answered::Yes(Grounded::Set));
    assert_eq!(spy_counts(&mut studio), (4, 2), "terrain geometry change must invoke baker");

    Ok(())
}

#[test]
fn veil_lens_tint_reloads_in_place_while_glass_medium_toggle_falls_back_to_bake() -> Result<(), Unheard> {
    // Catches stale lens uniform tint on glass recolor and missed lens extraction when toggling Medium::Glass on veils.
    let mut studio = open_with_spy()?;

    let form = figure::lens_before_a_ball();
    let rose = Material { base: Vec3::new(0.93, 0.61, 0.72), ..plain(Medium::Glass) };
    let mint = Material { base: Vec3::new(0.61, 0.93, 0.72), ..plain(Medium::Glass) };
    let cloth = plain(Medium::Cloth);
    let skin = plain(Medium::Skin);

    let initial = studio.character(&form, &figure::still(), &[skin, rose])?;
    assert_eq!(studio.enter(1, Vec3::Y, initial.clone())?, Answered::Yes(Entered::Entered(EntityId(1))));
    assert_eq!(spy_counts(&mut studio), (1, 0));

    // Tweaking glass tint color keeps the same Glass slot -> 0 bakes, updates Piece::Entity lens tint.
    drop(studio.turned());
    let recolored = Character { materials: vec![skin, mint], ..initial.clone() };
    assert_eq!(studio.replace(1, recolored)?, Answered::Yes(Replaced::Replaced(EntityId(1))));
    assert_eq!(spy_counts(&mut studio), (1, 0), "glass tint tweak must stay on zero-bake fast path");
    assert!(count_mail::<WriteUniforms>(&studio.turned()) >= 1, "lens tint must update Piece::Entity uniforms");

    // Switching slot 1 from Glass to Cloth on a form with veils changes lens membership -> falls back to full bake.
    let no_glass = Character { materials: vec![skin, cloth], ..initial };
    assert_eq!(studio.replace(1, no_glass)?, Answered::Yes(Replaced::Replaced(EntityId(1))));
    assert_eq!(spy_counts(&mut studio), (2, 0), "toggling Glass medium on a veil part must fall back to full rebuild");

    Ok(())
}

#[test]
fn stage_restyle_handles_applied_capacity_overflow_missing_target_and_validation() -> Result<(), Unheard> {
    // Catches Restyle failing to apply in place, missing capacity overflow fallback, or corrupting a live performer on
    // invalid material/likeness/rig input.
    let mut studio = open_with_spy()?;

    let ball_form = figure::ball(0.25);
    let stone = plain(Medium::Stone);
    let gold = Material { base: Vec3::new(0.9, 0.75, 0.25), ..plain(Medium::Brass) };

    // Missing entity and bare ground both return MissingTarget.
    assert_eq!(
        studio.restyle(RestyleTarget::Entity(EntityId(9)), SlotChange::MaterialRows { materials: vec![gold] })?,
        Answered::Yes(Restyled::MissingTarget)
    );
    assert_eq!(
        studio.restyle(RestyleTarget::Ground, SlotChange::MaterialRows { materials: vec![gold] })?,
        Answered::Yes(Restyled::MissingTarget)
    );

    // Enter a character (1 material slot -> rows_capacity == 1), a prop, and ground.
    let character = studio.character(&ball_form, &figure::still(), &[stone])?;
    assert_eq!(studio.enter(1, Vec3::Y, character)?, Answered::Yes(Entered::Entered(EntityId(1))));

    let prop = studio.prop(&ball_form, &[stone])?;
    assert_eq!(studio.enter(2, Vec3::Y, prop)?, Answered::Yes(Entered::Entered(EntityId(2))));

    assert_eq!(studio.lay(&figure::slope(0.0), &[stone])?, Answered::Yes(Grounded::Set));
    assert_eq!(spy_counts(&mut studio), (2, 1));

    // Valid Restyle on Character (Materials, Rig) -> Applied, 0 extra bakes.
    let blush = Likeness { skin: crate::Complexion { blush: 0.3, ..Likeness::PLAIN.skin }, ..Likeness::PLAIN };
    assert_eq!(
        studio.restyle(
            RestyleTarget::Entity(EntityId(1)),
            SlotChange::Materials { materials: vec![gold], likeness: blush },
        )?,
        Answered::Yes(Restyled::Applied)
    );

    let alt_rig = studio.document(&RigSpec {
        gaze: vec![GazeJoint { bone: BoneId(0), share: 0.25, lag_nanos: 30_000_000 }],
        ..figure::still()
    })?;
    assert_eq!(
        studio.restyle(RestyleTarget::Entity(EntityId(1)), SlotChange::Rig(alt_rig.clone()))?,
        Answered::Yes(Restyled::Applied)
    );

    // Valid Restyle on Ground -> Applied, 0 extra bakes.
    assert_eq!(
        studio.restyle(RestyleTarget::Ground, SlotChange::MaterialRows { materials: vec![gold] })?,
        Answered::Yes(Restyled::Applied)
    );
    assert_eq!(spy_counts(&mut studio), (2, 1));

    // Exceeding allocated storage capacity (2 materials into 1-slot buffer) -> NeedsFullRebuild.
    assert_eq!(
        studio
            .restyle(RestyleTarget::Entity(EntityId(1)), SlotChange::MaterialRows { materials: vec![gold, stone] },)?,
        Answered::Yes(Restyled::NeedsFullRebuild)
    );

    // Sending a Rig slot change to a static Prop -> NeedsFullRebuild.
    assert_eq!(
        studio.restyle(RestyleTarget::Entity(EntityId(2)), SlotChange::Rig(alt_rig))?,
        Answered::Yes(Restyled::NeedsFullRebuild)
    );

    // Invalid material, invalid likeness, and corrupt rig bytes -> Refused without breaking the live performer.
    let bad_material = Material { roughness: 2.0, ..gold };
    assert_eq!(
        studio
            .restyle(RestyleTarget::Entity(EntityId(1)), SlotChange::MaterialRows { materials: vec![bad_material] },)?,
        Answered::Yes(Restyled::Refused(CharacterRefused::Material { material: MaterialId(0) }))
    );

    let bad_likeness = Likeness { skin: crate::Complexion { blush: 2.0, ..Likeness::PLAIN.skin }, ..Likeness::PLAIN };
    assert_eq!(
        studio.restyle(RestyleTarget::Entity(EntityId(1)), SlotChange::Likeness(bad_likeness))?,
        Answered::Yes(Restyled::Refused(CharacterRefused::Likeness))
    );

    let corrupt_rig = studio.harness.put(vec![0xff, 0x00, 0xaa]).expect("blob fits");
    assert_eq!(
        studio.restyle(RestyleTarget::Entity(EntityId(1)), SlotChange::Rig(corrupt_rig))?,
        Answered::Yes(Restyled::Refused(CharacterRefused::Unreadable))
    );

    // Live performer still accepts a valid Restyle afterwards, with 0 extra bakes across the entire test.
    assert_eq!(
        studio.restyle(RestyleTarget::Entity(EntityId(1)), SlotChange::MaterialRows { materials: vec![stone] })?,
        Answered::Yes(Restyled::Applied)
    );
    assert_eq!(spy_counts(&mut studio), (2, 1));

    Ok(())
}

#[test]
fn fast_slot_reload_redraws_a_paused_offscreen_stage_with_new_material_colour() -> Result<(), Unheard> {
    // Catches a paused offscreen stage (Gating::Still) failing to redraw after a zero-bake Replace or Restyle.
    if !draws() {
        return Ok(());
    }
    let size = Size { width: WIDTH, height: HEIGHT };
    let mut studio = Studio::offscreen(size, TextureFormat::Rgba8Srgb)?;
    studio.light(StorybookMood::MorningAtelierPaper)?;
    let Answered::Yes(output) = studio.output()? else {
        panic!("offscreen stage answers output");
    };
    let Some(texture) = output.texture() else {
        panic!("offscreen stage exposes output texture");
    };

    let form = figure::ball(0.35);
    let red = Material { base: Vec3::new(0.85, 0.08, 0.08), ..plain(Medium::Cloth) };
    let green = Material { base: Vec3::new(0.08, 0.80, 0.12), ..plain(Medium::Cloth) };
    let blue = Material { base: Vec3::new(0.08, 0.15, 0.85), ..plain(Medium::Cloth) };

    let initial = studio.prop(&form, &[red])?;
    assert_eq!(studio.enter(1, Vec3::Y, initial.clone())?, Answered::Yes(Entered::Entered(EntityId(1))));

    // Pause the stage and settle it into Gating::Still.
    studio.pace(0.0)?;
    for _ in 0..4 {
        studio.cycle(FRAME);
    }
    let center = pixel(&Look::default(), Vec3::new(0.0, 1.0, 0.35));
    let before = studio.picture_in(texture)?.about(center);
    assert!(before.x > before.y + 40.0 && before.x > before.z + 40.0, "initial red ball: {before:?}");

    // 1. Fast-path Replace while paused -> immediately redraws green.
    let green_prop = Prop { materials: vec![green], ..initial };
    assert_eq!(studio.replace(1, green_prop)?, Answered::Yes(Replaced::Replaced(EntityId(1))));
    let after_replace = studio.picture_in(texture)?.about(center);
    assert!(
        after_replace.y > after_replace.x + 30.0 && after_replace.y > after_replace.z + 30.0,
        "paused stage must redraw green after fast Replace: {after_replace:?}"
    );

    // 2. Direct Stage::Restyle while paused -> immediately redraws blue.
    let restyled =
        studio.restyle(RestyleTarget::Entity(EntityId(1)), SlotChange::MaterialRows { materials: vec![blue] })?;
    assert_eq!(restyled, Answered::Yes(Restyled::Applied));
    let after_restyle = studio.picture_in(texture)?.about(center);
    assert!(
        after_restyle.z > after_restyle.x + 30.0 && after_restyle.z > after_restyle.y + 20.0,
        "paused stage must redraw blue after Restyle: {after_restyle:?}"
    );

    Ok(())
}
