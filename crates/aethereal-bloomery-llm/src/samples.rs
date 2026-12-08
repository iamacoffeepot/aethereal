//! Values the tests share.

use crate::{FieldName, SlotName, ToolName};
use aethereal_bloomery_journal::{Batch, Blob};
use aethereal_bloomery_program::{ProgramName, ProgramRef};

/// The tool name `text`.
pub fn tool(text: &str) -> ToolName {
    let Ok(name) = ToolName::parse(text) else {
        panic!("{text:?} is a tool name");
    };
    name
}

/// The slot name `text`.
pub fn slot(text: &str) -> SlotName {
    let Ok(name) = SlotName::parse(text) else {
        panic!("{text:?} is a slot name");
    };
    name
}

/// The field name `text`.
pub fn field(text: &str) -> FieldName {
    let Ok(name) = FieldName::parse(text) else {
        panic!("{text:?} is a field name");
    };
    name
}

/// A program, in a bundle of no code: what an offer names, never run by these tests.
pub fn program() -> ProgramRef {
    let Ok(bundle) = Batch::new().stage(&Blob(b"bundle".as_slice().into())) else {
        panic!("a blob is staged");
    };
    ProgramRef { bundle, name: ProgramName::new("tool") }
}
