//! Why a route is refused as the router is built (ADR-0035).

use aethereal_data::{BoundedStr, Plain};
use core::error::Error;
use core::fmt;

/// The most bytes of a route's pattern: a route longer is refused as the router is built (ADR-0062).
pub const ROUTE_PATTERN_BYTES: usize = 128;

/// A route's pattern: a `Str` of at most [`ROUTE_PATTERN_BYTES`], a literal borrowed as the route writes it
/// (ADR-0062).
pub type RoutePattern = BoundedStr<ROUTE_PATTERN_BYTES>;

/// Why a route is refused as the router is built, so the stack fails its `begin`, with this as its fault, and the
/// program does not start.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.http.unroutable")]
pub enum Unroutable {
    /// `pattern` matches a path `other` does, for one method.
    Overlaps { pattern: RoutePattern, other: RoutePattern },
    /// `pattern` is not `/` and then segments, or a capture in it is not a whole segment, or its name is empty or
    /// named twice.
    Malformed { pattern: RoutePattern },
    /// The `{names}` in `pattern` are not the names its captures type reads, in its order.
    Uncaptured { pattern: RoutePattern },
    /// A pattern of `bytes` bytes is past [`ROUTE_PATTERN_BYTES`]: it is named by its length, as it does not fit to be
    /// named whole.
    TooLong { bytes: u32 },
}

impl fmt::Display for Unroutable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Overlaps { pattern, other } => {
                write!(f, "the route `{pattern}` matches a path the route `{other}` does, for the same method")
            }
            Self::Malformed { pattern } => {
                write!(f, "the route `{pattern}` is not `/` and then segments, each a literal or a whole `{{name}}`")
            }
            Self::Uncaptured { pattern } => {
                write!(f, "the captures of the route `{pattern}` are not the names its captures type reads")
            }
            Self::TooLong { bytes } => {
                write!(f, "a route's pattern of {bytes} bytes is past the {ROUTE_PATTERN_BYTES} a pattern holds")
            }
        }
    }
}

impl Error for Unroutable {}
