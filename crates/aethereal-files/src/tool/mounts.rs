//! The tool that lists the mounts registered (ADR-0032, ADR-0037).

use crate::{Files, ListMounts, MountCapabilities, MountInfo, MountsListed};
use aethereal_actor::{Answered, Anywhere, Fault, Reply, Turn, actor, path};
use aethereal_data::{Budget, Json, JsonError, KindName, Plain, Str, text};
use aethereal_tools::{Called, ForwardedCall, ToolInput, ToolSpec, tools};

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

#[tools(host, async)]
#[actor(parent = Anywhere, depends(Files))]
impl ListMountsTool {
    fn begin(_: ListMountsToolConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tool(spec)]
    fn list_mounts(list: ListMounts, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, path::<Files>(()), &list)
    }

    #[answer]
    fn listed(
        &mut self,
        (answered, call): (Answered<MountsListed>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let output = match answered {
            Answered::Yes(MountsListed { mounts }) => listing(mounts),
            Answered::No(_) => Err(text!("`Files` did not answer")),
        };

        call.answer(turn, output)
    }
}

/// What the tool answers of the kinds `mounts`, or why it refuses.
fn listing(mounts: Vec<MountInfo>) -> Result<MountListOutput, Str> {
    mounts
        .into_iter()
        .map(MountListing::of)
        .collect::<Result<_, _>>()
        .map(|mounts| MountListOutput { mounts })
        .map_err(|error| text!("a mount's schema has no JSON Schema: {error}"))
}
