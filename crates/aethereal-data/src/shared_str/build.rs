//! Formatted text written inline until it outgrows the room, then on the heap.

use super::{INLINE, Repr, Str};
use crate::FixedStr;
use alloc::string::String;
use alloc::sync::Arc;
use core::fmt;

/// Text being formatted into a [`Str`].
pub enum Build {
    /// All written so far fits inline.
    Inline(FixedStr<INLINE>),
    /// What was written outgrew the inline room, and moved to the heap.
    Heap(String),
}

impl Default for Build {
    fn default() -> Self {
        Self::Inline(FixedStr::empty())
    }
}

impl Build {
    /// The string written.
    pub fn finish(self) -> Str {
        match self {
            Self::Inline(inline) => Str(Repr::Inline(inline)),
            Self::Heap(text) => Str(Repr::Shared(Arc::from(text))),
        }
    }
}

impl fmt::Write for Build {
    fn write_str(&mut self, part: &str) -> fmt::Result {
        match self {
            Self::Inline(inline) => {
                if inline.try_push_str(part).is_err() {
                    // Twice the inline room leaves space for a part or two more before the `String` grows.
                    let mut text = String::with_capacity((inline.len() + part.len()).max(2 * INLINE));
                    text.push_str(inline.as_str());
                    text.push_str(part);
                    *self = Self::Heap(text);
                }
            }
            Self::Heap(text) => text.push_str(part),
        }
        Ok(())
    }
}
