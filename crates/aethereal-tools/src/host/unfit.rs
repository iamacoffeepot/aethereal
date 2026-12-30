//! Checks the sheets of a set of tools, for the test each crate that writes tools keeps of its own (ADR-0037).

use super::list_bound::{ListBoundFault, list_bound};
use crate::{CommandLine, FlagsFault, ToolSheet};
use aethereal_data::Str;

/// A tool whose sheet is not fit to be offered, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnfitSheet {
    /// Its flags do not fit its input, so a holder refuses the offer, [`Offered::BadFlags`](crate::Offered), and
    /// nothing answers when it is called.
    Flags { tool: Str, fault: FlagsFault },
    /// It answers a list that its input does not limit, or that does not say what it left out.
    Unbounded { tool: Str, fault: ListBoundFault },
}

/// The tools of `sheets` that are not fit to be offered: none, for a set that is. Those named in `fixed` answer a list
/// that something other than a limit keeps small, and are checked for their flags alone.
#[must_use]
pub fn unfit_sheets(sheets: &[ToolSheet], fixed: &[&str]) -> Vec<UnfitSheet> {
    sheets
        .iter()
        .flat_map(|sheet| {
            let tool = &sheet.name;
            let is_fixed = fixed.contains(&tool.as_str());
            let flags = CommandLine::of(sheet).err().map(|fault| UnfitSheet::Flags { tool: tool.clone(), fault });
            let unbounded = list_bound(sheet).err().map(|fault| UnfitSheet::Unbounded { tool: tool.clone(), fault });

            flags.into_iter().chain(unbounded.filter(|_| !is_fixed))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Output, ToolFlag, Typed};
    use aethereal_data::{Plain, Schema, SchemaNodes, text};

    #[derive(Plain)]
    #[kind(name = "aether.tools.test.unlimited_in")]
    struct UnlimitedIn {
        path: Str,
    }

    #[derive(Plain)]
    #[kind(name = "aether.tools.test.listed_out")]
    struct ListedOut {
        items: Vec<u32>,
    }

    #[test]
    fn a_set_s_unfit_tools_are_each_named_and_a_fixed_list_is_still_checked_for_its_flags() {
        // Catches a tool of a set passed over, one refused without its name or the flag at fault, and a tool whose
        // list is fixed left out of the check of its flags too.
        let flag = |field| ToolFlag { field, typed: Typed::Position, doc: text!("Where.") };
        let listing = |name, flags| {
            let output = Output::Value(SchemaNodes::of(&ListedOut::SHAPE));
            ToolSheet { flags, ..ToolSheet::json::<UnlimitedIn>(name, text!("Lists things."), output) }
        };
        let sheets = [
            listing(text!("unlimited"), vec![flag(text!("path"))]),
            listing(text!("fixed"), vec![flag(text!("path"))]),
            listing(text!("misflagged"), vec![flag(text!("place"))]),
        ];

        assert_eq!(
            unfit_sheets(&sheets, &["fixed", "misflagged"]),
            [
                UnfitSheet::Unbounded { tool: text!("unlimited"), fault: ListBoundFault::NoLimit },
                UnfitSheet::Flags {
                    tool: text!("misflagged"),
                    fault: FlagsFault::NoField { field: String::from("place") }
                },
            ]
        );
    }
}
