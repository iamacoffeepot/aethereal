//! What an entity is drawn from, made piece by piece beside what it is drawn from now (ICDR-0001).

use super::fineness::RECORD_BYTES;
use crate::performer::state::{Cut, Fitting, Part, Sewn, Stitch, Wardrobe};
use crate::performer::{Lens, Performer, Piece, Role, Sewing, Vantage};
use crate::pick::CutMaterial;
use crate::stage::{Fixture, Studio, picked};
use crate::{Casts, Census, EntityId, Likeness, Material, Medium, Surfaces, Veils, layout};
use aethereal_actor::{Bytes, Fault, Level, Refused, Turn, path};
use aethereal_ichor_mesh::{BakedForm, Layer, Morphs, RestVertex};
use aethereal_ichor_rig::Posed;
use aethereal_ichor_sdf::MaterialId;
use aethereal_math::Aabb;
use aethereal_render::bundle::{BundleHandles, BundleOutput, BundleStep, CreateBundle};
use aethereal_render::draw_list::{DrawList, Entry, Pointer};
use aethereal_render::inspect::SceneEntryMap;
use aethereal_render::mesh::CreateMesh;
use aethereal_render::placement::{Bind, Drawn, Join, Place, Resource};
use aethereal_render::storage::{CreateStorage, CreateZeroedStorage, StorageId, WriteStorage};
use aethereal_render::uniforms::{CreateUniforms, UniformsId, WriteUniforms};
use aethereal_render::{Release, Renderer};
use core::iter;

/// Asks the renderer for what each of `steps` makes in one bundle, for the fitting or the move of this `number`.
pub fn sew(number: u64, steps: Vec<(Piece, BundleStep)>, turn: &mut Turn<'_, Performer>) -> Result<(), Fault> {
    let (pieces, steps) = steps.into_iter().unzip();
    turn.to(path::<Renderer>(())).ask(&CreateBundle { steps }, &Sewing { number, pieces })?;

    Ok(())
}

impl Sewing {
    /// Each piece with what the renderer made for it in `made`.
    pub fn of(&self, made: &BundleHandles) -> Vec<(Piece, Sewn)> {
        let pieces = self.pieces.iter().zip(made.outputs());
        pieces.filter_map(|(piece, output)| Some((*piece, Sewn::of(output)?))).collect()
    }
}

impl Sewn {
    /// What one step of a bundle made, of the kinds an entity is drawn from.
    const fn of(output: &BundleOutput) -> Option<Self> {
        match output {
            BundleOutput::Mesh(id) => Some(Self::Mesh(*id)),
            BundleOutput::Storage(id) => Some(Self::Storage(*id)),
            BundleOutput::Uniforms(id) => Some(Self::Uniforms(*id)),
            BundleOutput::Placement(id) => Some(Self::Placement(*id)),
            _ => None,
        }
    }

    pub const fn release(self) -> Release {
        match self {
            Self::Mesh(id) => Release::Mesh(id),
            Self::Storage(id) => Release::Storage(id),
            Self::Uniforms(id) => Release::Uniforms(id),
            Self::Placement(id) => Release::Placement(id),
        }
    }
}

impl Wardrobe {
    fn found(&self, piece: Piece) -> Option<Sewn> {
        self.pieces.iter().find(|(held, _)| *held == piece).map(|(_, sewn)| *sewn)
    }

    fn storage(&self, piece: Piece) -> Option<StorageId> {
        let Sewn::Storage(id) = self.found(piece)? else {
            return None;
        };
        Some(id)
    }

    fn uniforms(&self, piece: Piece) -> Option<UniformsId> {
        let Sewn::Uniforms(id) = self.found(piece)? else {
            return None;
        };
        Some(id)
    }

    /// Whether any baked cut lies on the veil layer where glass lenses can live.
    #[must_use]
    pub fn has_veils(&self) -> bool {
        self.cuts.iter().any(|cut| cut.layer == Layer::Veil)
    }

    /// GPU storage handle holding this wardrobe's material rows.
    #[must_use]
    pub fn rows_storage(&self) -> Option<StorageId> {
        self.storage(Piece::Rows)
    }

