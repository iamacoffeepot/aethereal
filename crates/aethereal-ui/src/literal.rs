//! What a string literal set on a field in markup becomes (ADR-0056: Markup, ADR-0062): `Tab { title: "Items" }` sets
//! a field of whatever type takes a literal, as the field's type says. A [`Str`] borrows the literal, allocating
//! nothing; a `String`, kept for a widget that edits its text, copies it. There is deliberately no conversion from a
//! `&str` that is not a literal, so text made at runtime reaches a `Str` field only as a `Str` its maker chose how to
//! make.
//!
//! A literal with holes, `Tab { title: "Tab {index}" }`, is formatted as the view builds, through [`Template`]: a
//! `Str` writes it inline up to its inline room, without allocating, and a `String` writes it to the heap. A field of
//! any other type takes no template, so one set from a borrowed `&'static str` cannot be handed text made at runtime.

use crate::svg::SvgSource;
use aethereal_data::Str;
use std::fmt;

/// A type a string literal in markup sets: what `view!` writes a literal field's value through.
pub trait Literal {
    /// The literal `text`, as this type holds it.
    fn literal(text: &'static str) -> Self;
}

impl Literal for Str {
    fn literal(text: &'static str) -> Self {
        Self::from_static(text)
    }
}

impl Literal for String {
    fn literal(text: &'static str) -> Self {
        Self::from(text)
    }
}

impl Literal for &'static str {
    fn literal(text: &'static str) -> Self {
        text
    }
}

impl Literal for SvgSource {
    fn literal(text: &'static str) -> Self {
        Self::from(text)
    }
}

/// A type a string literal with holes in markup sets: what `view!` writes a templated field's value through.
#[diagnostic::on_unimplemented(
    message = "a string with holes sets a `Str` or a `String` field, not `{Self}`",
    label = "this field's type takes a literal alone",
    note = "a field of this type takes a literal without holes, or a reference to a value made in Rust"
)]
pub trait Template {
    /// The text `args` formats, as this type holds it.
    fn template(args: fmt::Arguments<'_>) -> Self;
}

impl Template for Str {
    fn template(args: fmt::Arguments<'_>) -> Self {
        Self::from_args(args)
    }
}

impl Template for String {
    fn template(args: fmt::Arguments<'_>) -> Self {
        fmt::format(args)
    }
}
