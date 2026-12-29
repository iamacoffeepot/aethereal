//! The file a slot is kept in: the kind of what it holds, and then its bytes.

use crate::AssetError;
use aethereal_data::{Budget, Kind, Plain, from_framed_bytes, to_framed_bytes};
use aethereal_ichor_render::Material;
use alloc::vec::Vec;

/// The most room that what a slot holds may take once it is read: as much as all of an engine's blobs have, unless its
/// host says otherwise.
pub const MOST_SLOT_BYTES: usize = 1 << 26;

/// The materials of a form, by the places its ids name.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "ichor.asset.materials")]
pub struct Materials(pub Vec<Material>);

/// The file that keeps `value`: a typed blob, its kind and then its plain bytes ([`to_framed_bytes`]).
///
/// # Errors
///
/// [`AssetError::Encode`] when the value holds more than plain data can count.
pub fn encode_slot<T: Plain + Kind>(value: &T) -> Result<Vec<u8>, AssetError> {
    Ok(to_framed_bytes(value)?)
}

/// The value that the file `bytes` keeps, which may take `max_bytes` of room once it is read.
///
/// # Errors
///
/// [`AssetError::Slot`] saying whether the file holds another kind, this one as another release laid it out, or is
/// damaged. [`AssetError::is_outdated`] is so of the second alone.
pub fn decode_slot<T: Plain + Kind>(bytes: &[u8], max_bytes: usize) -> Result<T, AssetError> {
    Ok(from_framed_bytes(bytes, &mut Budget::new(max_bytes))?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{form, materials, spec};
    use aethereal_data::{DecodeError, FrameError, KIND_PREFIX_BYTES, KindId};
    use aethereal_ichor_rig::RigSpec;
    use aethereal_ichor_sdf::Form;

    /// [`Materials`] as a release before this one might have laid them out.
    #[derive(Debug, PartialEq, Plain)]
    #[kind(name = "ichor.asset.materials")]
    struct OlderMaterials(Vec<u32>);

    #[test]
    fn a_slot_gives_back_what_it_keeps_and_refuses_another_kind() -> Result<(), AssetError> {
        // Catches a rig in a form's slot that comes out as some form, or as a form to be made again, which no rebuild
        // of the form would mend.
        let kept = encode_slot(&spec())?;
        assert_eq!(decode_slot::<RigSpec>(&kept, MOST_SLOT_BYTES)?, spec());

        let wrong = AssetError::Slot(FrameError::WrongKind { expected: Form::KEY, found: RigSpec::KEY });
        assert!(!wrong.is_outdated());
        assert_eq!(decode_slot::<Form>(&kept, MOST_SLOT_BYTES), Err(wrong));

        Ok(())
    }

    #[test]
    fn a_slot_of_another_layout_is_outdated() -> Result<(), AssetError> {
        // Catches a file of an older release reported as another kind or as damaged, so nobody is told to make it
        // again.
        let kept = encode_slot(&OlderMaterials(Vec::from([1])))?;
        let outdated = AssetError::Slot(FrameError::OutdatedLayout {
            kind: Materials::KEY,
            expected: KindId::of::<Materials>(),
            found: KindId::of::<OlderMaterials>(),
        });
        assert!(outdated.is_outdated());
        assert_eq!(decode_slot::<Materials>(&kept, MOST_SLOT_BYTES), Err(outdated));
        assert_eq!(decode_slot::<Materials>(&encode_slot(&materials())?, MOST_SLOT_BYTES)?, materials());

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
        let is_cramped =
            matches!(cramped, Err(AssetError::Slot(FrameError::Decode(DecodeError::BudgetExceeded { .. }))));
        assert!(is_cramped, "{cramped:?}");

        Ok(())
    }
}
