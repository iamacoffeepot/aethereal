//! Multi-agent view models, session stream switching, timeline restoration, and lifecycle actions for [`Desk`].

mod display;
mod lifecycle;
mod tabs;
mod timeline;

pub(crate) use timeline::{CachedAgentThread, ThreadStreamCompleteness, ThreadSyncState, TimelineSyncWatermark};

/// Default maximum timeline entries requested when opening an agent conversation.
const MAX_AGENT_TIMELINE_ITEMS: u32 = 120;
