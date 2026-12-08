//! Programs offered as tools, bound to a session's typed slots (ADR-0069, §4).
//!
//! State a session threads from call to call lives in named slots, each declaring the kind it holds from the session's
//! opening. A [`ToolOffer`] hides some of a program's input fields from the model and fills them from slots, and
//! writes its result, or some of its result's fields, back into slots.

use crate::{FieldName, SlotName, ToolName};
use aethereal_bloomery_journal::ErasedRef;
use aethereal_bloomery_program::ProgramRef;
use aethereal_data::{KindId, KindKey, Plain, Str};
use alloc::collections::{BTreeMap, BTreeSet};

/// A session slot: the artifact it holds, or the kind it will hold once a tool fills it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.slot_decl")]
pub enum SlotDecl {
    /// The slot holds an artifact; its kind is the artifact's.
    Filled(ErasedRef),
    /// The slot is empty until a tool's output fills it, with an artifact of this kind key and layout alone.
    Empty {
        /// The key of the kind it holds.
        kind_key: KindKey,
        /// The id of the kind it holds: its exact layout.
        kind_id: KindId,
    },
}

impl SlotDecl {
    /// The key of the kind the slot holds.
    #[must_use]
    pub const fn kind_key(&self) -> KindKey {
        match self {
            Self::Filled(reference) => reference.kind_key(),
            Self::Empty { kind_key, .. } => *kind_key,
        }
    }

    /// The id of the kind the slot holds.
    #[must_use]
    pub const fn kind_id(&self) -> KindId {
        match self {
            Self::Filled(reference) => reference.kind_id(),
            Self::Empty { kind_id, .. } => *kind_id,
        }
    }

    /// The artifact the slot holds: none while it is empty.
    #[must_use]
    pub const fn erased_ref(&self) -> Option<ErasedRef> {
        match self {
            Self::Filled(reference) => Some(*reference),
            Self::Empty { .. } => None,
        }
    }
}

/// Where a tool's result goes among the session's slots.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.output_binding")]
pub enum OutputBinding {
    /// The result artifact itself fills the slot.
    Root(SlotName),
    /// Each named reference field of a struct result fills its slot.
    Fields(BTreeMap<FieldName, SlotName>),
}

impl OutputBinding {
    /// The slots it writes.
    #[must_use]
    pub fn slots(&self) -> BTreeSet<&SlotName> {
        match self {
            Self::Root(slot) => BTreeSet::from([slot]),
            Self::Fields(fields) => fields.values().collect(),
        }
    }
}

/// A program offered to the model as a tool, and how it is bound to the session's slots.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.tool_offer")]
pub struct ToolOffer {
    /// The name the model calls it by, apart from the program's own, so one program may be offered under several names
    /// or bound to other slots.
    pub tool_name: ToolName,
    /// What the model is told it does: the program's own description when none.
    pub description: Option<Str>,
    /// The bundle and the program in it.
    pub program: ProgramRef,
    /// Top-level input fields hidden from the model and filled from slots.
    pub input_bindings: BTreeMap<FieldName, SlotName>,
    /// The slots the result fills: none when it fills none.
    pub output_binding: Option<OutputBinding>,
}

impl ToolOffer {
    /// The slots a call reads.
    #[must_use]
    pub fn read_slots(&self) -> BTreeSet<&SlotName> {
        self.input_bindings.values().collect()
    }

    /// The slots a call writes.
    #[must_use]
    pub fn write_slots(&self) -> BTreeSet<&SlotName> {
        self.output_binding.as_ref().map(OutputBinding::slots).unwrap_or_default()
    }
}
