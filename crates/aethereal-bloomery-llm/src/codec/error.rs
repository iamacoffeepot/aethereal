//! Why an offer, a declaration, a call's arguments, or a call's result is refused (ADR-0069, §4).

use crate::{FieldName, SlotName, ToolName};
use aethereal_data::{DecodeError, EncodeError, JsonError, JsonFault, JsonStep, KindId, KindKey, Str};
use alloc::boxed::Box;
use core::error::Error;
use core::fmt;

/// Why a [`ToolOffer`](crate::ToolOffer) does not fit its program's manifest and the session's slots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OfferError {
    /// The manifest's input description does not describe the kind it names.
    InputInconsistent,
    /// The manifest's result description does not describe the kind it names.
    ResultInconsistent,
    /// The program's input is not a struct of named fields, or of none, so it is not a JSON object a tool takes.
    InputNotObject,
    /// The result is bound by field, and is not a struct of named fields.
    ResultNotObject,
    /// A binding names a slot the session does not declare.
    UnknownSlot {
        /// The slot.
        slot: SlotName,
    },
    /// An input binding names a field the program's input does not have.
    UnknownInputField {
        /// The field.
        field: FieldName,
    },
    /// An output binding names a field the program's result does not have.
    UnknownResultField {
        /// The field.
        field: FieldName,
    },
    /// An input field bound to a slot is not a link to an artifact of the slot's kind.
    InputFieldNotSlotLink {
        /// The field.
        field: FieldName,
        /// The slot.
        slot: SlotName,
    },
    /// A result field bound to a slot is not a link to an artifact of the slot's kind.
    ResultFieldNotSlotLink {
        /// The field.
        field: FieldName,
        /// The slot.
        slot: SlotName,
    },
    /// The result is bound whole to a slot of another kind or layout.
    ResultNotSlotKind {
        /// The slot.
        slot: SlotName,
    },
    /// Two result fields are bound to one slot, so one call would fill it twice.
    SlotBoundTwice {
        /// The slot.
        slot: SlotName,
    },
}

impl fmt::Display for OfferError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InputInconsistent => f.write_str("the program describes its input as another kind"),
            Self::ResultInconsistent => f.write_str("the program describes its result as another kind"),
            Self::InputNotObject => f.write_str("the program's input is not a struct of named fields"),
            Self::ResultNotObject => {
                f.write_str("the program's result is bound by field and is not a struct of named fields")
            }
            Self::UnknownSlot { slot } => write!(f, "the session declares no slot {slot}"),
            Self::UnknownInputField { field } => write!(f, "the program's input has no field {field}"),
            Self::UnknownResultField { field } => write!(f, "the program's result has no field {field}"),
            Self::InputFieldNotSlotLink { field, slot } => {
                write!(f, "the input field {field} is not a reference to the kind of slot {slot}")
            }
            Self::ResultFieldNotSlotLink { field, slot } => {
                write!(f, "the result field {field} is not a reference to the kind of slot {slot}")
            }
            Self::ResultNotSlotKind { slot } => write!(f, "the program's result is not of the kind of slot {slot}"),
            Self::SlotBoundTwice { slot } => write!(f, "two result fields are bound to slot {slot}"),
        }
    }
}

impl Error for OfferError {}

/// Why a tool is not declared to the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeclarationError {
    /// The program's input is not a struct of named fields, or of none.
    InputNotObject {
        /// The tool.
        tool: ToolName,
    },
    /// An input binding names a field the program's input does not have.
    UnknownInputField {
        /// The tool.
        tool: ToolName,
        /// The field.
        field: FieldName,
    },
    /// The JSON Schema of an input field would not write: past the budget, or past the depth limit.
    Schema {
        /// The tool.
        tool: ToolName,
        /// Why.
        error: JsonError,
    },
    /// No manifest is given for the tool's program.
    MissingManifest {
        /// The tool.
        tool: ToolName,
    },
    /// Two offers share the tool's name.
    RepeatedTool {
        /// The tool.
        tool: ToolName,
    },
}

impl fmt::Display for DeclarationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InputNotObject { tool } => {
                write!(f, "tool {tool}: the program's input is not a struct of named fields")
            }
            Self::UnknownInputField { tool, field } => {
                write!(f, "tool {tool}: the program's input has no field {field}")
            }
            Self::Schema { tool, error } => write!(f, "tool {tool}: {error}"),
            Self::MissingManifest { tool } => write!(f, "tool {tool}: no manifest is given for its program"),
            Self::RepeatedTool { tool } => write!(f, "two tools are named {tool}"),
        }
    }
}

impl Error for DeclarationError {}

