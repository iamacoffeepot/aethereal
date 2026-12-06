//! What a piece of mail is (ADR-0006).

use super::layout::{nodes_layout, shape_layout};
use super::{Kind, KindName};
use crate::{Fnv, Key, Plain, SchemaNodes};

/// What a piece of mail is: 64 bits computed from a kind's name and layout (ADR-0006).
#[derive(Debug, Clone, Copy, Hash, Plain, Key)]
pub struct KindId(u64);

impl KindId {
    /// The id of `K`, computed when the program is built.
    ///
    /// ```rust
    /// use aethereal_data::{KindId, Plain};
    ///
    /// #[derive(Plain)]
    /// #[kind(name = "aether.audio.note_on")]
    /// struct NoteOn {
    ///     pitch: u8,
    ///     velocity: u8,
    /// }
    ///
    /// const ID: KindId = KindId::of::<NoteOn>();
    /// ```
    #[must_use]
    pub const fn of<K: Kind + ?Sized>() -> Self {
        const { Self::from_layout(KindName::of::<K>(), shape_layout(&K::SHAPE)) }
    }

    /// The id of the kind a received name and schema describe, each kind its references name written as its key.
    #[must_use]
    pub fn from_description(name: &KindName, schema: &SchemaNodes) -> Self {
        Self::from_layout(name, nodes_layout(schema))
    }

    /// The id's bytes as plain data writes them (ADR-0002), for a writer that runs in a constant: a guest's section of
    /// what it makes (ADR-0015). They say nothing encoding the id does not.
    #[must_use]
    pub const fn plain_bytes(self) -> [u8; 8] {
        self.0.to_le_bytes()
    }

    /// Whether it is `other`, compared where a constant is made: a declaration checked as the program is built.
    #[must_use]
    pub const fn same(self, other: Self) -> bool {
        self.0 == other.0
    }

    /// Its 64 bits, for the key of a kind that is not named: never handed out of this crate.
    pub(crate) const fn bits(self) -> u64 {
        self.0
    }

    /// The id of a name and the layout hash of its schema; the only place an id is made.
    const fn from_layout(name: &KindName, layout: u64) -> Self {
        Self(Fnv::new().bytes(name.bytes()).hash(layout).finish())
    }
}

#[cfg(test)]
mod tests {
    use super::super::samples::{
        Asking, BareTree, Command, Echo, Holder, HolderOfWide, HolderOfWider, Ledger, LinkingBare, LinkingNoteOn,
        LinkingPath, LinkingUnkeyed, NoteOff, NoteOn, Path, Renamed, Reselected, Route, Tree, Wide, doubling,
    };
    use super::*;
    use crate::{SchemaNode, to_bytes};

    /// An id's 64 bits, read back from its bytes; its value is private.
    fn bits(id: KindId) -> u64 {
        let Ok(bytes) = to_bytes(&id) else {
            panic!("an id encodes");
        };
        let Ok(eight) = <[u8; 8]>::try_from(bytes) else {
            panic!("an id is eight bytes");
        };

        u64::from_le_bytes(eight)
    }

    /// The id a host computes from `K`'s name and flat schema.
    fn described<K: Kind>() -> KindId {
        KindId::from_description(&K::NAME, &SchemaNodes::of(&K::SHAPE))
    }

    #[test]
    fn pinned_ids_match() {
        // Catches a changed name rule, tag, fold order, or key: a reference's kinds keyed by id where a name stands, a
        // set out of order, a kind listed twice kept with another answer, or an answer folded otherwise.
        // Tripwire: ids computed from ADR-0006's text by a separate program.
        const NOTE_ON: KindId = KindId::of::<NoteOn>();
        assert_eq!(bits(NOTE_ON), 0x9251_7d75_a231_5db8);
        assert_eq!(bits(KindId::of::<Path>()), 0xab80_51b7_e01c_dcfa);
        assert_eq!(bits(KindId::of::<Command>()), 0xfdcb_694d_1629_889f);
        assert_eq!(bits(KindId::of::<Ledger>()), 0xc639_026b_9a3e_7bbc);
        assert_eq!(bits(KindId::of::<Echo>()), 0x122c_ad44_bbaf_e9f6);
        assert_eq!(bits(KindId::of::<Holder>()), 0x6586_1399_22bf_229b);
        assert_eq!(bits(KindId::of::<Asking>()), 0xb359_46d9_3d16_96f7);
    }