    /// GPU uniforms handle holding this wardrobe's entity block (likeness and lenses).
    #[must_use]
    pub fn entity_uniforms(&self) -> Option<UniformsId> {
        self.uniforms(Piece::Entity)
    }

    /// Writes updated material rows and/or entity uniforms to the renderer in place.
    pub fn write_appearance(&mut self, write: AppearanceWrite, turn: &mut Turn<'_, Performer>) -> Result<(), Fault> {
        if let Some(bytes) = write.rows {
            if let Some(storage) = self.rows_storage() {
                turn.to(path::<Renderer>(())).send(&WriteStorage { storage, first: 0, bytes })?;
            }
        }
        if let Some(bytes) = write.entity {
            if let Some(uniforms) = self.entity_uniforms() {
                turn.to(path::<Renderer>(())).send(&WriteUniforms { uniforms, first: 0, bytes })?;
            }
        }
        if let Some(materials) = write.materials {
            self.materials = materials;
        }
        if let Some(likeness) = write.likeness {
            self.likeness = likeness;
        }
        if let Some(lenses) = write.lenses {
            self.lenses = lenses;
        }
        if let Some(glass_materials) = write.glass_materials {
            self.glass_materials = glass_materials;
        }

        Ok(())
    }

    /// Each part with its place.
    fn cuts(&self) -> impl Iterator<Item = (u32, &Cut)> {
        (0..).zip(&self.cuts)
    }

    /// What draws all of it, recording each draw-list entry index against its [`Cut`] index for `EntryDescriber`.
    pub fn list(&mut self) -> DrawList {
        self.entries.clear();
        let mut entries = Vec::new();
        for &(piece, sewn) in &self.pieces {
            let Sewn::Placement(placement) = sewn else {
                continue;
            };
            let entry_index = u32::try_from(entries.len()).unwrap_or(u32::MAX);
            if let Piece::Placement(cut_index) | Piece::Casting(cut_index) = piece {
                self.entries.push((entry_index, cut_index));
            }
            entries.push(Entry::Draw { placement, pointer: Pointer::Ignores });
        }
        DrawList { entries }
    }

    /// Builds an ADR-0055 [`SceneEntryMap`] mapping each draw-list entry index to its [`Cut`] index.
    #[must_use]
    pub fn entry_map(&self) -> SceneEntryMap<u32> {
        let mut map = SceneEntryMap::with_capacity(self.entries.len());
        for &(entry, cut_index) in &self.entries {
            map.record(entry, cut_index);
        }
        map
    }

    /// The placements of every part of it in the frames of `studio`, each a step of a bundle.
    pub fn places(&self, studio: &Studio) -> Vec<(Piece, BundleStep)> {
        let places = self.cuts().filter_map(|(place, cut)| self.place(place, cut, studio)).flatten();
        places.map(|(piece, place)| (piece, BundleStep::Place(place.into()))).collect()
    }

    /// Takes its placements out, for others to stand in their place.
    pub fn unplace(&mut self) -> Vec<Sewn> {
        let placed = self.pieces.extract_if(.., |(_, sewn)| matches!(sewn, Sewn::Placement(_)));
        placed.map(|(_, sewn)| sewn).collect()
    }

    /// Lets go of all of it, what is drawn before what it is drawn from.
    pub fn release(&self, turn: &mut Turn<'_, Performer>) -> Result<(), Fault> {
        for (_, sewn) in self.pieces.iter().rev() {
            turn.to(path::<Renderer>(())).send(&sewn.release())?;
        }

        Ok(())
    }

