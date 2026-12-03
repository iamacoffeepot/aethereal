//! The design system above the widget library (ADR-0060): what makes the screens of every crate look like one program,
//! written once.
//!
//! - [`palette`]: the colours, a [`Palette`](palette::Palette) worked out once from a [`Theme`](palette::Theme) and an
//!   [`Opacity`](palette::Opacity), answering each role, a [`Surface`](palette::Surface) or an [`Ink`](palette::Ink).
//! - [`styles`]: styles that take the palette, `style: mono_small(&self.palette, Ink::Dim)`, so a screen names a role
//!   rather than repeating its colour in an extension of a style; and the measures and layouts its screens share.
//! - [`controls`]: primitives that draw what no stock widget does, and themed chrome, written in markup, each taking the
//!   palette and, where it is pressed, a [`Tone`](controls::Tone).
//! - [`icons`]: the icons every screen shares, each an [`Icon`](icons::Icon) drawn as a mark (ADR-0061) from a small SVG
//!   document of filled shapes, at any size and in its style's colour.
//!
//! It depends on the widget library and what it draws with alone, so it builds for a browser's host and inside a guest
//! as the widget library does.

#![forbid(unsafe_code)]

pub mod controls;
pub mod icons;
pub mod palette;
pub mod styles;