    #[test]
    fn deep_description_id_matches() {
        // Catches a flat walk that unfolds sharing: 64 levels unfold to 2^64 leaves and never return.
        // Tripwire: the id of a shared 64-level description, computed separately.
        let deep = KindId::from_description(&KindName::new("test.deep"), &doubling(64, "level", SchemaNode::Boolean));
        assert_eq!(bits(deep), 0x4309_90cc_9c7c_f8cb);
    }

    #[test]
    fn description_ids_equal_const_ids() {
        // Catches `of` and `from_description` disagreeing on one id, a reference's protocol among them.
        assert_eq!(described::<NoteOn>(), KindId::of::<NoteOn>());
        assert_eq!(described::<Path>(), KindId::of::<Path>());
        assert_eq!(described::<Command>(), KindId::of::<Command>());
        assert_eq!(described::<Ledger>(), KindId::of::<Ledger>());
        assert_eq!(described::<Echo>(), KindId::of::<Echo>());
        assert_eq!(described::<Holder>(), KindId::of::<Holder>());
        assert_eq!(described::<Asking>(), KindId::of::<Asking>());
    }

    #[test]
    fn renames_keep_the_id() {
        // Catches an id computed from names inside the schema.
        assert_eq!(KindId::of::<Route>(), KindId::of::<Path>());
        assert_eq!(KindId::of::<Renamed>(), KindId::of::<Command>());
    }

    #[test]
    fn type_selector_and_name_changes_change_the_id() {
        // Catches an id blind to a field type, a selector, or the kind name.
        assert_ne!(KindId::of::<Wide>(), KindId::of::<NoteOn>());
        assert_ne!(KindId::of::<Reselected>(), KindId::of::<Command>());
        assert_ne!(KindId::of::<NoteOff>(), KindId::of::<NoteOn>());
    }

    #[test]
    fn a_reference_names_a_named_kind_by_its_name_and_a_generic_one_by_its_id() {
        // Catches a named kind keyed by its id, so a referring kind changes with its layout, and a generic kind keyed by
        // its name, so one used at another layout leaves the referring kind as it was.
        assert_eq!(KindId::of::<HolderOfWide>(), KindId::of::<Holder>());
        assert_ne!(KindId::of::<HolderOfWider>(), KindId::of::<Holder>());
    }

    #[test]
    fn pinned_link_ids_match() {
        // Catches a changed link tag, or a link's kind folded otherwise: before what it is written as, without its
        // marker, or a link that names no kind folded as one that does.
        // Tripwire: ids computed from ADR-0006's text by a separate program.
        assert_eq!(bits(KindId::of::<LinkingNoteOn>()), 0x7c82_cda3_5313_d8b0);
        assert_eq!(bits(KindId::of::<LinkingUnkeyed>()), 0x7571_703a_13ac_9540);
    }

    #[test]
    fn a_link_is_laid_out_with_the_kind_it_names() {
        // Catches a link hashed as what it is written as alone, so two kinds that link to different kinds, or one that
        // links and one that holds bare bytes, are one kind.
        let ids = [
            KindId::of::<LinkingNoteOn>(),
            KindId::of::<LinkingPath>(),
            KindId::of::<LinkingUnkeyed>(),
            KindId::of::<LinkingBare>(),
        ];
        for (index, id) in ids.iter().enumerate() {
            for other in ids.iter().skip(index + 1) {
                assert_ne!(id, other);
            }
        }
        assert_ne!(KindId::of::<Tree>(), KindId::of::<BareTree>());
    }

    #[test]
    fn description_ids_equal_const_ids_for_links() {
        // Catches `of` and `from_description` disagreeing on a link: its kind dropped from the flat node, or folded
        // otherwise there, for a link that names a kind, one that names none, and one to the kind that holds it.
        assert_eq!(described::<LinkingNoteOn>(), KindId::of::<LinkingNoteOn>());
        assert_eq!(described::<LinkingPath>(), KindId::of::<LinkingPath>());
        assert_eq!(described::<LinkingUnkeyed>(), KindId::of::<LinkingUnkeyed>());
        assert_eq!(described::<Tree>(), KindId::of::<Tree>());
    }
}