    /// Writes `posed` over what the entity is drawn by. With no room for the bytes it is drawn as it last was.
    pub fn write(&self, posed: &Posed, turn: &mut Turn<'_, Performer>) -> Result<(), Fault> {
        if let Some(storage) = self.storage(Piece::Palette) {
            let bytes = match turn.put(layout::palette(&posed.palette)) {
                Ok(bytes) => bytes,
                Err(why) => {
                    turn.log(Level::Warn, format_args!("a pose is not drawn: {why}"));
                    return Ok(());
                }
            };
            turn.to(path::<Renderer>(())).send(&WriteStorage { storage, first: 0, bytes })?;
        }
        for (place, cut) in self.cuts() {
            if cut.spans.is_empty() {
                continue;
            }
            if let Some(storage) = self.storage(Piece::Shown(place)) {
                let bytes = match turn.put(layout::shown(&cut.spans, &posed.expressions)) {
                    Ok(bytes) => bytes,
                    Err(why) => {
                        turn.log(Level::Warn, format_args!("the expressions of a pose are not drawn: {why}"));
                        continue;
                    }
                };
                turn.to(path::<Renderer>(())).send(&WriteStorage { storage, first: 0, bytes })?;
            }
        }

        Ok(())
    }

    /// The box about all of it in the pose: what is worn may reach past the form, and casts a shadow too.
    pub fn bounds(&self, posed: &Posed) -> Aabb {
        self.cuts.iter().filter(|cut| cut.has_levels()).map(|cut| cut.moved(posed)).fold(posed.bounds, Aabb::union)
    }

    /// Changes each part with several levels to the one that is fine enough from `vantage`. With no room for the bytes
    /// it stays at the one it has.
    pub fn refine(&mut self, posed: &Posed, vantage: &Vantage, turn: &mut Turn<'_, Performer>) -> Result<(), Fault> {
        let picked: Vec<u32> = self.cuts.iter().map(|cut| cut.picked(posed, vantage)).collect();
        for (place, drawn) in (0_u32..).zip(picked) {
            let cut = &self.cuts[place as usize];
            let Some(storage) = self.storage(Piece::Records(place)).filter(|_| drawn != cut.drawn) else {
                continue;
            };
            match turn.put(cut.records(drawn)) {
                Ok(bytes) => {
                    turn.to(path::<Renderer>(())).send(&WriteStorage { storage, first: 0, bytes })?;
                    self.cuts[place as usize].drawn = drawn;
                }
                Err(why) => turn.log(Level::Warn, format_args!("a part stays at its level: {why}")),
            }
        }

        Ok(())
    }

    /// The placements of the part at `place`: solids and sheets cast, are counted, and are shaded, and a veil is added
    /// over them. What casts of a part with several levels is placed apart, as a placement is drawn at one.
    fn place(&self, place: u32, cut: &Cut, studio: &Studio) -> Option<Vec<(Piece, Place)>> {
        let Sewn::Mesh(mesh) = self.found(Piece::Mesh(place))? else {
            return None;
        };
        let bind = |group, binding, to| Bind { group, binding, to };
        let all = [
            bind(2, 0, Resource::Uniforms(studio.scene)),
            bind(2, 1, Resource::Storage(studio.lights)),
            bind(2, 3, Resource::Uniforms(studio.air)),
            bind(1, 0, Resource::Uniforms(self.uniforms(Piece::Entity)?)),
            bind(1, 1, Resource::Storage(self.storage(Piece::Palette)?)),
            bind(1, 2, Resource::Storage(self.storage(Piece::Rows)?)),
            bind(1, 3, Resource::Storage(self.storage(Piece::Deltas(place))?)),
            bind(1, 4, Resource::Storage(self.storage(Piece::Shown(place))?)),
        ];
        let main = studio.screen.frame();
        // What casts is drawn from both sides: a mesh's far side is what its shadow is cut from at a grazing light.
        let (census, surfaces) = match cut.layer {
            Layer::Solid => (studio.census_program, studio.surfaces_program),
            Layer::Sheet | Layer::Veil => (studio.census_sheets_program, studio.surfaces_sheets_program),
        };
        let casts = Join::to::<Casts>(main, studio.casts_program, picked(Fixture::CastsProgram, &all));
        let seen = [
            Join::to::<Census>(main, census, picked(Fixture::CensusProgram, &all)),
            Join::to::<Surfaces>(main, surfaces, picked(Fixture::SurfacesProgram, &all)),
        ];
        let veils = Join::to::<Veils>(main, studio.veils_program, picked(Fixture::VeilsProgram, &all));

        let whole = |joins| vec![(Piece::Placement(place), Place { mesh, instances: Drawn::Count(1), joins })];
        let Some(storage) = self.storage(Piece::Records(place)) else {
            return Some(match cut.layer {
                Layer::Solid | Layer::Sheet => whole(iter::once(casts).chain(seen).collect()),
                Layer::Veil => whole(vec![veils]),
            });
        };
        let level = |piece, at, joins| (piece, Place { mesh, instances: Drawn::Indirect { storage, at }, joins });

        Some(match cut.layer {
            Layer::Solid | Layer::Sheet => vec![
                level(Piece::Placement(place), 0, seen.into()),
                level(Piece::Casting(place), RECORD_BYTES, vec![casts]),
            ],
            Layer::Veil => vec![level(Piece::Placement(place), 0, vec![veils])],
        })
    }
}