/// Why a call's arguments are not written as its program's input: each is told to the model, which may correct it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolEncodeError {
    /// The program's input is not a struct of named fields, or of none.
    InputNotObject,
    /// The arguments are not JSON text.
    Unreadable(JsonError),
    /// The arguments are not a JSON object.
    ArgumentsNotObject,
    /// The arguments hold a member that is no argument of the tool, or that the session fills itself.
    UnknownArgument {
        /// The member's name.
        name: Str,
    },
    /// The arguments leave out an argument the tool requires.
    MissingArgument {
        /// The field.
        name: Str,
    },
    /// An argument is not a value of its field.
    InvalidArgument {
        /// The field.
        name: Str,
        /// Why.
        error: JsonError,
        /// Optional recovery hint (for example valid enum variants and object vs string encoding).
        hint: Option<Box<str>>,
    },
    /// The arguments hold a reference to an artifact, which only a slot may give a program.
    UncitedLink,
    /// The input binds a field to a slot the session does not declare.
    UnknownSlot {
        /// The slot.
        slot: SlotName,
    },
    /// A slot the input reads is empty: no tool has filled it yet.
    EmptySlot {
        /// The slot.
        slot: SlotName,
    },
    /// An input field bound to a slot is not a link to an artifact of the slot's kind.
    FieldNotSlotLink {
        /// The field.
        field: FieldName,
        /// The slot.
        slot: SlotName,
    },
    /// The input bytes would not be checked for references: past the budget.
    Unchecked(DecodeError),
    /// A slot's reference would not write.
    Encode(EncodeError),
}

impl fmt::Display for ToolEncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InputNotObject => f.write_str("the tool's input is not a struct of named fields"),
            Self::Unreadable(error) => write!(f, "the arguments are not JSON: {error}"),
            Self::ArgumentsNotObject => f.write_str("the arguments are not a JSON object"),
            Self::UnknownArgument { name } => write!(f, "the tool takes no argument {name:?}"),
            Self::MissingArgument { name } => write!(f, "the argument {name:?} is required"),
            Self::InvalidArgument { name, error, hint } => {
                let oversized_variant = error.fault() == JsonFault::UnknownVariant
                    && matches!(error.path().steps().last(), Some(JsonStep::Variant(text)) if text.len() > 80);
                if let Some(hint) = hint {
                    if oversized_variant {
                        write!(f, "the argument {name:?} is invalid: json: unknown variant ({hint})")
                    } else {
                        write!(f, "the argument {name:?} is invalid: {error} ({hint})")
                    }
                } else {
                    write!(f, "the argument {name:?} is invalid: {error}")
                }
            }
            Self::UncitedLink => {
                f.write_str("the arguments hold an artifact reference, which only a session slot gives")
            }
            Self::UnknownSlot { slot } => write!(f, "the session declares no slot {slot}"),
            Self::EmptySlot { slot } => write!(f, "the slot {slot} is empty: no tool has filled it yet"),
            Self::FieldNotSlotLink { field, slot } => {
                write!(f, "the input field {field} is not a reference to the kind of slot {slot}")
            }
            Self::Unchecked(error) => write!(f, "the input was not checked: {error}"),
            Self::Encode(error) => write!(f, "a slot's reference did not write: {error}"),
        }
    }
}

impl Error for ToolEncodeError {}

/// Why a call's result is not read back for the model and the slots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolDecodeError {
    /// The result is not of the kind the program's manifest says it makes.
    WrongKind {
        /// The key of the kind the result is.
        kind_key: KindKey,
        /// The id of the kind the result is.
        kind_id: KindId,
    },
    /// The result's bytes are not those its reference names.
    WrongBytes,
    /// The output binding names a slot the session does not declare.
    UnknownSlot {
        /// The slot.
        slot: SlotName,
    },
    /// The result, or a result field, is not of the kind of the slot it is bound to.
    NotSlotKind {
        /// The slot.
        slot: SlotName,
    },
    /// The result is bound by field, and is not a struct of named fields.
    ResultNotObject,
    /// An output binding names a field the result does not have.
    UnknownResultField {
        /// The field.
        field: FieldName,
    },
    /// The result's bytes do not read as its kind, or its JSON passed the budget.
    Decode(DecodeError),
    /// The result's JSON would not write.
    Json(JsonError),
}

impl fmt::Display for ToolDecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WrongKind { kind_key, kind_id } => {
                write!(f, "the result is of kind {kind_key:?} {kind_id:?}, not the program's result kind")
            }
            Self::WrongBytes => f.write_str("the result's bytes are not those its reference names"),
            Self::UnknownSlot { slot } => write!(f, "the session declares no slot {slot}"),
            Self::NotSlotKind { slot } => write!(f, "the result is not of the kind of slot {slot}"),
            Self::ResultNotObject => f.write_str("the result is bound by field and is not a struct of named fields"),
            Self::UnknownResultField { field } => write!(f, "the result has no field {field}"),
            Self::Decode(error) => write!(f, "the result does not read: {error}"),
            Self::Json(error) => write!(f, "the result's JSON did not write: {error}"),
        }
    }
}

impl Error for ToolDecodeError {}
