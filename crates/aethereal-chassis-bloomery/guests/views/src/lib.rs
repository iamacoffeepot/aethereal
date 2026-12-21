//! Bloomery's genesis vocabulary and views bundle: [`Release`], [`ReleaseVersion`], [`DeskRequested`],
//! [`GenesisView`], [`BuildView`], [`BranchView`], and `SessionView` (ADR-0065, ADR-0069, ADR-0071).

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod branch;
mod build;
mod desk;
mod release;
mod version;
mod view;

pub use branch::{BranchHead, BranchQuery, BranchSnapshot, BranchView, desk_branch, is_source_head};
pub use build::{
    BASE_LAYER, BuildDeployed, BuildEntry, BuildQuery, BuildSnapshot, BuildView, Deployment, SABI_TOOLCHAIN,
};
pub use desk::{
    BASELINE_SLOT, DeskId, DeskLife, DeskPrewarm, DeskRequested, DeskSession, DeskSessions, InspectedElement, PickPin,
    PinTarget, ScreenOf, Stroke, WORKER_SESSION_PREFIX, WORKSPACE_SLOT, WorkerDispatched, WorkerKind,
    format_attachment_badge, format_desk_prompt, is_worker_session,
};
pub use release::{
    ACTIVE_REACTORS, BACKDROP_SCREEN, BRANCH_PREFIX, DEFAULT_SHELL_SCREEN, DEPLOYED_SOURCE, MAIN_SOURCE, RELEASE_HEAD,
    Release, TREE_PROGRAMS_KEY, UPSTREAM_SOURCE,
};
pub use version::{ReleaseVersion, VersionError};
pub use view::{GenesisQuery, GenesisSnapshot, GenesisView};

#[cfg(feature = "bundle")]
aethereal_bloomery_reactor::views!(aethereal_bloomery_llm::SessionView, GenesisView, BuildView, BranchView);