impl Fitting {
    /// Asks the renderer for everything `baked` is drawn from but its placements, or answers why there is no room for
    /// what it would be asked with.
    pub fn sew(
        &mut self,
        baked: BakedForm,
        role: Role,
        turn: &mut Turn<'_, Performer>,
    ) -> Result<Result<(), Refused>, Fault> {
        if let Part::Prop(prop) = &mut self.part {
            prop.bounds = baked.bounds;
        }
        let lenses = self.lenses(&baked, turn);
        let shared = match self.shared(role, &lenses, turn) {
            Ok(shared) => shared,
            Err(refused) => return Ok(Err(refused)),
        };
        self.wardrobe.rows_capacity = u32::try_from(self.materials.len().max(1)).unwrap_or(u32::MAX);
        self.wardrobe.lenses = lenses;
        self.wardrobe.glass_materials = glass_material_ids(&self.materials);
        self.wardrobe.likeness = self.likeness;
        self.wardrobe.materials = self.materials.clone();
        let [entity, palette, rows, still] = shared;
        let stored = |bytes| BundleStep::Storage(CreateStorage { bytes });
        let mut steps = vec![
            (Piece::Entity, BundleStep::Uniforms(CreateUniforms { bytes: entity })),
            (Piece::Palette, stored(palette)),
            (Piece::Rows, stored(rows)),
        ];

        for (place, part) in (0..).zip(baked.parts) {
            let (spans, deltas) = match part.morphs {
                Morphs::Still => (Vec::new(), still.clone()),
                Morphs::Moves { spans, deltas } => (spans, deltas),
            };
            let material = cut_material(turn.read(&part.vertices));
            let shown = CreateZeroedStorage { bytes: layout::shown_bytes(spans.len()) };
            let mesh = CreateMesh { layout: layout::vertices(), vertices: part.vertices, indices: part.indices };
            steps.extend([
                (Piece::Mesh(place), BundleStep::Mesh(mesh)),
                (Piece::Deltas(place), stored(deltas)),
                (Piece::Shown(place), BundleStep::ZeroedStorage(shown)),
            ]);
            let cut = Cut {
                layer: part.layer,
                label: part.label,
                material,
                spans,
                levels: part.levels,
                drawn: 0,
                bone: part.bone,
                bounds: part.bounds,
            };
            if cut.has_levels() {
                let bytes = match turn.put(cut.records(0)) {
                    Ok(bytes) => bytes,
                    Err(refused) => return Ok(Err(refused)),
                };
                steps.push((Piece::Records(place), stored(bytes)));
            }
            self.wardrobe.cuts.push(cut);
        }

        sew(self.number, steps, turn)?;
        self.stitch = Stitch::Sewing;

        Ok(Ok(()))
    }

    /// The lenses in the glass of `baked`, which is all in veils.
    fn lenses(&self, baked: &BakedForm, turn: &Turn<'_, Performer>) -> Vec<Lens> {
        let veils = baked.parts.iter().filter(|part| part.layer == Layer::Veil);
        let lenses = veils.flat_map(|part| {
            let vertices = turn.read(&part.vertices).as_chunks().0.iter().map(RestVertex::read);
            let indices = turn.read(&part.indices).as_chunks().0.iter().map(|index| u32::from_le_bytes(*index));
            // Every level is of the same lenses, and the finest comes first.
            let finest = part.levels.first().map_or(0, |level| level.indices as usize);
            let triangles = indices.take(finest).collect::<Vec<u32>>();
            let vertices = vertices.collect::<Vec<RestVertex>>();
            Lens::found(&vertices, triangles.as_chunks().0, &self.materials)
        });
        lenses.collect()
    }

