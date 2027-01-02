//! Reading a bundle, wherever its files are kept.

use crate::{
    AssetError, AssetKind, AssetManifest, AssetSlots, CharacterSlot, MANIFEST_FILE, MOST_SLOT_BYTES, Materials,
    decode_manifest, decode_slot,
};
use aethereal_actor::{Bytes, Refused};
use aethereal_data::{
    Bare, Budget, EnvelopeError, FrameError, KIND_PREFIX_BYTES, Kind, KindId, Migrate, Plain, Str, from_envelope_bytes,
    split_envelope, text, to_bytes,
};
use aethereal_ichor_mesh::{Detail, Sculpt, SculptRead};
use aethereal_ichor_render::{Character, Likeness, Material, Medium, Prop};
use aethereal_ichor_rig::RigSpec;
use aethereal_ichor_sdf::{
    Bone, BoneId, Expression, Form, MaterialId, NodeId, Paint, Parent, RigidPose, SdfNode, Shape, Skeleton, Solid,
    Terrain,
};
use aethereal_math::{Aabb, Vec3};
use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;

/// Where the files of one bundle are kept.
pub trait AssetSource {
    /// The bytes of the file `file_name`, named from the bundle's own directory: none when there is no such file.
    ///
    /// The name is whatever a manifest says, so a source refuses one that leads out of the bundle.
    ///
    /// # Errors
    ///
    /// [`AssetError::Source`] when the file cannot be read.
    fn read(&self, file_name: &str) -> Result<Option<Vec<u8>>, AssetError>;
}

/// The manifest of the bundle in `source`.
///
/// # Errors
///
/// [`AssetError::NoManifest`] when there is none, and why it is refused when it is not one.
pub fn load_manifest(source: &dyn AssetSource) -> Result<AssetManifest, AssetError> {
    let bytes = source.read(MANIFEST_FILE)?.ok_or(AssetError::NoManifest)?;

    read_manifest(&bytes)
}

/// The manifest whose binary `Envelope` file is `bytes`.
///
/// # Errors
///
/// [`AssetError::Slot`] or [`AssetError::UnknownManifestKind`] when `bytes` is not a valid Ichor manifest envelope.
pub fn read_manifest(bytes: &[u8]) -> Result<AssetManifest, AssetError> {
    decode_manifest(bytes)
}

/// The character of the bundle in `source`, its form to be cut as finely as `detail` says.
///
/// A character holds its documents as blobs, which only an engine makes, so `put` makes them: in a turn,
/// `|bytes| turn.put(bytes)`. It is called once every file is read and found to be of its kind. Whether the documents
/// fit one another is for the stage to say, as it is of any character.
///
/// # Errors
///
/// [`AssetError::WrongKind`] when the asset is no character, [`AssetError::EmptySlot`] when it lacks one of its four
/// documents, and what is wrong [`At`](AssetError::At) the first file that is not there or is refused.
pub fn load_character(
    source: &dyn AssetSource,
    detail: Detail,
    put: impl FnMut(Vec<u8>) -> Result<Bytes, Refused>,
) -> Result<Character, AssetError> {
    let AssetManifest { kind, slots, .. } = load_manifest(source)?;
    if kind != AssetKind::Character {
        return Err(AssetError::WrongKind { wanted: AssetKind::Character, given: kind });
    }

    load_character_slots(source, &slots, detail, false, put)
}

/// What `read` makes of the file that `slot` names.
fn needed<T>(
    source: &dyn AssetSource,
    file: Option<&Str>,
    slot: CharacterSlot,
    read: impl FnOnce(Vec<u8>) -> Result<T, AssetError>,
) -> Result<T, AssetError> {
    let file = file.ok_or(AssetError::EmptySlot(slot))?;

    read_file(source, file, read)
}

/// What `read` makes of the file `file`, or what is wrong at it.
fn read_file<T>(
    source: &dyn AssetSource,
    file: &Str,
    read: impl FnOnce(Vec<u8>) -> Result<T, AssetError>,
) -> Result<T, AssetError> {
    let found = source.read(file).and_then(|bytes| bytes.ok_or(AssetError::MissingFile));

    found.and_then(read).map_err(|error| error.at(file))
}

/// The document of the kind `T` that a slot's envelope keeps, as the plain data that a character holds.
///
/// Takes the zero-decode fast path when the inner [`KindId`] matches `T`, and migrates through [`Migrate`] before
/// re-encoding to current plain bytes when `file` was written under a compatible prior layout.
fn document<T: Plain + Kind + Migrate<Bare>>(file: &[u8]) -> Result<Vec<u8>, AssetError> {
    let parts = split_envelope(file)?;
    if parts.head.key != T::KEY {
        return Err(EnvelopeError::Inner(FrameError::WrongKind { expected: T::KEY, found: parts.head.key }).into());
    }
    if parts.head.id == KindId::of::<T>() {
        return Ok(parts.inner[KIND_PREFIX_BYTES..].to_vec());
    }
    let migrated: T = from_envelope_bytes(file, &mut Budget::new(MOST_SLOT_BYTES))?;

    Ok(to_bytes(&migrated)?)
}

