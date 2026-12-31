//! What a `#[tool]` method of a [`tools`](crate::tools) block returns, and how it becomes the [`Called`] its caller is
//! answered.

use crate::{Called, ToolImage, ToolOutput};
use aethereal_actor::{Fault, Turn};
use aethereal_data::{EncodeError, Plain, Str, to_bytes};
use core::fmt;

/// The most bytes reading a tool's input may take, where its `#[tool]` states no `input_bytes` (64 KiB).
pub const DEFAULT_DECODE_BUDGET_BYTES: usize = 1 << 16;

/// Why a `#[tool]` method answered no output.
///
/// [`ToolError::Refused`] maps to [`Called::Refused`] so the caller can read the reason and recover, while
/// [`ToolError::Fault`] fails the worker's turn.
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

/// What a `#[tool]` method can return: any [`Plain`] value (encoded into a reply blob) or a [`ToolImage`] (PNG bytes
/// plus companion text).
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
