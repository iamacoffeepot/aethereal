//! The engine's own tool `engine_stats`, which reads the engine's memory against its limits, and the largest guests
//! and longest backlogs by path (ADR-0053). What it takes and answers is plain data; the worker that serves it is the
//! `host` feature's.

use crate::ToolSpec;
use aethereal_data::{Plain, Str};
use alloc::vec::Vec;

/// Asks for the engine's memory against its limits, with at most `most` of its largest guests and longest backlogs.
/// The tool reads a field left out as its fallback, which the field's doc names.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.read_engine_stats")]
pub struct ReadEngineStats {
    /// The most guests, and the most backlogs, named: none for 8, the most the engine keeps.
    #[flag]
    pub most: Option<u32>,
}

/// The engine's memory against its limits, as the agent reads it (ADR-0053).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.engine_figures")]
pub struct EngineFigures {
    /// The memory the program holds, as its chassis reads it.
    pub process: ProcessMemory,
    /// The bytes the blob store holds, against the most it may.
    pub blobs: Meter,
    /// The most bytes any one actor holds unsent, against its most: none against none when no actor holds any.
    pub backlog: Meter,
    /// The bytes of every guest's memory, added up.
    pub guest_bytes: u64,
    /// The guests with the most memory, the most first.
    pub largest_guests: Vec<GuestFigure>,
    /// The actors holding the most bytes unsent, the most first.
    pub longest_backlogs: Vec<BacklogFigure>,
}

/// The memory the program holds, as the agent reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.process_memory")]
pub enum ProcessMemory {
    /// The bytes resident in memory, as the operating system counts them.
    Resident { bytes: u64 },
    /// The bytes of the script heap the browser reports for the page.
    Heap { bytes: u64 },
    /// The chassis reads no figure.
    Unknown,
}

/// Bytes held against the most that may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.meter")]
pub struct Meter {
    pub bytes: u64,
    pub most: u64,
}

/// One guest's memory: an instance of one blob's code in one part of the engine, named by the first actor that runs
/// in it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.guest_figure")]
pub struct GuestFigure {
    /// The first actor's path, or its id in hex when the engine no longer remembers its name.
    pub actor: Str,
    pub bytes: u64,
    /// How many actors run in it.
    pub actors: u32,
}

/// The bytes one actor holds unsent, against the most it may.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.backlog_figure")]
pub struct BacklogFigure {
    /// The actor's path, or its id in hex when the engine no longer remembers its name.
    pub actor: Str,
    pub bytes: u64,
    pub most: u64,
}

/// `engine_stats`. The most it names of each is the engine's, which a test holds it to.
impl ToolSpec for ReadEngineStats {
    const NAME: &'static str = "engine_stats";
    const DOC: &'static str = "Reads the engine's memory against its limits. It reads them as the step began: \
        `process`, the program's memory as its chassis reads it (resident on a native host, the script heap a browser \
        reports, or unknown); `blobs`, the bytes the blob store holds against its most; `backlog`, the most bytes any \
        one actor holds unsent against its most; `guest_bytes`, every guest's memory added up; and the guests with the \
        most memory and the actors holding the most bytes unsent, each by path, the most first, at most `most` of \
        each (8 when left out, and never more).";
    type Input = Self;
    type Output = EngineFigures;
}
