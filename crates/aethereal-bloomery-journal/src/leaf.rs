//! The artifacts of raw bytes and of UTF-8 text (ADR-0063).
//!
//! `Vec<u8>` and [`Str`] are plain data but not kinds, so neither has the kind id an artifact is framed with. These
//! two thin kinds are, so bytes and text are stored and cited as a [`Ref<Blob>`](crate::Ref) and a
//! [`Ref<Text>`](crate::Ref).

use aethereal_data::{Plain, Str};
use alloc::vec::Vec;

/// Raw bytes, as an artifact (ADR-0063).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.blob")]
pub struct Blob(pub Vec<u8>);

/// UTF-8 text, as an artifact (ADR-0063).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.text")]
pub struct Text(pub Str);
