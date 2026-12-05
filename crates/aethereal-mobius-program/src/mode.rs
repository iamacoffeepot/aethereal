//! A program's mode as a type: what its [`Env`](crate::Env) offers it, checked as it builds (ADR-0064, §2, §7).
//!
//! A program names its mode as [`Pure`] or [`Sampled`], each written into its bundle's manifest as the [`Mode`] it
//! stands for. Only a sampled program's environment calls on effects, so a pure program that asks for one does not
//! build; a driver refuses one all the same, for a module not built from this crate.

use crate::Mode;

/// The mode of a program that is deterministic over its program, its input, and the immutable artifacts it reads: its
/// environment reads and stages, and nothing else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Pure;

/// The mode of a program that calls on effects its host mediates, the clock among them: it runs each time it is asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Sampled;

/// A program's mode as a type, [`Pure`] or [`Sampled`], and the [`Mode`] its manifest declares. Sealed: there are only
/// these two.
pub trait ProgramMode: sealed::Sealed + 'static {
    /// The mode its manifest declares.
    const MODE: Mode;
}

impl ProgramMode for Pure {
    const MODE: Mode = Mode::Pure;
}

impl ProgramMode for Sampled {
    const MODE: Mode = Mode::Sampled;
}

mod sealed {
    /// What only this crate's modes are.
    pub trait Sealed {}

    impl Sealed for super::Pure {}
    impl Sealed for super::Sampled {}
}