/// Neutral fallback material used when a sculpt-only prop bundle omits `materials.bin`.
const DEFAULT_PROP_MATERIAL: Material = Material {
    medium: Medium::Cloth,
    roughness: 0.85,
    cover: 0.0,
    base: Vec3::new(0.86, 0.82, 0.76),
    granulation: 0.45,
    emission: Vec3::ZERO,
    rim: 0.15,
    sway_meters: 0.0,
};

/// Neutral stone ground material used when a terrain bundle omits `materials.bin`.
const DEFAULT_GROUND_MATERIAL: Material = Material {
    medium: Medium::Stone,
    roughness: 0.9,
    cover: 0.0,
    base: Vec3::new(0.52, 0.49, 0.44),
    granulation: 0.6,
    emission: Vec3::ZERO,
    rim: 0.0,
    sway_meters: 0.0,
};

/// A loaded static prop bundle ready to enter on a stage without a rig.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedProp {
    /// Static prop payload for `Enter::prop` or `Replace::prop`.
    pub prop: Prop,
    /// Bounding box inferred from sculpt vertices when `form` was synthesized, or [`Aabb::EMPTY`] otherwise.
    pub bounds: Aabb,
}

/// A loaded terrain bundle ready to lay on a stage via `SetGround`.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedTerrain {
    /// Decoded terrain heightfield and cell paints.
    pub terrain: Terrain,
    /// Plain-encoded `Terrain` blob ready for `SetGround::terrain`.
    pub terrain_bytes: Bytes,
    /// Materials matching `terrain.materials`.
    pub materials: Vec<Material>,
}

impl LoadedTerrain {
    /// Computes the world-space bounding box enclosing this terrain heightfield.
    pub fn bounds(&self) -> Aabb {
        terrain_bounds(&self.terrain)
    }
}

/// A loaded material palette bundle for lookdev inspection.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedMaterials {
    /// Decoded material list.
    pub materials: Materials,
    /// Likeness palette (`Likeness::PLAIN` when omitted).
    pub likeness: Likeness,
}

/// Whether a scene bundle provides authored terrain ground.
#[derive(Debug, Clone, PartialEq)]
pub enum SceneTerrain {
    /// The scene manifest names no terrain slot.
    Absent,
    /// The scene manifest provides authored terrain geometry and materials.
    Present(LoadedTerrain),
}

/// Primary entity subject declared by a scene bundle.
#[derive(Debug, Clone, PartialEq)]
pub enum SceneSubject {
    /// The scene declares no entity subject (terrain-only or empty scene).
    Empty,
    /// The scene declares a rigged character (`form` and `rig`).
    Character(Box<Character>),
    /// The scene declares a static prop (`form` and/or `sculpts`, without `rig`).
    Prop(Box<Prop>),
}

/// A loaded scene bundle combining optional authored terrain and an optional entity subject.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedScene {
    /// Authored terrain, when declared by the scene manifest.
    pub terrain: SceneTerrain,
    /// Primary character or prop subject, when declared by the scene manifest.
    pub subject: SceneSubject,
}

/// Synthesizes a minimal valid [`Form`] matching every bone, expression, and material slot referenced by `sculpts`.
#[must_use]
pub fn form_for_sculpts(sculpts: &[Sculpt], min_materials: u16) -> Form {
    let mut bone_names: Vec<Str> = Vec::new();
    let mut expression_names: Vec<Str> = Vec::new();
    let mut material_count = min_materials.max(1);

    for sculpt in sculpts {
        for name in &sculpt.bones {
            if !bone_names.contains(name) {
                bone_names.push(name.clone());
            }
        }
        for name in &sculpt.expressions {
            if !expression_names.contains(name) {
                expression_names.push(name.clone());
            }
        }
        for piece in &sculpt.pieces {
            material_count = material_count.max(piece.material.0.saturating_add(1));
        }
    }

    if bone_names.is_empty() {
        bone_names.push(text!("root"));
    }

    let bones = bone_names
        .into_iter()
        .enumerate()
        .map(|(index, name)| {
            let parent = if index == 0 {
                Parent::Root
            } else {
                Parent::Bone(BoneId(0))
            };
            Bone { name, parent, rest: RigidPose::IDENTITY }
        })
        .collect();

    let shape =
        Shape::RoundCone { from: Vec3::ZERO, to: Vec3::ZERO, from_radius_meters: 0.001, to_radius_meters: 0.001 };
    let paint = Paint { material: MaterialId(0), pigment: [0; 4], ink: 0.0 };

    Form {
        skeleton: Skeleton { bones },
        materials: material_count,
        nodes: vec![SdfNode::Shape { shape, paint, bone: BoneId(0) }],
        solids: vec![Solid::new(NodeId(0))],
        ribbons: Vec::new(),
        expressions: expression_names.into_iter().map(|name| Expression { name, changes: Vec::new() }).collect(),
        glows: Vec::new(),
    }
}

