//! `BranchName`: the source head a tool call reads instead of its session's workspace, written as text.

use aethereal_bloomery_journal::{HeadRef, ProjectId, SymbolError};
use aethereal_data::{
    Boundary, Decode, DecodeError, Element, Encode, EncodeError, Plain, Reader, Schema, Shape, Str, Writer,
};
use core::fmt;

/// The source head a program reads, written as its ref name and held as a [`HeadRef`].
///
/// `engine/main`, `engine/deployed`, `engine/upstream`, and `project/<id>` name themselves; any other text names a
/// feature branch, with or without its `branch/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchName(HeadRef);

impl BranchName {
    /// The head `text` names, checked.
    ///
    /// # Errors
    ///
    /// [`SymbolError`] when the ref name it spells is not a journal symbol.
    pub fn parse(text: &str) -> Result<Self, SymbolError> {
        let named = text.trim();
        let project = named.strip_prefix("project/").and_then(|id| id.parse::<u32>().ok());
        let head = match (named, project) {
            ("engine/main", _) => HeadRef::EngineMain,
            ("engine/deployed", _) => HeadRef::EngineDeployed,
            ("engine/upstream", _) => HeadRef::EngineUpstream,
            (_, Some(id)) => HeadRef::Project(ProjectId::new(id)),
            (_, None) => HeadRef::Branch(Str::copy_str(named.strip_prefix("branch/").unwrap_or(named))),
        };
        head.to_symbol()?;

        Ok(Self(head))
    }

    /// The head it names.
    #[must_use]
    pub const fn head(&self) -> &HeadRef {
        &self.0
    }
}

impl fmt::Display for BranchName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl Schema for BranchName {
    const SHAPE: Shape = Shape::String;
}

impl<B: Boundary> Encode<B> for BranchName {
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        self.0.to_ref_name().encode(out)
    }
}

/// Reads the text and parses it again, refusing what names no head.
impl<B: Boundary> Decode<B> for BranchName {
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        let text = Str::decode(input)?;

        Self::parse(&text).map_err(|error| DecodeError::Refused { name: "BranchName", rule: error.rule() })
    }
}

impl Plain for BranchName {}

impl<B: Boundary> Element<B> for BranchName {}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_data::{Budget, from_bytes, text, to_bytes};

    #[test]
    fn a_branch_is_named_with_or_without_its_prefix_and_other_heads_by_their_own_names() {
        // Catches `engine/main` read as the feature branch `branch/engine/main`, `branch/` doubled, and a name that
        // changes between the call a model writes and the program that reads it.
        let cases = [
            ("engine/main", "engine/main"),
            ("engine/deployed", "engine/deployed"),
            ("project/3", "project/3"),
            ("zephyr-assets", "branch/zephyr-assets"),
            ("branch/zephyr-assets", "branch/zephyr-assets"),
        ];
        for (written, named) in cases {
            let bytes = to_bytes(&Str::copy_str(written)).unwrap_or_default();
            let Ok(branch) = from_bytes::<BranchName>(&bytes, &mut Budget::new(1024)) else {
                panic!("{written} names a head");
            };

            assert_eq!(text!("{branch}"), named);
            assert_eq!(BranchName::parse(named), Ok(branch));
        }

        assert!(BranchName::parse("two words").is_err());
    }
}
