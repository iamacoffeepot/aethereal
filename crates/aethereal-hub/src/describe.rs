//! The hub's own tool `describe_hub`, which answers the commit the hub was built from and the link revision it speaks
//! (ADR-0038), so an agent can tell which tools and fixes the hub it talks to has.

use aethereal_actor::{Anywhere, Fault, actor};
use aethereal_data::{Plain, Str};
use aethereal_link::REVISION;
use aethereal_tools::{ToolSpec, tools};

/// The commit the build script read: empty when it read none.
const COMMIT: &str = env!("AETHEREAL_BUILD_COMMIT");

/// Asks what the hub was built from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "aether.hub.describe_hub")]
#[tool(
    output = HubBuild,
    doc = "Describes this hub's build: `source`, the git commit it was built from, or `Unknown` when it was built \
           where git read none; and `link_revision`, the revision of the link it speaks, which every engine linked to \
           it speaks too, as an engine of another is refused.",
)]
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

#[tools(host)]
#[actor(parent = Anywhere)]
impl DescribeHubTool {
    fn begin(_: DescribeHubToolConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tool(spec)]
    fn describe_hub(&self, _: DescribeHub) -> HubBuild {
        HubBuild { source: Source::built(), link_revision: REVISION }
    }
}