/// Computes the union [`Aabb`] over all finite vertex positions across `sculpts`, or [`Aabb::EMPTY`] when empty.
pub fn sculpt_bounds(sculpts: &[Sculpt]) -> Aabb {
    let mut bounds = Aabb::EMPTY;
    for sculpt in sculpts {
        for piece in &sculpt.pieces {
            for vertex in &piece.vertices {
                let p = vertex.position;
                if p.x.is_finite() && p.y.is_finite() && p.z.is_finite() {
                    bounds = bounds.including(p);
                }
            }
        }
    }

    bounds
}

/// Builds a static [`Prop`] wearing a single standalone `sculpt` file with a synthesized carrier [`Form`] and default
/// studio materials.
///
/// # Errors
///
/// [`AssetError::Encode`] when the synthesized form cannot be encoded, or [`AssetError::Blob`] when `put` refuses a
/// blob.
pub fn prop_from_sculpt(
    sculpt: &Sculpt,
    sculpt_file: Vec<u8>,
    detail: Detail,
    mut put: impl FnMut(Vec<u8>) -> Result<Bytes, Refused>,
) -> Result<Prop, AssetError> {
    let form = form_for_sculpts(core::slice::from_ref(sculpt), 1);
    let materials = vec![DEFAULT_PROP_MATERIAL; usize::from(form.materials)];
    let form_bytes = to_bytes(&form)?;

    Ok(Prop { form: put(form_bytes)?, sculpts: vec![put(sculpt_file)?], materials, likeness: Likeness::PLAIN, detail })
}

/// Computes the world-space [`Aabb`] enclosing `terrain`, or [`Aabb::EMPTY`] when its dimensions are empty.
#[expect(clippy::cast_precision_loss, reason = "terrain grid dimensions fit comfortably in f32")]
pub fn terrain_bounds(terrain: &Terrain) -> Aabb {
    if !(terrain.cell_meters.is_finite() && terrain.cell_meters > 0.0) || terrain.columns < 2 {
        return Aabb::EMPTY;
    }
    let columns = terrain.columns as usize;
    let rows = terrain.heights_meters.len() / columns;
    if rows < 2 {
        return Aabb::EMPTY;
    }
    let width_meters = (columns - 1) as f32 * terrain.cell_meters;
    let depth_meters = (rows - 1) as f32 * terrain.cell_meters;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for &height in &terrain.heights_meters {
        if height.is_finite() {
            min_y = min_y.min(height);
            max_y = max_y.max(height);
        }
    }
    if !(min_y.is_finite() && max_y.is_finite()) {
        return Aabb::EMPTY;
    }
    let min = Vec3::new(terrain.corner.x, terrain.corner.y + min_y, terrain.corner.z);
    let max = Vec3::new(terrain.corner.x + width_meters, terrain.corner.y + max_y, terrain.corner.z + depth_meters);

    Aabb { min, max }
}

/// Loads a static prop bundle (`PropManifest`) from `source`.
///
/// When `form` is omitted and one or more `sculpts` are present, synthesizes a minimal valid carrier `Form` matching
/// the sculpts' bones, expressions, and materials. `likeness` is optional and defaults to [`Likeness::PLAIN`].
///
/// # Errors
///
/// [`AssetError::WrongKind`] when the manifest is not a prop, [`AssetError::EmptySlot`] when required slots are empty,
/// and any file or envelope error annotated with [`AssetError::At`].
pub fn load_prop(
    source: &dyn AssetSource,
    detail: Detail,
    put: impl FnMut(Vec<u8>) -> Result<Bytes, Refused>,
) -> Result<LoadedProp, AssetError> {
    let AssetManifest { kind, slots, .. } = load_manifest(source)?;
    if kind != AssetKind::Prop {
        return Err(AssetError::WrongKind { wanted: AssetKind::Prop, given: kind });
    }

    load_prop_slots(source, &slots, detail, put)
}

