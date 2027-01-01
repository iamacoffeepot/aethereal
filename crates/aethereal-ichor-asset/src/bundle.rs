//! Reading a bundle, wherever its files are kept.

use crate::{
    AssetError, AssetKind, AssetManifest, CharacterSlot, MANIFEST_FILE, MOST_SLOT_BYTES, Materials, decode_manifest,
    decode_slot,
};
use aethereal_actor::{Bytes, Refused};
use aethereal_data::{
    Bare, Budget, EnvelopeError, FrameError, KIND_PREFIX_BYTES, Kind, KindId, Migrate, Plain, Str, from_envelope_bytes,
    split_envelope, to_bytes,
};
use aethereal_ichor_mesh::{Detail, SculptRead};
use aethereal_ichor_render::{Character, Likeness};
use aethereal_ichor_rig::RigSpec;
use aethereal_ichor_sdf::Form;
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
    mut put: impl FnMut(Vec<u8>) -> Result<Bytes, Refused>,
) -> Result<Character, AssetError> {
    let AssetManifest { kind, slots, .. } = load_manifest(source)?;
    if kind != AssetKind::Character {
        return Err(AssetError::WrongKind { wanted: AssetKind::Character, given: kind });
    }

    let form = needed(source, slots.form.as_str(), CharacterSlot::Form, |file| document::<Form>(&file))?;
    let rig = needed(source, slots.rig.as_str(), CharacterSlot::Rig, |file| document::<RigSpec>(&file))?;
    let likeness: Likeness =
        needed(source, slots.likeness.as_str(), CharacterSlot::Likeness, |file| decode_slot(&file, MOST_SLOT_BYTES))?;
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
}
