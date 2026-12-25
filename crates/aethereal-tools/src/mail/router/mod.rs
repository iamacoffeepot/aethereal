//! Typed tool dispatch for actors serving [`Tooling`](crate::Tooling) calls.
//!
//! A [`ToolRouter`] registers each tool once with its Rust input and output types, derives the matching [`ToolSheet`]s
//! for offering, and dispatches incoming [`Call`] requests by name: decoding the input blob within a byte budget,
//! invoking the typed handler, and encoding the output (or mapping refusals and faults cleanly).

#[cfg(all(test, feature = "host"))]
mod tests;

use crate::{Call, Called, ToolImage, ToolOutput, ToolSheet, ToolSpec};
use aethereal_actor::{Fault, Turn};
use aethereal_data::config::Flagged;
use aethereal_data::{Budget, EncodeError, Plain, Str, from_bytes, text, to_bytes};
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::fmt;

/// Default decode budget in bytes for [`ToolRouter`] input payloads (64 KiB).
pub const DEFAULT_DECODE_BUDGET_BYTES: usize = 1 << 16;

/// Typed handler function registered on a [`ToolRouter`] for actor `A`, input `In`, and output `Out`.
pub type ToolHandler<A, In, Out> = fn(&mut A, In, &mut Turn<'_, A>) -> Result<Out, ToolError>;

/// Failure returned by a typed [`ToolRouter`] handler.
///
/// [`ToolError::Refused`] maps to [`Called::Refused`] so the caller can read the reason and recover, while
/// [`ToolError::Fault`] propagates out of [`ToolRouter::dispatch`] as an actor turn [`Fault`].
#[derive(Debug)]
pub enum ToolError {
    /// The tool refused the call with a human-readable reason for the caller.
    Refused(Str),
    /// An engine or turn fault that aborts the actor turn.
    Fault(Fault),
}

impl ToolError {
    /// Constructs a refusal with `reason`.
    #[must_use]
    pub const fn refused(reason: Str) -> Self {
        Self::Refused(reason)
    }
}

impl From<Str> for ToolError {
    fn from(reason: Str) -> Self {
        Self::Refused(reason)
    }
}

impl From<Fault> for ToolError {
    fn from(fault: Fault) -> Self {
        Self::Fault(fault)
    }
}

impl From<EncodeError> for ToolError {
    fn from(error: EncodeError) -> Self {
        Self::Fault(Fault::from(error))
    }
}

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(reason) => f.write_str(reason.as_str()),
            Self::Fault(fault) => write!(f, "{fault:?}"),
        }
    }
}

/// Output type a [`ToolRouter`] handler can return: any [`Plain`] value (encoded into a reply blob) or a
/// [`ToolImage`] (PNG bytes plus companion text).
pub trait ToolResponse: ToolOutput + 'static {
    /// Encodes `self` into a [`Called`] reply using `turn`'s blob arena.
    fn into_called<A>(self, turn: &mut Turn<'_, A>) -> Result<Called, Fault>;
}

impl<T: Plain + 'static> ToolResponse for T {
    fn into_called<A>(self, turn: &mut Turn<'_, A>) -> Result<Called, Fault> {
        let bytes = to_bytes(&self)?;

        Ok(Called::output(turn, bytes))
    }
}

impl ToolResponse for ToolImage {
    fn into_called<A>(self, turn: &mut Turn<'_, A>) -> Result<Called, Fault> {
        Ok(Called::image(turn, self.png, self.text))
    }
}

type DispatchFn<A> = dyn Fn(&mut A, &Call, &mut Turn<'_, A>) -> Result<Called, Fault> + Send + Sync;

struct Route<A> {
    sheet: ToolSheet,
    handler: Box<DispatchFn<A>>,
}

/// Typed dispatcher for an actor `A` serving [`Tooling`](crate::Tooling) calls.
///
/// Register handlers with [`Self::tool`], [`Self::tool_with_budget`], [`Self::tool_flagged`], or [`Self::tool_spec`],
/// publish [`Self::sheets`] when offering tools, and route incoming [`Call`] messages with [`Self::dispatch`].
pub struct ToolRouter<A> {
    routes: Vec<Route<A>>,
}

impl<A> Default for ToolRouter<A> {
    fn default() -> Self {
        Self::new()
    }
}

impl<A> fmt::Debug for ToolRouter<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = self.routes.iter().map(|route| route.sheet.name.as_str()).collect();

        f.debug_struct("ToolRouter").field("tools", &names).finish()
    }
}

impl<A> ToolRouter<A> {
    /// Creates an empty router with no registered tools.
    #[must_use]
    pub const fn new() -> Self {
        Self { routes: Vec::new() }
    }

