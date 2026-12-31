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
//! Bloomery module, names them from the crate that owns them. Its `mail` feature adds what runs over the actor runtime
//! alone: [`Tooling`] and its kinds, the [`Holder`]s' [`Table`], the [`CommandLine`], and [`Tools`] itself, its one
//! state in every build, so its kind is the same to a guest that names it as to the host that runs it (ADR-0006).
//! `host` adds what stands on the substrate: each [`Tool`]'s worker, the [`Toolbox`] that offers them, and the root's
//! bootstrap.

#![cfg_attr(not(feature = "mail"), no_std)]
#![cfg_attr(
    not(feature = "host"),
    allow(
        rustdoc::broken_intra_doc_links,
        reason = "the workers, the toolbox, and the bootstrap, named above, are `host`'s"
    )
)]

extern crate alloc;
extern crate self as aethereal_tools;

#[cfg(feature = "host")]
mod host;
mod logs;
#[cfg(feature = "mail")]
mod mail;
mod spec;
mod stalls;
mod stats;
mod tuning;

pub use aethereal_tools_derive::ToolSpec;
#[cfg(feature = "mail")]
pub use aethereal_tools_derive::tools;
#[cfg(feature = "host")]
pub use host::*;
pub use logs::{ActorLog, LogEntry, LogLevel, LoggedEntry, ReadLog, ReadRecent, RecentEntry, RecentLog};
#[cfg(feature = "mail")]
pub use mail::*;
pub use spec::{Done, Output, ToolAnswer, ToolAnswered, ToolImage, ToolOutput, ToolReplyError, ToolSpec};
pub use stalls::{
    DEFAULT_STALLS, ReadRecentStalls, RecentStallsReport, StallDetail, StallEntry, StallHopEntry, StallOrder,
    StallTurnEntry,
};
pub use stats::{BacklogFigure, EngineFigures, GuestFigure, Meter, ProcessMemory, ReadEngineStats};
pub use tuning::{About, ActorTuning, FieldsSet, ListTuning, Listed, TuneFields, TuningList};

#[cfg(feature = "mail")]
#[doc(hidden)]
pub mod __derive {
    #[cfg(feature = "host")]
    pub use crate::Tool;
    pub use crate::{
        Call, Called, Caller, DEFAULT_DECODE_BUDGET_BYTES, Done, ToolError, ToolOutput, ToolResponse, ToolSheet,
        ToolSpec, Tooling,
    };
    pub use aethereal_actor::{ActorRef, Fault, ProtocolRef, Reply, Turn};
    pub use aethereal_data::{Budget, Plain, Str, from_bytes, text};
    pub use alloc::vec;
    pub use alloc::vec::Vec;

    /// Decodes a tool call's input payload within `budget_bytes`, mapping decode errors to `Called::Refused`.
    pub fn decode_input<T: Plain, A>(
        call: &Call,
        turn: &Turn<'_, A>,
        tool_name: &str,
        budget_bytes: usize,
    ) -> Result<T, Called> {
        let mut budget = Budget::new(budget_bytes);
        from_bytes::<T>(turn.read(&call.input), &mut budget)
            .map_err(|fault| Called::Refused(text!("the input of `{tool_name}`: {fault}")))
    }

    /// Encodes a bare `ToolResponse` output value into a `Called` reply.
    pub fn encode_value<Out: ToolResponse, A>(output: Out, turn: &mut Turn<'_, A>) -> Result<Called, Fault> {
        output.into_called(turn)
    }

    /// Encodes a `Result<Out, E>` handler return into `Result<Called, Fault>`.
    pub fn encode_result<Out: ToolResponse, E: Into<ToolError>, A>(
        result: Result<Out, E>,
        turn: &mut Turn<'_, A>,
    ) -> Result<Called, Fault> {
        match result {
            Ok(output) => output.into_called(turn),
            Err(error) => match error.into() {
                ToolError::Refused(reason) => Ok(Called::Refused(reason)),
                ToolError::Fault(fault) => Err(fault),
            },
        }
    }

    /// Maps a `Result<Called, E>` handler return into `Result<Called, Fault>`.
    pub fn encode_called_result<E: Into<ToolError>>(result: Result<Called, E>) -> Result<Called, Fault> {
        match result {
            Ok(called) => Ok(called),
            Err(error) => match error.into() {
                ToolError::Refused(reason) => Ok(Called::Refused(reason)),
                ToolError::Fault(fault) => Err(fault),
            },
        }
    }

    /// Builds the refusal reply for an unrecognized tool name.
    #[must_use]
    pub fn unknown_tool(name: &Str) -> Called {
        Called::Refused(text!("unknown tool `{name}`"))
    }
}
