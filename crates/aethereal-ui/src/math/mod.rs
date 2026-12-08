//! Native LaTeX math parsing, 2D box layout, and widget rendering (zero external dependencies, `wasm32`-clean).
//!
//! Used both standalone via [`Math`] and inside [`crate::markdown::Markdown`] for display (`$$...$$`) and inline
//! (`$...$`) LaTeX math expressions.

pub mod ast;
pub mod layout;
pub mod parse;
pub mod symbols;
#[cfg(test)]
mod tests;
pub mod widget;

pub use ast::{AccentKind, AtomStyle, Delimiter, MathNode, MatrixKind};
pub use layout::{MathBox, MathOp, layout};
pub use parse::{MOST_MATH_DEPTH, parse};
pub use symbols::format_inline;
pub use widget::Math;
