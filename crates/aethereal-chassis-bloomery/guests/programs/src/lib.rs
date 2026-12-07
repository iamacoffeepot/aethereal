//! Bloomery's genesis Mobius tree tools bundle: `list_tree`, `read_file`, `edit_file`, and `diff_trees`
//! (ADR-0064, ADR-0068).

#![no_std]
#![forbid(unsafe_code)]

#[cfg(not(feature = "bundle"))]
extern crate std;

#[cfg(feature = "bundle")]
aethereal_mobius_program::bundle!(
    aethereal_mobius_tree::programs::ListTree,
    aethereal_mobius_tree::programs::ReadFile,
    aethereal_mobius_tree::programs::EditFile,
    aethereal_mobius_tree::programs::DiffTrees
);
