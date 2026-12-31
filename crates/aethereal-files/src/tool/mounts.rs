//! The tool that lists the mounts registered (ADR-0032, ADR-0037).

use super::refused;
use crate::{Files, ListMounts, MountCapabilities, MountInfo, MountsListed};
use aethereal_actor::{Answered, Anywhere, Fault, Held, Reply, Turn, actor, path};
use aethereal_data::{Bound, Budget, Json, JsonError, KindName, Plain, text, to_bytes};
use aethereal_tools::{Called, ToolInput, ToolSpec, tools};

/// The most bytes writing one mount's JSON Schema may take.
const SCHEMA_BYTES: usize = 256 * 1024;

/// The kinds of mount registered, as an agent reads them.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.mount_list_output")]
pub struct MountListOutput {
    /// Each kind, in the order of their names.
    pub mounts: Vec<MountListing>,
}

/// A kind of mount, as an agent reads it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct MountListing {
    /// The kind's name, which a [`MountInput`](super::MountInput) names it by.
    pub name: KindName,
    /// What its mounts allow.
    pub capabilities: MountCapabilities,
    /// The JSON Schema of its target.
    pub params_schema: Json,
}

impl MountListing {
    /// The kind `info` says, its schema written as a tool's input is (ADR-0037).
    fn of(info: MountInfo) -> Result<Self, JsonError> {
        let MountInfo { name, schema, capabilities, .. } = info;
        let params_schema = ToolInput::Schema(schema).json_schema(&mut Budget::new(SCHEMA_BYTES))?;

        Ok(Self { name, capabilities, params_schema })
    }
}

/// Written here, as `ListMounts` is a kind of a build without tools too.
impl ToolSpec for ListMounts {
    const NAME: &'static str = "list_mounts";
    const DOC: &'static str = "Lists the mounts `read_file` and `write_file` take: each kind's name, what it allows, \
        and the JSON Schema of its `params`.";
    type Input = Self;
    type Output = MountListOutput;
}

/// What the tool is made from: nothing.
#[derive(Debug, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.list_mounts_tool_config")]
pub struct ListMountsToolConfig;

/// The tool `list_mounts`: asks [`Files`] for the mounts registered, and answers each kind's name, what it allows, and
/// the JSON Schema of its target.
#[derive(Debug, Plain)]
#[kind(name = "aether.files.list_mounts_tool")]
pub struct ListMountsTool;

/// What the tool keeps while `Files` lists: the call.
#[derive(Bound)]
#[kind(name = "aether.files.tool_listing")]
pub struct Listing {
    held: Held<Called>,
}

#[tools(host, async)]
#[actor(parent = Anywhere, depends(Files))]
impl ListMountsTool {
    fn begin(_: ListMountsToolConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tool(spec)]
    fn list_mounts(list: ListMounts, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let (held, later) = turn.hold();
        turn.to(path::<Files>(())).ask(&list, &Listing { held })?;

        Ok(Reply::Later(later))
    }

    #[answer]
    fn listed(
        &mut self,
        (answered, Listing { held }): (Answered<MountsListed>, Listing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let called = match answered {
            Answered::Yes(MountsListed { mounts }) => output(mounts, turn)?,
            Answered::No(_) => refused("`Files` did not answer"),
        };
        turn.answer(held, &called)?;

        Ok(())
    }
}

/// What the tool answers of the kinds `mounts`.
fn output(mounts: Vec<MountInfo>, turn: &mut Turn<'_, ListMountsTool>) -> Result<Called, Fault> {
    let listed: Result<Vec<MountListing>, JsonError> = mounts.into_iter().map(MountListing::of).collect();
    let mounts = match listed {
        Ok(mounts) => mounts,
        Err(error) => return Ok(Called::Refused(text!("a mount's schema has no JSON Schema: {error}"))),
    };
    let bytes = to_bytes(&MountListOutput { mounts })?;

    Ok(Called::output(turn, bytes))
}
