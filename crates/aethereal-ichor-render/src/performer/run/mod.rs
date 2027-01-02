//! What runs a performer.

mod fineness;
mod fitting;
mod lens;
mod part;
mod restaging;

pub use lens::Lens;
pub use part::MOST_ADVANCED_NANOS;

use super::state::{Act, Fitting, Hanging, Hung, Next, Part, RigDigest, Stitch, Underfoot, Wardrobe};
use super::{
    Advance, Costume, EnrichPick, Floor, Footprint, GroundLaid, Measuring, Perform, Performed, Performer,
    PerformerConfig, Role, Sewing, Vantage,
};
use crate::pick::{
    CutMaterial, EntityHit, Picked, best_cut_label, enrich_ground_hit, layer_name, nearest_posed_bone, part_label_name,
    part_label_property,
};
use crate::{CharacterRefused, EntityId, EntityLights, Material, Restyled, SlotChange, layout};
use aethereal_actor::{Answered, Beginning, Bytes, Fault, Level, Reply, Turn, path};
use aethereal_data::{Str, text};
use aethereal_ichor_mesh::{BakeRefused, Baked};
use aethereal_ichor_rig::{Footing, Ground, Intent, RigSpec};
use aethereal_ichor_sdf::{Heights, Terrain};
use aethereal_math::Vec3;
use aethereal_render::Renderer;
use aethereal_render::bundle::{BundleHandles, Bundled};
use aethereal_render::inspect::{DescribeEntry, DescribedScene, ElementKind, EntryDescribed, InspectProperty};
use core::mem;
use fitting::{AppearanceWrite, glass_material_ids};
use part::{Baking, read, terrain};

impl Ground for Underfoot {
    fn under(&self, foot: Vec3) -> Footing {
        match self {
            Self::Level => Footing::On { height_meters: 0.0, normal: Vec3::Y },
            Self::Terrain(heights) => heights.under(foot),
        }
    }
}

impl Floor {
    /// The ground its bytes hold. They were baked, so they are a terrain, and level ground stands in for none.
    fn read(&self, document: impl FnOnce(&Bytes) -> Option<Terrain>) -> Underfoot {
        match self {
            Self::Level => Underfoot::Level,
            Self::Terrain(terrain) => {
                let heights = document(terrain).and_then(|terrain| Heights::new(&terrain).ok());
                heights.map_or(Underfoot::Level, Underfoot::Terrain)
            }
        }
    }
}

impl Performer {
    pub fn handle_begin(config: &PerformerConfig, turn: &mut Beginning<'_, Self>) -> Self {
        turn.watch(turn.parent());
        let underfoot = config.floor.read(|terrain| read(turn.read(terrain)));

        Self {
            role: config.role,
            studio: config.studio,
            baker: config.baker,
            underfoot,
            vantage: config.vantage,
            intent: Intent::REST,
            spare_nanos: 0,
            act: Act::Offstage,
            next: Next::Nothing,
            hanging: Hanging::Settled,
            fittings: 0,
        }
    }

    pub fn handle_perform(&mut self, perform: Perform, turn: &mut Turn<'_, Self>) -> Result<Reply<Performed>, Fault> {
        self.supersede(turn)?;
        let geometry = perform.costume.geometry_key(turn);
        let rig_digest = perform.costume.rig_digest(turn);
        if matches!(self.hanging, Hanging::Settled) {
            let matches_active = matches!(&self.act, Act::On { geometry: active, .. } if *active == geometry);
            if matches_active {
                if let Some(performed) = self.try_fast_perform(&perform.costume, rig_digest, turn)? {
                    return Ok(Reply::Now(performed));
                }
            }
        }

        let terrain = terrain(&perform.costume);
        let (part, materials, likeness, baking) = match perform.costume.read(self.role, turn) {
            Ok(read) => read,
            Err(refused) => return Ok(Reply::Now(Performed::Refused(refused))),
        };

        let number = self.number();
        let measuring = Measuring { number };
        match baking {
            Baking::Form(bake) => turn.to(self.baker).ask(&bake, &measuring)?,
            Baking::Ground(bake) => turn.to(self.baker).ask(&bake, &measuring)?,
        };
        let (held, later) = turn.hold();
        self.next = Next::Fitting(Box::new(Fitting {
            number,
            held,
            geometry,
            rig_digest,
            part,
            materials,
            likeness,
            terrain: terrain.into_iter().collect(),
            stitch: Stitch::Baking,
            wardrobe: Wardrobe::default(),
        }));

        Ok(Reply::Later(later))
    }

