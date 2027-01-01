//! Durable Projects-sidebar roster: which projects are active, archived, or soft-deleted, journaled so a cold restart
//! neither restores nor rebuilds a project its owner put away.

use aethereal_bloomery_journal::ProjectId;
use aethereal_data::{Migrate, Plain};

/// Where one project stands in the Projects sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.project_roster_state")]
pub enum ProjectRosterState {
    /// Listed among the active projects, restored and kept up to date at boot.
    Active,
    /// Listed in the collapsible `Archived (N)` section; boot leaves it alone.
    Archived,
    /// Soft-deleted: listed nowhere, recoverable via `/restore-project`; boot leaves it alone.
    Deleted,
}

/// Durable journal event moving a project between `Active`, `Archived`, and `Deleted`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.stage.project_roster_changed")]
pub struct ProjectRosterChanged {
    pub project: ProjectId,
    pub state: ProjectRosterState,
}

/// Sent by `Boot` once it has scanned the journal, so [`StageBus`](super::StageBus) and `Desk` list the projects put
/// away in earlier launches.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.sync_project_roster")]
pub struct SyncProjectRoster {
    pub entries: Vec<ProjectRosterChanged>,
}

/// Sent by `Boot` on startup so it hears each [`ProjectRosterChanged`] made while the program runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.subscribe_project_roster")]
pub struct SubscribeProjectRoster;
