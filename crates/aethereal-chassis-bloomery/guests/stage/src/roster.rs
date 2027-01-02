//! Durable Projects-sidebar roster: which projects are active, archived, or soft-deleted, journaled so a cold restart
//! neither restores nor rebuilds a project its owner put away.

pub use aethereal_bloomery_build::{ProjectRosterChanged, ProjectRosterState};
use aethereal_data::Plain;

/// Sent by `Boot` on startup to [`crate::ReviewQueue`] so it hears each [`ProjectRosterChanged`] made while the
/// program runs and restores shelved stages immediately when brought back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.subscribe_project_roster")]
pub struct SubscribeProjectRoster;
