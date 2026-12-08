//! Bloomery's genesis vocabulary and Mobius views bundle: [`Release`], [`ReleaseVersion`], [`DeskRequested`],
//! [`GenesisView`], and `SessionView` (ADR-0065, ADR-0069).

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod desk;
mod release;
mod version;
mod view;

pub use desk::{
    BASELINE_SLOT, DeskId, DeskLife, DeskRequested, DeskSession, DeskSessions, InspectedElement, PickPin, PinTarget,
    ScreenOf, Stroke, WORKSPACE_SLOT, format_attachment_badge, format_desk_prompt,
};
pub use release::{
    ACTIVE_REACTORS, DEFAULT_SHELL_SCREEN, MAIN_SOURCE, RELEASE_HEAD, Release, TREE_PROGRAMS_KEY, UPSTREAM_SOURCE,
};
pub use version::{ReleaseVersion, VersionError};
pub use view::{GenesisQuery, GenesisSnapshot, GenesisView};

#[cfg(feature = "bundle")]
aethereal_mobius_reactor::views!(aethereal_mobius_llm::SessionView, GenesisView);
