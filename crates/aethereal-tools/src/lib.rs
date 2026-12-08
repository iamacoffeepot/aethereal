//! Tools (ADR-0037, ADR-0038, ADR-0053): workers that take bytes of a schema and answer bytes of another, and what a
//! root that holds them checks of each; and the engine's own, which read its log and its memory.
//!
//! A tool is written in the crate it belongs to, as a [`Tool`], and speaks [`Tooling`]. A [`Holder`] takes each
//! [`Offer`] of tools, and asks each call of the worker that offered it: `Mcp` in a hub, [`Tools`] in an engine. A
//! program lists its tools in one root, [`Toolbox`], which stands each up and offers it to the holder its type names.
//!
//! An engine holds its tools whether or not it links to a hub: any actor may [`ListTools`] or [`CallTool`] of
//! [`Tools`], or [`Subscribe`] to hear each change to what it holds, as `Link` does to hand the set to its hub.
//!
//! A tool's sheet carries the flags its input's fields mark, so a line typed at the dev overlay's console is read into
//! its input, and its answer printed, by [`CommandLine`] and [`print_value`] (ADR-0053).
//!
//! The crate has no HTTP and no TCP, so a capability's `tools` feature brings in neither.
//!
//! What a tool is, its [`ToolSpec`], is plain data the crate builds with no feature: a tool's name, what it does, and
//! the types it takes and answers. Without its default `host` feature the crate is that alone, `no_std` over
//! `aethereal-data`, with the engine's own tools' inputs and outputs, so a program that only calls tools, such as a
//! Bloomery module, names them from the crate that owns them. Every worker, holder, and command line is `host`'s.

#![cfg_attr(not(feature = "host"), no_std)]

extern crate alloc;

#[cfg(feature = "host")]
mod command;
#[cfg(feature = "host")]
mod holder;
#[cfg(feature = "host")]
mod input;
#[cfg(feature = "host")]
mod list_bound;
mod logs;
#[cfg(feature = "host")]
mod scoped;
mod spec;
mod stats;
#[cfg(feature = "host")]
mod table;
#[cfg(feature = "host")]
mod tool;
#[cfg(feature = "host")]
mod toolbox;
#[cfg(feature = "host")]
mod tooling;
#[cfg(feature = "host")]
mod tools;
mod tuning;

#[cfg(feature = "host")]
pub use command::{
    CommandError, CommandLine, FlagsFault, Usage, first_sentence, help_listing, print_image, print_value, split_words,
};
#[cfg(feature = "host")]
pub use holder::Holder;
#[cfg(feature = "host")]
pub use input::ToolInput;
#[cfg(feature = "host")]
pub use list_bound::{ListBoundFault, list_bound};
pub use logs::{ActorLog, LogEntry, LogLevel, LoggedEntry, ReadLog, ReadRecent, RecentEntry, RecentLog};
#[cfg(feature = "host")]
pub use logs::{LogsTool, LogsToolConfig, spoken_name};
#[cfg(feature = "host")]
pub use scoped::{ScopedTables, ToolScope};
pub use spec::{Done, Output, ToolImage, ToolOutput, ToolReplyError, ToolSpec};
pub use stats::{BacklogFigure, EngineFigures, GuestFigure, Meter, ProcessMemory, ReadEngineStats};
#[cfg(feature = "host")]
pub use stats::{EngineStatsTool, EngineStatsToolConfig};
#[cfg(feature = "host")]
pub use table::{HeldOutput, HeldTool, Table};
#[cfg(feature = "host")]
pub use tool::{Tool, ToolList};
#[cfg(feature = "host")]
pub use toolbox::{Offering, Toolbox, ToolboxConfig, Unlisted};
#[cfg(feature = "host")]
pub use tooling::{
    Call, Called, Caller, Offer, OfferScoped, Offered, ToolFlag, ToolSheet, Tooling, Typed, Withdraw, WithdrawScoped,
};
#[cfg(feature = "host")]
pub use tools::{CallTool, Forwarding, ListTools, Sheets, Subscribe, Tools, ToolsSettings};
pub use tuning::{About, ActorTuning, FieldsSet, ListTuning, Listed, TuneFields, TuningList};
#[cfg(feature = "host")]
pub use tuning::{Reading, Setting, TunableList, TuningTool, TuningToolConfig};
