//! The mount a tool's input names, and how `Files` is asked for it (ADR-0032).

use super::refused;
use crate::{Mount, MountCapabilities, MountResolved, ResolveMount};
use aethereal_actor::Answered;
use aethereal_data::{Json, KindName, Plain, text};
use aethereal_tools::Called;

/// A mount, as an agent names it: `Files` holds the kinds registered, which `list_mounts` lists.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct MountInput {
    /// The name of the mount's kind, such as `aether.files.save`.
    pub kind: KindName,
    /// The mount's target, a value of the kind's schema: `{}` (or `null`) for a kind with no fields, and a plain
    /// JSON object such as `{"bucket":"a"}` for a parameterized kind.
    pub params: Json,
}

impl From<MountInput> for ResolveMount {
    fn from(input: MountInput) -> Self {
        let MountInput { kind, params } = input;

        Self { kind, params }
    }
}

/// The mount `Files` resolved, with what it allows; or the refusal its asker is answered.
pub fn resolved(answered: Answered<MountResolved>) -> Result<(Mount, MountCapabilities), Called> {
    match answered {
        Answered::Yes(MountResolved::Resolved { mount, capabilities }) => Ok((mount, capabilities)),
        Answered::Yes(MountResolved::UnknownMount { kind, available }) => {
            let names: Vec<&str> = available.iter().map(KindName::as_str).collect();
            let names = names.join(", ");

            Err(Called::Refused(text!("no mount of the kind `{kind}` is registered, only: {names}")))
        }
        Answered::Yes(MountResolved::InvalidParams(why)) => {
            Err(Called::Refused(text!("the mount's `params` are not of its kind's schema: {why}")))
        }
        Answered::No(_) => Err(refused("`Files` did not answer")),
    }
}