/// Loads a terrain bundle (`TerrainManifest`) from `source`.
///
/// When `materials` is omitted, populates `terrain.materials` default ground stone materials.
///
/// # Errors
///
/// [`AssetError::WrongKind`] when the manifest is not a terrain, [`AssetError::EmptySlot`] when `terrain` is empty,
/// and any file or envelope error annotated with [`AssetError::At`].
pub fn load_terrain(
    source: &dyn AssetSource,
    put: impl FnMut(Vec<u8>) -> Result<Bytes, Refused>,
) -> Result<LoadedTerrain, AssetError> {
    let AssetManifest { kind, slots, .. } = load_manifest(source)?;
    if kind != AssetKind::Terrain {
        return Err(AssetError::WrongKind { wanted: AssetKind::Terrain, given: kind });
    }

    load_terrain_slots(source, &slots, false, put)
}

/// Loads a material palette bundle (`MaterialManifest`) from `source`.
///
/// # Errors
///
/// [`AssetError::WrongKind`] when the manifest is not a material bundle, [`AssetError::EmptySlot`] when `materials` is
/// empty, and any file or envelope error annotated with [`AssetError::At`].
pub fn load_materials(source: &dyn AssetSource) -> Result<LoadedMaterials, AssetError> {
    let AssetManifest { kind, slots, .. } = load_manifest(source)?;
    if kind != AssetKind::Material {
        return Err(AssetError::WrongKind { wanted: AssetKind::Material, given: kind });
    }

    let materials: Materials =
        needed(source, slots.materials.as_str(), CharacterSlot::Materials, |file| decode_slot(&file, MOST_SLOT_BYTES))?;
    let likeness = optional_likeness(source, &slots)?;

    Ok(LoadedMaterials { materials, likeness })
}

/// Loads a scene bundle (`SceneManifest`) containing optional authored terrain and an optional character or prop
/// subject.
///
/// # Errors
///
/// [`AssetError::WrongKind`] when the manifest is not a scene, and any missing-slot, file, or envelope error.
pub fn load_scene(
    source: &dyn AssetSource,
    detail: Detail,
    mut put: impl FnMut(Vec<u8>) -> Result<Bytes, Refused>,
) -> Result<LoadedScene, AssetError> {
    let AssetManifest { kind, slots, .. } = load_manifest(source)?;
    if kind != AssetKind::Scene {
        return Err(AssetError::WrongKind { wanted: AssetKind::Scene, given: kind });
    }

    let has_subject = !slots.form.is_empty() || !slots.sculpts.is_empty();
    let terrain = if slots.terrain.is_empty() {
        SceneTerrain::Absent
    } else {
        SceneTerrain::Present(load_terrain_slots(source, &slots, has_subject, &mut put)?)
    };

    let subject = if !slots.form.is_empty() && !slots.rig.is_empty() {
        let character = load_character_slots(source, &slots, detail, true, &mut put)?;
        SceneSubject::Character(Box::new(character))
    } else if has_subject {
        let loaded = load_prop_slots(source, &slots, detail, &mut put)?;
        SceneSubject::Prop(Box::new(loaded.prop))
    } else {
        SceneSubject::Empty
    };

    Ok(LoadedScene { terrain, subject })
}

/// Loads a rigged [`Character`] from `slots`. When `allow_default_likeness` is true, an empty likeness slot defaults
/// to [`Likeness::PLAIN`].
fn load_character_slots(
    source: &dyn AssetSource,
    slots: &AssetSlots,
    detail: Detail,
    allow_default_likeness: bool,
    mut put: impl FnMut(Vec<u8>) -> Result<Bytes, Refused>,
) -> Result<Character, AssetError> {
    let form = needed(source, slots.form.as_str(), CharacterSlot::Form, |file| document::<Form>(&file))?;
    let rig = needed(source, slots.rig.as_str(), CharacterSlot::Rig, |file| document::<RigSpec>(&file))?;
    let likeness: Likeness = if allow_default_likeness {
        optional_likeness(source, slots)?
    } else {
        needed(source, slots.likeness.as_str(), CharacterSlot::Likeness, |file| decode_slot(&file, MOST_SLOT_BYTES))?
    };
    let Materials(materials) =
        needed(source, slots.materials.as_str(), CharacterSlot::Materials, |file| decode_slot(&file, MOST_SLOT_BYTES))?;
    let sculpts: Vec<Vec<u8>> =
        slots.sculpts.iter().map(|file| read_file(source, file, sculpt)).collect::<Result<_, _>>()?;

    Ok(Character {
        form: put(form)?,
        sculpts: sculpts.into_iter().map(&mut put).collect::<Result<_, _>>()?,
        rig: put(rig)?,
        materials,
        likeness,
        detail,
    })
}