    /// Applies a matching-geometry [`Costume`] directly to live GPU buffers and rig state without invoking the baker.
    /// Returns `Ok(None)` when a full rebuild is required (for example, when veil glass-medium slots changed or
    /// material row capacity is exceeded).
    fn try_fast_perform(
        &mut self,
        costume: &Costume,
        incoming_rig_digest: RigDigest,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Option<Performed>, Fault> {
        let change = match costume {
            Costume::Character(character) => SlotChange::Appearance {
                materials: character.materials.clone(),
                likeness: character.likeness,
                rig: character.rig.clone(),
            },
            Costume::Prop(prop) => SlotChange::Materials { materials: prop.materials.clone(), likeness: prop.likeness },
            Costume::Ground { materials, .. } => SlotChange::MaterialRows { materials: materials.clone() },
        };
        match self.apply_slots(change, incoming_rig_digest, false, turn)? {
            Restyled::Applied => Ok(Some(Performed::Drawn)),
            Restyled::Refused(why) => Ok(Some(Performed::Refused(why))),
            Restyled::NeedsFullRebuild | Restyled::MissingTarget => Ok(None),
        }
    }

    /// Applies an in-place non-geometry slot update directly to the active performer without baking.
    pub fn handle_restyle(&mut self, change: SlotChange, turn: &mut Turn<'_, Self>) -> Result<Restyled, Fault> {
        match (&self.act, &self.next, &self.hanging) {
            (Act::Offstage, Next::Nothing, _) => return Ok(Restyled::MissingTarget),
            (Act::Offstage, Next::Fitting(_), _) => return Ok(Restyled::NeedsFullRebuild),
            (Act::On { .. }, Next::Fitting(_), _) | (Act::On { .. }, _, Hanging::Moving(_)) => {
                return Ok(Restyled::NeedsFullRebuild);
            }
            (Act::On { .. }, Next::Nothing, Hanging::Settled) => {}
        }

        let incoming_rig_digest = match &change {
            SlotChange::Rig(rig) | SlotChange::Appearance { rig, .. } => RigDigest::Rigged(turn.hash(rig)),
            SlotChange::Materials { .. } | SlotChange::MaterialRows { .. } | SlotChange::Likeness(_) => {
                RigDigest::Unrigged
            }
        };
        self.apply_slots(change, incoming_rig_digest, true, turn)
    }

    /// Validates and atomically applies `change` to the active [`Act::On`] state.
    ///
    /// When `check_capacity_first` is `true` (used by `Stage::Restyle`), material slices exceeding allocated storage
    /// capacity report [`Restyled::NeedsFullRebuild`] before count validation; when `false` (used by `Perform`),
    /// invalid counts are refused immediately just as the full bake path would.
    fn apply_slots(
        &mut self,
        change: SlotChange,
        incoming_rig_digest: RigDigest,
        check_capacity_first: bool,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Restyled, Fault> {
        let Act::On { rig_digest, part, wardrobe, .. } = &self.act else {
            return Ok(Restyled::MissingTarget);
        };

        let (incoming_materials, incoming_likeness, incoming_rig) = match change {
            SlotChange::Materials { materials, likeness } => (Some(materials), Some(likeness), None),
            SlotChange::MaterialRows { materials } => (Some(materials), None, None),
            SlotChange::Likeness(likeness) => (None, Some(likeness), None),
            SlotChange::Rig(rig) => (None, None, Some(rig)),
            SlotChange::Appearance { materials, likeness, rig } => (Some(materials), Some(likeness), Some(rig)),
        };

        let mut next_lenses = wardrobe.lenses.clone();
        let mut lenses_changed = false;
        let mut next_glass = None;
        let mut rows_changed = false;
        if let Some(ref materials) = incoming_materials {
            let exceeds_capacity = materials.len() > wardrobe.rows_capacity as usize;
            if check_capacity_first && exceeds_capacity {
                return Ok(Restyled::NeedsFullRebuild);
            }
            if let Err(refused) = Material::check(materials, part.named_materials()) {
                return Ok(Restyled::Refused(refused.into()));
            }
            if exceeds_capacity {
                return Ok(Restyled::NeedsFullRebuild);
            }
            let glass = glass_material_ids(materials);
            if wardrobe.has_veils() && glass != wardrobe.glass_materials {
                return Ok(Restyled::NeedsFullRebuild);
            }
            next_lenses = wardrobe
                .lenses
                .iter()
                .map(|lens| {
                    let tint =
                        materials.get(usize::from(lens.material().0)).map_or(lens.glass(), |material| material.base);
                    if tint != lens.glass() {
                        lenses_changed = true;
                    }
                    lens.with_glass(tint)
                })
                .collect();
            next_glass = Some(glass);
            rows_changed = *materials != wardrobe.materials;
        }

        let target_likeness = match incoming_likeness {
            Some(likeness) => {
                if !likeness.is_sound() {
                    return Ok(Restyled::Refused(CharacterRefused::Likeness));
                }
                likeness
            }
            None => wardrobe.likeness,
        };
        let entity_changed = target_likeness != wardrobe.likeness || lenses_changed;

        let next_rig = if let Some(ref rig_bytes) = incoming_rig {
            match part {
                Part::Character(acting) => {
                    if *rig_digest == incoming_rig_digest {
                        None
                    } else {
                        let Some(spec) = read::<RigSpec>(turn.read(rig_bytes)) else {
                            return Ok(Restyled::Refused(CharacterRefused::Unreadable));
                        };
                        let mut refitted = match acting.rig.refitted(&acting.form, &acting.form, &spec) {
                            Ok(rig) => rig,
                            Err(why) => return Ok(Restyled::Refused(CharacterRefused::Rig(why))),
                        };
                        refitted.replant(&self.underfoot);
                        Some((spec, refitted, incoming_rig_digest))
                    }
                }
                Part::Prop(_) | Part::Ground(_) => return Ok(Restyled::NeedsFullRebuild),
            }
        } else {
            None
        };

        if rows_changed && wardrobe.rows_storage().is_none() {
            return Ok(Restyled::NeedsFullRebuild);
        }
        if entity_changed && wardrobe.entity_uniforms().is_none() {
            return Ok(Restyled::NeedsFullRebuild);
        }

        let rows_blob = if rows_changed {
            let Some(ref materials) = incoming_materials else {
                return Ok(Restyled::NeedsFullRebuild);
            };
            match turn.put(Material::rows(materials)) {
                Ok(bytes) => Some(bytes),
                Err(_) => return Ok(Restyled::Refused(CharacterRefused::Renderer)),
            }
        } else {
            None
        };

        let entity_blob = if entity_changed {
            let entity = match self.role {
                Role::Entity { entity, .. } => entity,
                Role::Ground => EntityId(0),
            };
            let bones = u32::try_from(part.bones()).unwrap_or(u32::MAX);
            match turn.put(layout::entity(entity.0, bones, &target_likeness, &next_lenses)) {
                Ok(bytes) => Some(bytes),
                Err(_) => return Ok(Restyled::Refused(CharacterRefused::Renderer)),
            }
        } else {
            None
        };

        let rig_updated = next_rig.is_some();
        if let Act::On { rig_digest, part, wardrobe, .. } = &mut self.act {
            wardrobe.write_appearance(
                AppearanceWrite {
                    rows: rows_blob,
                    entity: entity_blob,
                    materials: incoming_materials,
                    likeness: incoming_likeness,
                    lenses: lenses_changed.then_some(next_lenses),
                    glass_materials: next_glass,
                },
                turn,
            )?;
            if let Some((spec, refitted, digest)) = next_rig {
                if let Part::Character(acting) = part {
                    acting.spec = spec;
                    acting.rig = refitted;
                }
                *rig_digest = digest;
            }
        }
        if rig_updated {
            self.show(turn)?;
        }

        Ok(Restyled::Applied)
    }

    /// The number of the next fitting, or of the next move to another frame.
    pub const fn number(&mut self) -> u64 {
        let number = self.fittings;
        self.fittings += 1;
        number
    }

    /// Lets go of what was being made, for something newer. A bake still under way is interrupted by the next one asked
    /// for, and what the renderer has yet to answer is released as it comes.
    fn supersede(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drop_fitting(CharacterRefused::Superseded, turn)
    }

    fn drop_fitting(&mut self, why: CharacterRefused, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Next::Fitting(fitting) = mem::replace(&mut self.next, Next::Nothing) {
            fitting.wardrobe.release(turn)?;
            turn.answer(fitting.held, &Performed::Refused(why))?;
        }

        self.tell_restaged(turn)
    }

    pub fn handle_direct(&mut self, intent: Intent) {
        self.intent = intent;
    }

    pub fn handle_vantage(&mut self, vantage: Vantage, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.vantage = vantage;
        self.refine(turn)
    }

    /// Swaps in what is ready, steps the rig, and writes the pose, all in one turn, so that nothing is drawn half
    /// changed (ICDR-0001). None of it waits for time to pass, so who enters a paused stage is seen at once. When no
    /// time passes and nothing is ready to swap, nothing is written so a paused stage stays idle. What is ready in the
    /// stage's next frame waits for that one.
    pub fn handle_advance(&mut self, advance: Advance, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let is_settled = matches!(self.hanging, Hanging::Settled);
        match mem::replace(&mut self.next, Next::Nothing) {
            Next::Fitting(fitting) if is_settled && fitting.stitch == Stitch::Ready => {
                self.swap(*fitting, advance, turn)
            }
            next => {
                self.next = next;
                let is_dynamic = matches!(&self.act, Act::On { part, .. } if part.is_dynamic());
                if advance.delta_nanos == 0 || !is_dynamic {
                    return Ok(());
                }
                self.step(advance);
                self.show(turn)
            }
        }
    }

    /// Swaps in `fitting`, and moves what is drawn then on by `advance`.
    pub fn swap(&mut self, fitting: Fitting, advance: Advance, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Fitting { held, geometry, rig_digest, mut part, mut wardrobe, terrain, .. } = fitting;
        let followed = match &self.act {
            Act::On { part: last, .. } => part.follow(last),
            Act::Offstage => Ok(()),
        };
        if let Err(refused) = followed {
            wardrobe.release(turn)?;
            turn.answer(held, &Performed::Refused(refused))?;
            self.step(advance);
            return self.show(turn);
        }
        // New soles may be of another length, and a new rig was given no ground.
        part.replant(&self.underfoot);

        let drawn = wardrobe.list();
        let last = mem::replace(&mut self.act, Act::On { geometry, rig_digest, part, wardrobe: Box::new(wardrobe) });
        self.step(advance);
        self.show(turn)?;
        turn.to(path::<Renderer>(())).send(&drawn)?;
        if let Act::On { wardrobe, .. } = last {
            wardrobe.release(turn)?;
        }
        for terrain in terrain {
            turn.to(turn.parent()).send(&GroundLaid { terrain })?;
        }
        turn.answer(held, &Performed::Drawn)?;

        Ok(())
    }

    /// Runs the whole steps that have passed. What is not drawn is not stepped.
    fn step(&mut self, advance: Advance) {
        if let Act::On { part, .. } = &mut self.act {
            let nanos = self.spare_nanos.saturating_add(advance.delta_nanos);
            self.spare_nanos = part.step(nanos, &self.intent, &self.underfoot);
        }
    }

    /// Updates each part's level of detail for the current vantage without re-writing an unchanged pose.
    fn refine(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Act::On { part, wardrobe, .. } = &mut self.act else {
            return Ok(());
        };
        let posed = part.pose(self.spare_nanos);

        wardrobe.refine(&posed, &self.vantage, turn)
    }

    /// Writes the pose, and tells the stage what of it lights and shades others.
    fn show(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Act::On { part, wardrobe, .. } = &mut self.act else {
            return Ok(());
        };
        let posed = part.pose(self.spare_nanos);
        wardrobe.write(&posed, turn)?;
        wardrobe.refine(&posed, &self.vantage, turn)?;
        if let Role::Entity { entity, .. } = self.role {
            let lights = EntityLights { entity, lights: part.lights(&posed) };
            let footprint = Footprint { entity, bounds: wardrobe.bounds(&posed), soles: posed.contacts };
            turn.to(turn.parent()).send(&lights)?.send(&footprint)?;
        }

        Ok(())
    }

    /// The ground was swapped: every foot is set on the new one at once, whether or not this `Tick`'s `Advance` was
    /// handled yet.
    pub fn handle_floor(&mut self, floor: &Floor, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.underfoot = floor.read(|terrain| read(turn.read(terrain)));
        let is_dynamic = match &mut self.act {
            Act::On { part, .. } if part.is_dynamic() => {
                part.replant(&self.underfoot);
                true
            }
            Act::On { .. } | Act::Offstage => false,
        };
        if !is_dynamic {
            return Ok(());
        }

        self.show(turn)
    }

    pub fn handle_baked(
        &mut self,
        (answered, Measuring { number }): (Answered<Baked>, Measuring),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Next::Fitting(fitting) = &mut self.next else {
            return Ok(());
        };
        if fitting.number != number {
            return Ok(());
        }
        match answered {
            Answered::Yes(Baked::Made(baked)) => match fitting.sew(baked, self.role, turn)? {
                Ok(()) => Ok(()),
                Err(refused) => {
                    turn.log(Level::Error, format_args!("a form is not drawn: {refused}"));
                    self.drop_fitting(CharacterRefused::Renderer, turn)
                }
            },
            Answered::Yes(Baked::Refused(why)) => self.drop_fitting(CharacterRefused::Bake(why), turn),
            Answered::No(_) => self.drop_fitting(CharacterRefused::Bake(BakeRefused::Interrupted), turn),
        }
    }

    /// What the renderer made of a bundle, or that it made none of it.
    pub fn handle_bundled(
        &mut self,
        (answered, sewing): (Answered<Bundled>, Sewing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match answered {
            Answered::Yes(Bundled::Made(made)) => self.sewn(&sewing, &made, turn),
            refused => {
                turn.log(Level::Error, format_args!("{:?} were not made: {refused:?}", sewing.pieces));
                self.unsewn(sewing.number, turn)
            }
        }
    }

    /// Keeps what the renderer made for the fitting or the move under way, and lets go of what it made for one that is
    /// no more.
    fn sewn(&mut self, sewing: &Sewing, made: &BundleHandles, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let studio = self.placing_studio();
        match (&mut self.next, &mut self.hanging) {
            (Next::Fitting(fitting), _) if fitting.number == sewing.number => {
                fitting.keep(sewing.of(made), &studio, turn)?;
            }
            (_, Hanging::Moving(moving)) if moving.number == sewing.number => {
                moving.hung = Hung::Placed(sewing.of(made));
            }
            _ => made.release_all(turn, path::<Renderer>(()))?,
        }

        self.tell_restaged(turn)
    }

    fn unsewn(&mut self, number: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match (&self.next, &self.hanging) {
            (Next::Fitting(fitting), _) if fitting.number == number => {
                self.drop_fitting(CharacterRefused::Renderer, turn)
            }
            (_, Hanging::Moving(moving)) if moving.number == number => self.strike(turn),
            _ => Ok(()),
        }
    }

    /// Enriches a GPU depth+census hit with live posed bone, part label, or terrain cell metadata.
    pub fn handle_enrich_pick(&self, enrich: EnrichPick) -> Picked {
        let Act::On { part, wardrobe, .. } = &self.act else {
            return Picked::Miss;
        };
        match part {
            Part::Ground(terrain) => {
                Picked::Ground(enrich_ground_hit(terrain, enrich.world_position_meters, enrich.distance_meters))
            }
            Part::Character(_) | Part::Prop(_) => {
                let Role::Entity { entity, .. } = self.role else {
                    return Picked::Miss;
                };
                let posed = part.pose(self.spare_nanos);
                let bones = part.skeleton_bones().unwrap_or(&[]);
                let bone = nearest_posed_bone(bones, &posed.palette, enrich.world_position_meters);
                let label = best_cut_label(&wardrobe.cuts, &posed, enrich.material, enrich.world_position_meters);
                Picked::Entity(EntityHit {
                    entity,
                    part: label,
                    material: enrich.material,
                    bone,
                    world_position_meters: enrich.world_position_meters,
                    distance_meters: enrich.distance_meters,
                })
            }
        }
    }

    /// Answers an ADR-0055 `EntryDescriber::DescribeEntry` query for one draw-list entry.
    pub fn handle_describe_entry(&self, describe: DescribeEntry) -> EntryDescribed {
        let Act::On { part, wardrobe, .. } = &self.act else {
            return EntryDescribed::Unknown;
        };
        let map = wardrobe.entry_map();
        let Some(&cut_index) = map.lookup(describe.entry) else {
            return EntryDescribed::Unknown;
        };
        if wardrobe.cuts.get(cut_index as usize).is_none() {
            return EntryDescribed::Unknown;
        }
        let posed = part.pose(self.spare_nanos);
        map.describe_with(describe.entry, |&index| {
            let cut = &wardrobe.cuts[index as usize];
            let moved = cut.moved(&posed);
            let bounds = if moved.is_empty() {
                posed.bounds
            } else {
                moved
            };
            let world_position = (!bounds.is_empty()).then(|| bounds.center());

            let (id, name, kind, mut properties) = match self.role {
                Role::Entity { entity, .. } => (
                    text!("entity:{}/cut:{index}", entity.0),
                    part_label_name(&cut.label),
                    ElementKind::Mesh,
                    vec![
                        InspectProperty::text("role", Str::from_static("entity")),
                        InspectProperty::int("entity_id", i64::from(entity.0)),
                    ],
                ),
                Role::Ground => (
                    text!("ground/cut:{index}"),
                    Str::from_static("ground"),
                    ElementKind::Scene3d,
                    vec![InspectProperty::text("role", Str::from_static("ground"))],
                ),
            };

            properties.push(InspectProperty::text("part", part_label_property(&cut.label)));
            properties.push(InspectProperty::text("layer", layer_name(cut.layer)));
            match cut.material {
                CutMaterial::Single(mat) => properties.push(InspectProperty::int("material_id", i64::from(mat.0))),
                CutMaterial::Mixed => properties.push(InspectProperty::text("material", Str::from_static("Mixed"))),
            }
            if !bounds.is_empty() {
                properties.push(InspectProperty::vec3("bounds_min", bounds.min));
                properties.push(InspectProperty::vec3("bounds_max", bounds.max));
            }

            DescribedScene { id, name, kind, world_position, screen_rect: None, properties }
        })
    }
}
