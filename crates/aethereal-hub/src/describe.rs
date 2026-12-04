//! The hub's own tool `describe_hub`, which answers the commit the hub was built from and the link revision it speaks
//! (ADR-0038), so an agent can tell which tools and fixes the hub it talks to has.

use aethereal_actor::{ActorRef, Anywhere, Fault, ProtocolRef, Turn, actor};
use aethereal_data::{Plain, Schema, SchemaNodes, Str, text, to_bytes};
use aethereal_link::REVISION;
use aethereal_tools::{Call, Called, Output, Tool, ToolSheet, Tooling};

/// The tool's name.
const DESCRIBE_HUB: &str = "describe_hub";
/// The commit the build script read: empty when it read none.
const COMMIT: &str = env!("AETHEREAL_BUILD_COMMIT");

/// Asks what the hub was built from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.describe_hub")]
pub struct DescribeHub;

/// What the hub was built from and the link revision it speaks.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.hub_build")]
pub struct HubBuild {
    pub source: Source,
    /// The revision of the link's frames: an engine that says another in its `Hello` is refused (ADR-0038).
    pub link_revision: u32,
}

/// The source a build was made from.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.source")]
pub enum Source {
    /// The git commit checked out as it was built. Changes not committed are not said.
    Commit { commit: Str },
    /// Built where git read no commit, as from a source tarball or with no git installed.
    Unknown,
}

impl Source {
    /// The source this program was built from.
    fn built() -> Self {
        if COMMIT.is_empty() {
            return Self::Unknown;
        }

        Self::Commit { commit: Str::from_static(COMMIT) }
    }
}

/// What the tool is made from: nothing.
#[derive(Debug, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.describe_hub_tool_config")]
pub struct DescribeHubToolConfig;

/// The tool `describe_hub`: answers what the hub was built from.
#[derive(Debug, Plain)]
#[kind(name = "aether.hub.describe_hub_tool")]
pub struct DescribeHubTool;

#[actor(parent = Anywhere)]
impl DescribeHubTool {
    fn begin(_: DescribeHubToolConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    /// Its input holds nothing, so it is not read.
    #[request]
    fn call(&mut self, _: Call, turn: &mut Turn<'_, Self>) -> Result<Called, Fault> {
        let build = HubBuild { source: Source::built(), link_revision: REVISION };

        Ok(Called::output(turn, to_bytes(&build)?))
    }
}

impl Tool for DescribeHubTool {
    fn sheets() -> Vec<ToolSheet> {
        vec![ToolSheet::json::<DescribeHub>(
            Str::from_static(DESCRIBE_HUB),
            text!(
                "Describes this hub's build: `source`, the git commit it was built from, or `Unknown` when it was \
             built where git read none; and `link_revision`, the revision of the link it speaks, which every engine \
             linked to it speaks too, as an engine of another is refused."
            ),
            Output::Value(SchemaNodes::of(&HubBuild::SHAPE)),
        )]
    }

    fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
        me.protocol()
    }
}
