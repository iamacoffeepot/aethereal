//! What a string literal set on a field in markup becomes (ADR-0056: Markup, ADR-0062): `Tab { title: "Items" }` sets
//! a field of whatever type takes a literal, as the field's type says. A [`Str`] borrows the literal, allocating
//! nothing; a `String`, kept for a widget that edits its text, copies it. There is deliberately no conversion from a
//! `&str` that is not a literal, so text made at runtime reaches a `Str` field only as a `Str` its maker chose how to
//! make.

use crate::svg::SvgSource;
use aethereal_data::Str;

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