    /// The bytes of what no part has alone: the entity, its palette, its rows, the one delta of a part that nothing
    /// moves, as a binding is of something.
    fn shared(&self, role: Role, lenses: &[Lens], turn: &mut Turn<'_, Performer>) -> Result<[Bytes; 4], Refused> {
        let entity = match role {
            Role::Entity { entity, .. } => entity,
            Role::Ground => EntityId(0),
        };
        let bones = self.part.bones();
        Ok([
            turn.put(layout::entity(entity.0, u32::try_from(bones).unwrap_or(u32::MAX), &self.likeness, lenses))?,
            turn.put(vec![0; bones * 32])?,
            turn.put(Material::rows(&self.materials))?,
            turn.put(vec![0; 16])?,
        ])
    }

    /// Keeps the pieces a bundle made, and goes on to what waited for them: a placement joins a frame, which the stage
    /// may have changed since, so they are asked for apart from what they draw with (ICDR-0004).
    pub fn keep(
        &mut self,
        pieces: Vec<(Piece, Sewn)>,
        studio: &Studio,
        turn: &mut Turn<'_, Performer>,
    ) -> Result<(), Fault> {
        self.wardrobe.pieces.extend(pieces);
        match self.stitch {
            Stitch::Sewing => self.place(studio, turn)?,
            Stitch::Placing => self.stitch = Stitch::Ready,
            Stitch::Baking | Stitch::Ready => {}
        }

        Ok(())
    }

    /// Asks for its placements in the frames of `studio`.
    fn place(&mut self, studio: &Studio, turn: &mut Turn<'_, Performer>) -> Result<(), Fault> {
        let places = self.wardrobe.places(studio);
        self.stitch = if places.is_empty() {
            Stitch::Ready
        } else {
            sew(self.number, places, turn)?;
            Stitch::Placing
        };

        Ok(())
    }

    /// Lets go of its placements, if it has come so far, and asks for them again in the frames of `studio`. It takes
    /// `number`, so those of the last still to be answered are released as they come.
    pub fn place_again(&mut self, number: u64, studio: &Studio, turn: &mut Turn<'_, Performer>) -> Result<(), Fault> {
        match self.stitch {
            Stitch::Baking | Stitch::Sewing => return Ok(()),
            Stitch::Placing | Stitch::Ready => {}
        }
        for placed in self.wardrobe.unplace() {
            turn.to(path::<Renderer>(())).send(&placed.release())?;
        }
        self.number = number;

        self.place(studio, turn)
    }
}

/// Determines whether all vertices in `vertices` share one material or span multiple materials.
fn cut_material(vertices: &[u8]) -> CutMaterial {
    let mut iter = vertices.as_chunks::<{ RestVertex::BYTES }>().0.iter().map(RestVertex::read);
    let Some(first) = iter.next() else {
        return CutMaterial::Mixed;
    };
    let first_material = first.material;
    if iter.all(|vertex| vertex.material == first_material) {
        CutMaterial::Single(MaterialId(first_material))
    } else {
        CutMaterial::Mixed
    }
}

/// Material indices whose medium is [`Medium::Glass`], in ascending slot order.
pub fn glass_material_ids(materials: &[Material]) -> Vec<MaterialId> {
    materials
        .iter()
        .enumerate()
        .filter(|(_, material)| material.medium == Medium::Glass)
        .filter_map(|(place, _)| u16::try_from(place).ok().map(MaterialId))
        .collect()
}

/// Pre-encoded GPU buffer updates and host metadata for an atomic in-place appearance write.
pub struct AppearanceWrite {
    pub rows: Option<Bytes>,
    pub entity: Option<Bytes>,
    pub materials: Option<Vec<Material>>,
    pub likeness: Option<Likeness>,
    pub lenses: Option<Vec<Lens>>,
    pub glass_materials: Option<Vec<MaterialId>>,
}
