//! The program's code (ADR-0054): one root, [`Library`], which holds the engine's one publisher and says which blob
//! each kind's head is.
//!
//! As the program starts it lists `Code` through `Files`, reads every module directly in it, and publishes the head of
//! every kind each module makes. A system that owns guests ships its modules in its own code and asks the library to
//! hold them with [`Defaults`]: a default is published only for a kind that has no head, so it never replaces code
//! in `Code`, or code published since. While the program runs, [`PublishModules`] publishes modules of `Code` again,
//! as one group, moving the heads of the kinds they make, and [`PublishBytes`] publishes modules sent as blobs the same
//! way, for an asker that holds them elsewhere than `Code`.
//!
//! The `tools` feature's `publish` asks the library to publish for an agent, and answers at once; its `upgrades` reads,
//! when the agent asks, who has moved onto each kind's head and who has not. What each takes and answers, and its
//! [`ToolSpec`](aethereal_tools::ToolSpec), is plain data built with no feature; the library's bootstrap on a host is
//! the `host` feature's. The `harness` feature's guests' code of native modules is for a test of what publishes, with no
//! runtime of guests.

#[cfg(feature = "host")]
mod bootstrap;
mod defaults;
#[cfg(feature = "harness")]
pub mod harness;
mod library;
mod publish;
mod tool;

pub use defaults::{Defaulted, Defaults};
pub use library::{CodeCompiled, CodeCompiler, CompileCode, Library, LibraryConfig};
pub use publish::{
    BytesPublished, BytesStaged, HeadBytes, Holder, Made, MadeModule, ModulesPublished, PublishBytes, PublishHook,
    PublishModules, PublishSynced, ReadHeadBytes, RegisterPublishHook, StageBytes, SyncPublish, Unloaded,
};
pub use tool::{
    BehindGuest, GuestStanding, GuestWaits, HeadRecord, HolderRecord, ModuleRecord, Publish, PublishRecord,
    ReadUpgrades, Upgrading,
};
#[cfg(feature = "tools")]
pub use tool::{LibraryTool, LibraryToolConfig};