    /// Registers a typed tool with the default input decode budget ([`DEFAULT_DECODE_BUDGET_BYTES`]).
    ///
    /// If a tool with the same `name` is already registered, its route and sheet are replaced in place so
    /// [`Self::sheets`] never emits duplicate names.
    #[must_use]
    pub fn tool<In, Out>(self, name: Str, description: Str, handler: ToolHandler<A, In, Out>) -> Self
    where
        A: 'static,
        In: Plain + 'static,
        Out: ToolResponse,
    {
        self.tool_with_budget(name, description, DEFAULT_DECODE_BUDGET_BYTES, handler)
    }

    /// Registers a typed tool with an explicit input decode budget in bytes.
    ///
    /// If a tool with the same `name` is already registered, its route and sheet are replaced in place so
    /// [`Self::sheets`] never emits duplicate names.
    #[must_use]
    pub fn tool_with_budget<In, Out>(
        self,
        name: Str,
        description: Str,
        decode_budget_bytes: usize,
        handler: ToolHandler<A, In, Out>,
    ) -> Self
    where
        A: 'static,
        In: Plain + 'static,
        Out: ToolResponse,
    {
        let sheet = ToolSheet::json::<In>(name, description, Out::output());

        self.insert_route(sheet, decode_budget_bytes, handler)
    }

    /// Registers a typed tool whose input derives `Flagged` for command-line flag parsing (ADR-0053), using
    /// [`DEFAULT_DECODE_BUDGET_BYTES`].
    #[must_use]
    pub fn tool_flagged<In, Out>(self, name: Str, description: Str, handler: ToolHandler<A, In, Out>) -> Self
    where
        A: 'static,
        In: Plain + Flagged + 'static,
        Out: ToolResponse,
    {
        let sheet = ToolSheet::of::<In>(name, description, Out::output());

        self.insert_route(sheet, DEFAULT_DECODE_BUDGET_BYTES, handler)
    }

    /// Registers a typed tool described by a [`ToolSpec`], using [`DEFAULT_DECODE_BUDGET_BYTES`].
    #[must_use]
    pub fn tool_spec<S>(self, handler: ToolHandler<A, S::Input, S::Output>) -> Self
    where
        A: 'static,
        S: ToolSpec,
        S::Input: 'static,
        S::Output: ToolResponse,
    {
        let sheet = ToolSheet::json_spec::<S>();

        self.insert_route(sheet, DEFAULT_DECODE_BUDGET_BYTES, handler)
    }

    /// Returns the [`ToolSheet`]s for every registered tool in registration order.
    #[must_use]
    pub fn sheets(&self) -> Vec<ToolSheet> {
        self.routes.iter().map(|route| route.sheet.clone()).collect()
    }

    /// Number of tools registered in this router.
    #[must_use]
    pub fn len(&self) -> usize {
        self.routes.len()
    }

    /// Whether no tools are registered in this router.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.routes.is_empty()
    }

    /// Whether a tool named `name` is registered in this router.
    #[must_use]
    pub fn contains(&self, name: &str) -> bool {
        self.routes.iter().any(|route| route.sheet.name.as_str() == name)
    }

    /// Dispatches `call` to the matching registered handler.
    ///
    /// Unknown tool names, malformed input payloads, decode-budget overruns, and [`ToolError::Refused`] handler
    /// results all answer `Ok(Called::Refused(_))`. Only [`ToolError::Fault`] and reply encoding errors propagate as
    /// `Err(Fault)`.
    pub fn dispatch(&self, actor: &mut A, call: &Call, turn: &mut Turn<'_, A>) -> Result<Called, Fault> {
        let found = self.routes.iter().find(|route| route.sheet.name.as_str() == call.tool.as_str());
        let Some(route) = found else {
            let tool = &call.tool;
            return Ok(Called::Refused(text!("unknown tool `{tool}`")));
        };

        (route.handler)(actor, call, turn)
    }

    fn insert_route<In, Out>(
        mut self,
        sheet: ToolSheet,
        decode_budget_bytes: usize,
        handler: ToolHandler<A, In, Out>,
    ) -> Self
    where
        A: 'static,
        In: Plain + 'static,
        Out: ToolResponse,
    {
        let tool_name = sheet.name.clone();
        let boxed: Box<DispatchFn<A>> = Box::new(move |actor, call, turn| {
            let bytes = turn.read(&call.input);
            let mut budget = Budget::new(decode_budget_bytes);
            let input = match from_bytes::<In>(bytes, &mut budget) {
                Ok(input) => input,
                Err(error) => {
                    return Ok(Called::Refused(text!("invalid input for `{tool_name}`: {error}")));
                }
            };

            match handler(actor, input, turn) {
                Ok(output) => output.into_called(turn),
                Err(ToolError::Refused(reason)) => Ok(Called::Refused(reason)),
                Err(ToolError::Fault(fault)) => Err(fault),
            }
        });

        let route = Route { sheet, handler: boxed };
        if let Some(existing) = self.routes.iter_mut().find(|entry| entry.sheet.name == route.sheet.name) {
            *existing = route;
        } else {
            self.routes.push(route);
        }

        self
    }
}