/// Loads a static [`LoadedProp`] from `slots`.
fn load_prop_slots(
    source: &dyn AssetSource,
    slots: &AssetSlots,
    detail: Detail,
    mut put: impl FnMut(Vec<u8>) -> Result<Bytes, Refused>,
) -> Result<LoadedProp, AssetError> {
    let likeness = optional_likeness(source, slots)?;
    let sculpt_files: Vec<Vec<u8>> =
        slots.sculpts.iter().map(|file| read_file(source, file, sculpt)).collect::<Result<_, _>>()?;

    let (form_bytes, materials, bounds) = if let Some(form_file) = slots.form.as_str() {
        let form_bytes = read_file(source, form_file, |file| document::<Form>(&file))?;
        let Materials(materials) = needed(source, slots.materials.as_str(), CharacterSlot::Materials, |file| {
            decode_slot(&file, MOST_SLOT_BYTES)
        })?;
        (form_bytes, materials, Aabb::EMPTY)
    } else {
        if sculpt_files.is_empty() {
            return Err(AssetError::EmptySlot(CharacterSlot::Form));
        }
        let parsed: Vec<Sculpt> = sculpt_files
            .iter()
            .zip(&slots.sculpts)
            .map(|(bytes, file)| Sculpt::from_file(bytes).map_err(|err| AssetError::from(err).at(file)))
            .collect::<Result<_, _>>()?;
        let authored_materials: Option<Vec<Material>> = match slots.materials.as_str() {
            Some(file) => {
                let Materials(list) = read_file(source, file, |bytes| decode_slot(&bytes, MOST_SLOT_BYTES))?;
                Some(list)
            }
            None => None,
        };
        let min_materials =
            authored_materials.as_ref().map_or(1, |list| u16::try_from(list.len()).unwrap_or(u16::MAX).max(1));
        let synthesized = form_for_sculpts(&parsed, min_materials);
        let materials =
            authored_materials.unwrap_or_else(|| vec![DEFAULT_PROP_MATERIAL; usize::from(synthesized.materials)]);
        let bounds = sculpt_bounds(&parsed);
        (to_bytes(&synthesized)?, materials, bounds)
    };

    Ok(LoadedProp {
        prop: Prop {
            form: put(form_bytes)?,
            sculpts: sculpt_files.into_iter().map(&mut put).collect::<Result<_, _>>()?,
            materials,
            likeness,
            detail,
        },
        bounds,
    })
}

/// Loads a [`LoadedTerrain`] from `slots`. When `shared_with_subject` is true and the bundle's `materials` list holds
/// more materials than `terrain.materials`, slices the leading `terrain.materials` entries so a scene bundle can share
/// one `materials.bin` across terrain and subject.
fn load_terrain_slots(
    source: &dyn AssetSource,
    slots: &AssetSlots,
    shared_with_subject: bool,
    mut put: impl FnMut(Vec<u8>) -> Result<Bytes, Refused>,
) -> Result<LoadedTerrain, AssetError> {
    let terrain: Terrain =
        needed(source, slots.terrain.as_str(), CharacterSlot::Terrain, |file| decode_slot(&file, MOST_SLOT_BYTES))?;
    let materials = match slots.materials.as_str() {
        Some(file) => {
            let Materials(mut list) = read_file(source, file, |bytes| decode_slot(&bytes, MOST_SLOT_BYTES))?;
            let needed_count = usize::from(terrain.materials);
            if shared_with_subject && list.len() > needed_count {
                list.truncate(needed_count);
            }
            list
        }
        None => vec![DEFAULT_GROUND_MATERIAL; usize::from(terrain.materials.max(1))],
    };
    let plain = to_bytes(&terrain)?;

    Ok(LoadedTerrain { terrain, terrain_bytes: put(plain)?, materials })
}

/// Reads `slots.likeness` when present, or returns [`Likeness::PLAIN`] when empty.
fn optional_likeness(source: &dyn AssetSource, slots: &AssetSlots) -> Result<Likeness, AssetError> {
    match slots.likeness.as_str() {
        Some(file) => read_file(source, file, |bytes| decode_slot(&bytes, MOST_SLOT_BYTES)),
        None => Ok(Likeness::PLAIN),
    }
}

