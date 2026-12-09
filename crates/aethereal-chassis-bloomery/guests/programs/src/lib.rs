//! Bloomery's genesis tools bundle: the tree tools `list_tree`, `read_file`, `edit_file`, and `diff_trees`
//! (ADR-0064, ADR-0068), [`BoardScreens`], the board's `list_screens` read through the engine's tools effect, and the
//! build's `request_build`, `build_status`, and `publish_build` ([`RequestBuildProgram`], [`BuildStatusProgram`],
//! [`PublishBuildProgram`]) and the branches' `list_branches`, `create_branch`, and `merge_branch`
//! ([`ListBranchesProgram`], [`CreateBranchProgram`], [`MergeBranchProgram`]), read the same way (ADR-0071).

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(not(feature = "bundle"))]
extern crate std;

mod board;
mod branch;
mod build;

pub use board::BoardScreens;
pub use branch::{
    BranchMerged, CreateBranch, CreateBranchProgram, ListBranches, ListBranchesProgram, MergeBranch,
    MergeBranchProgram, MergeHow,
};
pub use build::{
    BuildPublished, BuildQueued, BuildStatus, BuildStatusProgram, DeployTarget, PublishBuild, PublishBuildProgram,
    RequestBuild, RequestBuildProgram,
};

#[cfg(feature = "bundle")]
aethereal_bloomery_program::bundle!(
    aethereal_bloomery_tree::programs::ListTree,
    aethereal_bloomery_tree::programs::ReadFile,
    aethereal_bloomery_tree::programs::EditFile,
    aethereal_bloomery_tree::programs::DiffTrees,
    BoardScreens,
    RequestBuildProgram,
    BuildStatusProgram,
    PublishBuildProgram,
    ListBranchesProgram,
    CreateBranchProgram,
    MergeBranchProgram
);
