//! The file a slot or manifest is kept in: a self-describing [`aethereal_data::Envelope`] carrying its flat schema
//! beside its framed bytes (ADR-0063).

use crate::AssetError;
use aethereal_data::{
    Bare, Budget, Json, Kind, Migrate, Plain, envelope_to_json, envelope_to_pretty_json, from_envelope_bytes,
    to_envelope_bytes,
};
use aethereal_ichor_render::Material;
use alloc::vec::Vec;

/// The most room that what a slot holds may take once it is read: as much as all of an engine's blobs have, unless its
/// host says otherwise.
pub const MOST_SLOT_BYTES: usize = 1 << 26;

/// The materials of a form, by the places its ids name.
#[derive(Debug, Clone, PartialEq, Plain, Migrate)]
#[kind(name = "ichor.asset.materials")]
pub struct Materials(#[migrate(nested)] pub Vec<Material>);

/// The file that keeps `value`: a self-describing [`aethereal_data::Envelope`] ([`to_envelope_bytes`]).
///
/// # Errors
///
/// [`AssetError::Encode`] when the value or its schema holds more than plain data can count.
pub fn encode_slot<T: Plain + Kind>(value: &T) -> Result<Vec<u8>, AssetError> {
    Ok(to_envelope_bytes(value)?)
}

/// The value that the file `bytes` keeps, which may take `max_bytes` of room once it is read.
///
/// When `bytes` was written under the current layout of `T`, decodes directly without reading the embedded schema. When
/// `bytes` was written under a prior layout of the same kind, migrates field-by-field through [`Migrate`].
///
/// # Errors
///
/// [`AssetError::Slot`] saying whether the file holds another kind, an unmigratable prior layout, or is damaged.
/// [`AssetError::is_outdated`] is so of an unmigratable layout alone.
pub fn decode_slot<T: Plain + Kind + Migrate<Bare>>(bytes: &[u8], max_bytes: usize) -> Result<T, AssetError> {
    Ok(from_envelope_bytes(bytes, &mut Budget::new(max_bytes))?)
}

/// Renders any slot's envelope bytes to compact [`Json`] from its embedded schema alone, without requiring the inner
/// Rust type (ADR-0007, ADR-0063).
///
/// # Errors
///
/// [`AssetError::Slot`] when the envelope is malformed or exceeds `max_bytes`.
pub fn slot_to_json(bytes: &[u8], max_bytes: usize) -> Result<Json, AssetError> {
    Ok(envelope_to_json(bytes, &mut Budget::new(max_bytes))?)
}

/// Renders any slot or manifest's envelope bytes to pretty-printed [`Json`] from its embedded schema alone, without
/// requiring the inner Rust type (ADR-0007, ADR-0063).
///
/// # Errors
///
/// [`AssetError::Slot`] when the envelope is malformed or exceeds `max_bytes`.
pub fn slot_to_json_pretty(bytes: &[u8], max_bytes: usize) -> Result<Json, AssetError> {
    Ok(envelope_to_pretty_json(bytes, &mut Budget::new(max_bytes))?.json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{character_manifest, form, materials, spec};
    use crate::{AssetId, AssetKind, CharacterManifest, RigBinding, SlotFile, decode_manifest};
    use aethereal_data::{DecodeError, EnvelopeError, FrameError, KIND_PREFIX_BYTES, MigrateError, Str, text};
    use aethereal_ichor_render::{Canvas, Complexion, Face, Likeness, Mane, Medium};
    use aethereal_ichor_rig::{Intent, RigSpec};
    use aethereal_ichor_sdf::{BoneId, Form, NodeId, Paint, SdfNode, Skeleton, Terrain};
    use aethereal_math::Vec3;
    use alloc::vec;

    /// [`Materials`] as an incompatible earlier release might have laid them out.
    #[derive(Debug, PartialEq, Plain)]
    #[kind(name = "ichor.asset.materials")]
    struct IncompatibleMaterials(Vec<u32>);

    #[test]
    fn a_slot_gives_back_what_it_keeps_and_refuses_another_kind() -> Result<(), AssetError> {
        // Catches a rig in a form's slot that comes out as some form, or as a form to be made again, which no rebuild
        // of the form would mend.
        let kept = encode_slot(&spec())?;
        assert_eq!(decode_slot::<RigSpec>(&kept, MOST_SLOT_BYTES)?, spec());

        let wrong =
            AssetError::Slot(EnvelopeError::Inner(FrameError::WrongKind { expected: Form::KEY, found: RigSpec::KEY }));
        assert!(!wrong.is_outdated());
        assert_eq!(decode_slot::<Form>(&kept, MOST_SLOT_BYTES), Err(wrong));

        Ok(())
    }

    #[test]
    fn an_incompatible_layout_is_outdated() -> Result<(), AssetError> {
        // Catches an unmigratable older layout reported as another kind or as damaged, so nobody is told to make it
        // again.
        let kept = encode_slot(&IncompatibleMaterials(Vec::from([1])))?;
        let outdated = AssetError::Slot(EnvelopeError::Migrate(MigrateError::Mismatch { field: "0" }));
        assert!(outdated.is_outdated());
        assert_eq!(decode_slot::<Materials>(&kept, MOST_SLOT_BYTES), Err(outdated));
        assert_eq!(decode_slot::<Materials>(&encode_slot(&materials())?, MOST_SLOT_BYTES)?, materials());

        Ok(())
    }

    #[test]
    fn compatible_older_envelopes_migrate_across_ichor_asset_types() -> Result<(), AssetError> {
        // Catches schema evolution breaking persisted `Form`, `RigSpec`, `Likeness`, `Materials`, `Terrain`, `Intent`,
        // or `CharacterManifest` envelopes when optional/defaulted fields were absent or retired fields were present.
        #[derive(Debug, Plain)]
        struct OlderSolid {
            node: NodeId,
        }

        #[derive(Debug, Plain)]
        #[kind(name = "ichor.sdf.form")]
        struct OlderForm {
            retired_note: Str,
            nodes: Vec<SdfNode>,
            materials: u16,
            skeleton: Skeleton,
            solids: Vec<OlderSolid>,
        }

        let expected_form = form();
        let older_form = OlderForm {
            retired_note: text!("v0"),
            nodes: expected_form.nodes.clone(),
            materials: expected_form.materials,
            skeleton: expected_form.skeleton.clone(),
            solids: vec![OlderSolid { node: NodeId(0) }],
        };
        assert_eq!(decode_slot::<Form>(&encode_slot(&older_form)?, MOST_SLOT_BYTES)?, expected_form);

        #[derive(Debug, Plain)]
        #[kind(name = "ichor.rig.spec")]
        struct OlderRigSpec {
            retired_flag: bool,
            mass_kilograms: f32,
            center: BoneId,
        }

        let older_rig = OlderRigSpec { retired_flag: true, mass_kilograms: 5.0, center: BoneId(0) };
        assert_eq!(decode_slot::<RigSpec>(&encode_slot(&older_rig)?, MOST_SLOT_BYTES)?, spec());

        #[derive(Debug, Plain)]
        #[kind(name = "ichor.render.likeness")]
        struct OlderLikeness {
            hair: Mane,
            skin: Complexion,
            face: Face,
            canvas: Canvas,
            retired_revision: u32,
        }

        let older_likeness = OlderLikeness {
            hair: Likeness::PLAIN.hair,
            skin: Likeness::PLAIN.skin,
            face: Likeness::PLAIN.face,
            canvas: Likeness::PLAIN.canvas,
            retired_revision: 1,
        };
        assert_eq!(decode_slot::<Likeness>(&encode_slot(&older_likeness)?, MOST_SLOT_BYTES)?, Likeness::PLAIN);

        #[derive(Debug, Plain)]
        struct OlderMaterial {
            retired_note: Str,
            medium: Medium,
            roughness: f32,
            cover: f32,
            base: Vec3,
            granulation: f32,
            emission: Vec3,
            rim: f32,
        }

        #[derive(Debug, Plain)]
        #[kind(name = "ichor.asset.materials")]
        struct OlderMaterials(Vec<OlderMaterial>);

        let current_mat = materials().0[0];
        let older_materials = OlderMaterials(vec![OlderMaterial {
            retired_note: text!("cloth"),
            medium: current_mat.medium,
            roughness: current_mat.roughness,
            cover: current_mat.cover,
            base: current_mat.base,
            granulation: current_mat.granulation,
            emission: current_mat.emission,
            rim: current_mat.rim,
        }]);
        assert_eq!(decode_slot::<Materials>(&encode_slot(&older_materials)?, MOST_SLOT_BYTES)?, materials());

        #[derive(Debug, Plain)]
        #[kind(name = "ichor.rig.intent")]
        struct OlderIntent {
            facing: Vec3,
            velocity: Vec3,
            retired_sprint: bool,
        }

        let older_intent = OlderIntent { facing: Vec3::Z, velocity: Vec3::X, retired_sprint: false };
        assert_eq!(
            decode_slot::<Intent>(&encode_slot(&older_intent)?, MOST_SLOT_BYTES)?,
            Intent { velocity: Vec3::X, facing: Vec3::Z, ..Intent::REST }
        );

        #[derive(Debug, Plain)]
        #[kind(name = "ichor.sdf.terrain")]
        struct OlderTerrain {
            retired_seed: u64,
            corner: Vec3,
            cell_meters: f32,
            columns: u32,
            heights_meters: Vec<f32>,
            materials: u16,
            paints: Vec<Paint>,
        }

        let expected_terrain = Terrain {
            corner: Vec3::ZERO,
            cell_meters: 1.0,
            columns: 2,
            heights_meters: vec![0.0; 4],
            materials: 1,
            paints: vec![Paint { material: aethereal_ichor_sdf::MaterialId(0), pigment: [0; 4], ink: 0.0 }],
        };
        let older_terrain = OlderTerrain {
            retired_seed: 99,
            corner: expected_terrain.corner,
            cell_meters: expected_terrain.cell_meters,
            columns: expected_terrain.columns,
            heights_meters: expected_terrain.heights_meters.clone(),
            materials: expected_terrain.materials,
            paints: expected_terrain.paints.clone(),
        };
        assert_eq!(decode_slot::<Terrain>(&encode_slot(&older_terrain)?, MOST_SLOT_BYTES)?, expected_terrain);

        #[derive(Debug, Plain)]
        struct OlderSlots {
            form: SlotFile,
            retired_preview: SlotFile,
        }

        #[derive(Debug, Plain)]
        #[kind(name = "ichor.asset.character_manifest")]
        struct OlderCharacterManifest {
            name: Str,
            id: AssetId,
            slots: OlderSlots,
            retired_revision: u32,
        }

        let manifest = character_manifest();
        let older_manifest = OlderCharacterManifest {
            name: manifest.name.clone(),
            id: manifest.id,
            slots: OlderSlots {
                form: SlotFile::File(text!("form.bin")),
                retired_preview: SlotFile::File(text!("thumb.png")),
            },
            retired_revision: 3,
        };
        let older_bytes = encode_slot(&older_manifest)?;
        let migrated_typed: CharacterManifest = decode_slot(&older_bytes, MOST_SLOT_BYTES)?;
        assert_eq!(migrated_typed.id, manifest.id);
        assert_eq!(migrated_typed.name, manifest.name);
        assert_eq!(migrated_typed.slots.form, SlotFile::File(text!("form.bin")));
        assert!(migrated_typed.tags.is_empty());
        assert_eq!(migrated_typed.rig_family, RigBinding::Unrigged);

        let migrated_unified = decode_manifest(&older_bytes)?;
        assert_eq!(migrated_unified.kind, AssetKind::Character);
        assert_eq!(migrated_unified.id, manifest.id);

        let inspected = slot_to_json(&encode_slot(&older_rig)?, MOST_SLOT_BYTES)?;
        assert!(inspected.as_str().contains(r#""retired_flag":true"#));
        assert!(inspected.as_str().contains(r#""mass_kilograms":5"#));

        Ok(())
    }

    #[test]
    fn a_damaged_slot_is_not_taken_for_an_outdated_one() -> Result<(), AssetError> {
        // Catches a file cut short that is reported as one to be made again, and a room that is not held to.
        let kept = encode_slot(&form())?;
        for length in [0, KIND_PREFIX_BYTES - 1, KIND_PREFIX_BYTES, kept.len() - 1] {
            let cut = decode_slot::<Form>(&kept[..length], MOST_SLOT_BYTES);
            assert!(cut.is_err_and(|error| !error.is_outdated()), "cut to {length} bytes");
        }

        let cramped = decode_slot::<Form>(&kept, 1);
        let is_cramped = matches!(
            cramped,
            Err(AssetError::Slot(EnvelopeError::Inner(FrameError::Decode(DecodeError::BudgetExceeded { .. }))))
        );
        assert!(is_cramped, "{cramped:?}");

        Ok(())
    }
}