/// A sculpt's file as it is, once its head says that this release reads it.
fn sculpt(file: Vec<u8>) -> Result<Vec<u8>, AssetError> {
    SculptRead::new(&file)?;

    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{Kept, character_bundle, detail, spec};
    use crate::{SlotFile, encode_manifest, encode_slot};
    use aethereal_data::{EnvelopeError, FrameError, text};
    use aethereal_ichor_mesh::SculptRefused;

    /// Why the bundle in `kept` is no character. Nothing is put, as every file is read first.
    fn refused(kept: &Kept) -> Option<AssetError> {
        load_character(kept, detail(), |_| panic!("a blob was put of a bundle that is refused")).err()
    }

    #[test]
    fn a_character_is_refused_at_the_file_that_is_wrong() -> Result<(), AssetError> {
        // Catches a slot read as another slot's kind, a refusal that does not say which file to make again, a missing
        // file passed over, and a blob put for a character that never comes.
        let whole = Kept::of(&character_bundle()?)?;
        let with = |file: &'static str, bytes: Vec<u8>| {
            let mut kept = whole.clone();
            kept.files.insert(Str::from_static(file), bytes);
            refused(&kept)
        };

        let swapped = with("form.bin", encode_slot(&spec())?);
        let wrong =
            AssetError::Slot(EnvelopeError::Inner(FrameError::WrongKind { expected: Form::KEY, found: RigSpec::KEY }));
        assert_eq!(swapped, Some(wrong.at(&text!("form.bin"))));
        assert!(swapped.is_some_and(|error| !error.is_outdated()));

        let short =
            AssetError::Slot(EnvelopeError::Outer(FrameError::Truncated { length: 0 })).at(&text!("materials.bin"));
        assert_eq!(with("materials.bin", Vec::new()), Some(short));

        let older = with("hair.sculpt", [0; 20].into());
        assert_eq!(older, Some(AssetError::Sculpt(SculptRefused::Layout).at(&text!("hair.sculpt"))));
        assert!(older.is_some_and(|error| error.is_outdated()));

        let mut missing = whole.clone();
        missing.files.remove("rig.bin");
        assert_eq!(refused(&missing), Some(AssetError::MissingFile.at(&text!("rig.bin"))));

        Ok(())
    }

    #[test]
    fn what_is_no_whole_character_is_refused_by_its_manifest() -> Result<(), AssetError> {
        // Catches a motion entered on a stage, and a slot that is left out taken for one that is empty by choice.
        let (mut manifest, files) = character_bundle()?;
        let mut kept = Kept::of(&(manifest.clone(), files))?;
        manifest.slots.likeness = SlotFile::Empty;
        kept.files.insert(Str::from_static(MANIFEST_FILE), encode_manifest(&manifest)?);
        assert_eq!(refused(&kept), Some(AssetError::EmptySlot(CharacterSlot::Likeness)));

        manifest.kind = AssetKind::Motion;
        kept.files.insert(Str::from_static(MANIFEST_FILE), encode_manifest(&manifest)?);
        let wrong = AssetError::WrongKind { wanted: AssetKind::Character, given: AssetKind::Motion };
        assert_eq!(refused(&kept), Some(wrong));

        kept.files.remove(MANIFEST_FILE);
        assert_eq!(refused(&kept), Some(AssetError::NoManifest));

        Ok(())
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod substrate_tests {
    use super::*;
    use crate::encode_slot;
    use crate::samples::{Kept, character_bundle, detail, form, spec};
    use aethereal_data::{Plain, text, to_bytes};
    use aethereal_ichor_sdf::{BoneId, NodeId, SdfNode, Skeleton};
    use aethereal_substrate::harness::Steps;
    use alloc::vec;

    #[test]
    fn a_character_migrates_older_slot_envelopes_on_load() -> Result<(), AssetError> {
        // Catches `load_character`'s `document` path failing to migrate prior-layout `form.bin` or `rig.bin`
        // envelopes into current plain bytes before handing blobs to the stage.
        #[derive(Debug, Plain)]
        struct OlderSolid {
            node: NodeId,
        }

        #[derive(Debug, Plain)]
        #[kind(name = "ichor.sdf.form")]
        struct OlderForm {
            skeleton: Skeleton,
            materials: u16,
            nodes: Vec<SdfNode>,
            solids: Vec<OlderSolid>,
            retired_tag: Str,
        }

        #[derive(Debug, Plain)]
        #[kind(name = "ichor.rig.spec")]
        struct OlderRigSpec {
            center: BoneId,
            mass_kilograms: f32,
        }

        let current_form = form();
        let older_form = OlderForm {
            skeleton: current_form.skeleton.clone(),
            materials: current_form.materials,
            nodes: current_form.nodes.clone(),
            solids: vec![OlderSolid { node: NodeId(0) }],
            retired_tag: text!("legacy"),
        };
        let older_rig = OlderRigSpec { center: BoneId(0), mass_kilograms: 5.0 };

        let mut kept = Kept::of(&character_bundle()?)?;
        kept.files.insert(Str::from_static("form.bin"), encode_slot(&older_form)?);
        kept.files.insert(Str::from_static("rig.bin"), encode_slot(&older_rig)?);

        let mut harness = aethereal_substrate::harness::Harness::bare(
            aethereal_substrate::Engine::new(core::num::NonZeroUsize::MIN, 1024, 1 << 20, 1 << 20, 0).ready(),
        )
        .expect("harness");
        let character = load_character(&kept, detail(), |bytes| harness.host().engine().put_blob(bytes))?;

        let read_form = harness.read(&character.form).expect("form blob").to_vec();
        let read_rig = harness.read(&character.rig).expect("rig blob").to_vec();
        assert_eq!(read_form, to_bytes(&current_form)?);
        assert_eq!(read_rig, to_bytes(&spec())?);

        Ok(())
    }

    #[test]
    fn load_prop_terrain_materials_and_scene_bundles_round_trip() -> Result<(), AssetError> {
        // Catches broken kind checks, missing sculpt-only form synthesis, missing default ground materials, or
        // broken scene terrain + subject loading.
        use crate::samples::materials as sample_materials;
        use crate::{AssetId, AssetSlots, RigBinding, SlotFile, encode_manifest};
        use aethereal_data::Digest;
        use aethereal_ichor_mesh::{Layer, Level, NO_FLOW, Piece, SculptVertex, pack_direction};

        let mut harness = aethereal_substrate::harness::Harness::bare(
            aethereal_substrate::Engine::new(core::num::NonZeroUsize::MIN, 1024, 1 << 20, 1 << 20, 0).ready(),
        )
        .expect("harness");

        let sample_terrain = Terrain {
            corner: Vec3::new(-4.0, 0.0, -4.0),
            cell_meters: 2.0,
            columns: 3,
            heights_meters: vec![0.0, 0.5, 0.0, 0.5, 1.5, 0.5, 0.0, 0.5, 0.0],
            materials: 1,
            paints: vec![Paint { material: MaterialId(0), pigment: [0; 4], ink: 0.0 }; 4],
        };

        // 1. Prop with explicit form + materials (omitting likeness -> Likeness::PLAIN).
        let prop_manifest = AssetManifest {
            id: AssetId(Digest::of(b"prop")),
            name: text!("Crate"),
            kind: AssetKind::Prop,
            tags: Vec::new(),
            rig_family: RigBinding::Unrigged,
            slots: AssetSlots {
                form: SlotFile::File(text!("form.bin")),
                materials: SlotFile::File(text!("materials.bin")),
                ..AssetSlots::default()
            },
        };
        let prop_kept = Kept::of(&(
            prop_manifest,
            vec![
                (text!("form.bin"), encode_slot(&form())?),
                (text!("materials.bin"), encode_slot(&sample_materials())?),
            ],
        ))?;
        let loaded_prop = load_prop(&prop_kept, detail(), |bytes| harness.host().engine().put_blob(bytes))?;
        assert_eq!(loaded_prop.prop.likeness, Likeness::PLAIN);
        assert_eq!(loaded_prop.prop.materials.len(), 1);
        assert!(loaded_prop.prop.sculpts.is_empty());

        // 2. Sculpt-only prop synthesizes carrier form, default materials, and vertex bounds.
        let piece_sculpt = Sculpt {
            bones: vec![text!("handle")],
            expressions: vec![text!("open")],
            pieces: vec![Piece {
                name: text!("lantern"),
                layer: Layer::Solid,
                material: MaterialId(1),
                fineness: 8,
                levels: vec![Level { error_meters: 0.0, vertices: 3, indices: vec![0, 1, 2] }],
                runs: Vec::new(),
                moves: Vec::new(),
                vertices: vec![
                    SculptVertex {
                        position: Vec3::new(-0.2, 0.0, -0.2),
                        normal: pack_direction(Vec3::Y),
                        mass_normal: pack_direction(Vec3::Y),
                        flow: NO_FLOW,
                        bones: [0; 4],
                        weights: [u16::MAX, 0, 0, 0],
                        paint: [0; 4],
                        line: [0; 4],
                        wash: [0; 4],
                    },
                    SculptVertex {
                        position: Vec3::new(0.2, 0.5, 0.2),
                        normal: pack_direction(Vec3::Y),
                        mass_normal: pack_direction(Vec3::Y),
                        flow: NO_FLOW,
                        bones: [0; 4],
                        weights: [u16::MAX, 0, 0, 0],
                        paint: [0; 4],
                        line: [0; 4],
                        wash: [0; 4],
                    },
                    SculptVertex {
                        position: Vec3::new(0.0, 0.25, 0.2),
                        normal: pack_direction(Vec3::Y),
                        mass_normal: pack_direction(Vec3::Y),
                        flow: NO_FLOW,
                        bones: [0; 4],
                        weights: [u16::MAX, 0, 0, 0],
                        paint: [0; 4],
                        line: [0; 4],
                        wash: [0; 4],
                    },
                ],
            }],
        };
        let sculpt_prop_manifest = AssetManifest {
            id: AssetId(Digest::of(b"sculpt-prop")),
            name: text!("Lantern"),
            kind: AssetKind::Prop,
            tags: Vec::new(),
            rig_family: RigBinding::Unrigged,
            slots: AssetSlots { sculpts: vec![text!("lantern.sculpt")], ..AssetSlots::default() },
        };
        let sculpt_prop_kept =
            Kept::of(&(sculpt_prop_manifest, vec![(text!("lantern.sculpt"), piece_sculpt.to_file()?)]))?;
        let loaded_sculpt_prop =
            load_prop(&sculpt_prop_kept, detail(), |bytes| harness.host().engine().put_blob(bytes))?;
        assert_eq!(loaded_sculpt_prop.prop.materials.len(), 2);
        assert_eq!(loaded_sculpt_prop.prop.sculpts.len(), 1);
        assert!(!loaded_sculpt_prop.bounds.is_empty());

        // 3. Terrain bundle defaults materials when omitted and computes accurate bounds.
        let terrain_manifest = AssetManifest {
            id: AssetId(Digest::of(b"terrain")),
            name: text!("Hill"),
            kind: AssetKind::Terrain,
            tags: Vec::new(),
            rig_family: RigBinding::Unrigged,
            slots: AssetSlots { terrain: SlotFile::File(text!("terrain.bin")), ..AssetSlots::default() },
        };
        let terrain_kept = Kept::of(&(terrain_manifest, vec![(text!("terrain.bin"), encode_slot(&sample_terrain)?)]))?;
        let loaded_terrain = load_terrain(&terrain_kept, |bytes| harness.host().engine().put_blob(bytes))?;
        assert_eq!(loaded_terrain.materials.len(), 1);
        let t_bounds = loaded_terrain.bounds();
        assert_eq!(t_bounds.min, Vec3::new(-4.0, 0.0, -4.0));
        assert_eq!(t_bounds.max, Vec3::new(0.0, 1.5, 0.0));

        // 4. Material bundle decodes Materials + optional Likeness.
        let mat_manifest = AssetManifest {
            id: AssetId(Digest::of(b"materials")),
            name: text!("Palette"),
            kind: AssetKind::Material,
            tags: Vec::new(),
            rig_family: RigBinding::Unrigged,
            slots: AssetSlots { materials: SlotFile::File(text!("materials.bin")), ..AssetSlots::default() },
        };
        let mat_kept = Kept::of(&(mat_manifest, vec![(text!("materials.bin"), encode_slot(&sample_materials())?)]))?;
        let loaded_mats = load_materials(&mat_kept)?;
        assert_eq!(loaded_mats.materials, sample_materials());
        assert_eq!(loaded_mats.likeness, Likeness::PLAIN);

        // 5. Scene bundle loads terrain + prop subject together.
        let scene_manifest = AssetManifest {
            id: AssetId(Digest::of(b"scene")),
            name: text!("Courtyard"),
            kind: AssetKind::Scene,
            tags: Vec::new(),
            rig_family: RigBinding::Unrigged,
            slots: AssetSlots {
                terrain: SlotFile::File(text!("terrain.bin")),
                form: SlotFile::File(text!("form.bin")),
                materials: SlotFile::File(text!("materials.bin")),
                ..AssetSlots::default()
            },
        };
        let scene_kept = Kept::of(&(
            scene_manifest,
            vec![
                (text!("terrain.bin"), encode_slot(&sample_terrain)?),
                (text!("form.bin"), encode_slot(&form())?),
                (text!("materials.bin"), encode_slot(&sample_materials())?),
            ],
        ))?;
        let loaded_scene = load_scene(&scene_kept, detail(), |bytes| harness.host().engine().put_blob(bytes))?;
        assert!(matches!(loaded_scene.terrain, SceneTerrain::Present(_)));
        assert!(matches!(loaded_scene.subject, SceneSubject::Prop(_)));

        // Wrong kind refused cleanly.
        let wrong_manifest = AssetManifest {
            id: AssetId(Digest::of(b"wrong")),
            name: text!("Wrong"),
            kind: AssetKind::Motion,
            tags: Vec::new(),
            rig_family: RigBinding::Unrigged,
            slots: AssetSlots::default(),
        };
        let mut wrong_kept = Kept { files: alloc::collections::BTreeMap::new() };
        wrong_kept.files.insert(Str::from_static(MANIFEST_FILE), encode_manifest(&wrong_manifest)?);
        assert_eq!(
            load_materials(&wrong_kept),
            Err(AssetError::WrongKind { wanted: AssetKind::Material, given: AssetKind::Motion })
        );

        Ok(())
    }
}
