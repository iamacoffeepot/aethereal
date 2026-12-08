//! Bloomery's genesis Mobius tools bundle: the tree tools `list_tree`, `read_file`, `edit_file`, and `diff_trees`
//! (ADR-0064, ADR-0068), and [`BoardScreens`], the board's `list_screens` read through the engine's tools effect.

#![no_std]
#![forbid(unsafe_code)]

#[cfg(not(feature = "bundle"))]
extern crate std;

mod board;

pub use board::BoardScreens;

#[cfg(feature = "bundle")]
aethereal_mobius_program::bundle!(
    aethereal_mobius_tree::programs::ListTree,
    aethereal_mobius_tree::programs::ReadFile,
    aethereal_mobius_tree::programs::EditFile,
    aethereal_mobius_tree::programs::DiffTrees,
    BoardScreens
);
