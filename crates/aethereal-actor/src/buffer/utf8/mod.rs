//! A buffer of text a turn's pool hands out, which goes back to it as it drops unless it is put, and several handed out
//! together, which go back together: the same buffers as a [`Buffer`](super::Buffer)'s, written as UTF-8 (ADR-0062).

use super::{Back, Pool};
#[cfg(feature = "std")]
use crate::{Maker, Puts, Refused, Utf8};
use aethereal_data::{Rope, Str};
use alloc::string::String;
use alloc::vec::Vec;
use core::array;
use core::fmt;
use core::mem;
use core::ops::{Deref, DerefMut};

impl<'a> Pool<'a> {
    /// A buffer of text with room for at least `room` bytes, to write and put with
    /// [`Doing::put_utf8`](crate::Doing::put_utf8): one of the buffers [`Self::buffer`] hands out, by the same rule,
    /// emptied, so it is text as it is handed out, and stays text as it is written. Put, its buffer comes back to the
    /// actor once the blob is freed; dropped unput, it comes back as it drops (ADR-0042, ADR-0062).
    #[must_use]
    pub fn utf8(&mut self, room: usize) -> Utf8Buffer<'_> {
        let back = self.back.reborrow();

        Utf8Buffer { text: emptied(back.spares.take(room)), back }
    }

    /// `N` buffers of text held together, for work that reads one while it writes another, as [`Self::buffers`]
    /// hands out buffers of bytes: each the smallest the actor keeps that is big enough for `room` and at most twice
    /// it, emptied, else an empty one that allocates only as it is written (ADR-0042, ADR-0062).
    #[must_use]
    pub fn utf8s<const N: usize>(&mut self, room: usize) -> Utf8BufferGroup<'_, N> {
        let back = self.back.reborrow();
        let texts = array::from_fn(|_| back.spares.kept(room).map(emptied).unwrap_or_default());

        Utf8BufferGroup { texts, back }
    }

    /// A buffer of text as [`Self::utf8`] hands out, bound to the buffers the pool borrows rather than to the pool
    /// itself: for a job, whose pool is made for each borrow of its buffers.
    #[cfg(feature = "std")]
    pub(crate) fn utf8_kept(self, room: usize) -> Utf8Buffer<'a> {
        Utf8Buffer { text: emptied(self.back.spares.take(room)), back: self.back }
    }
}

/// `buffer`, emptied, as text: no bytes are no text, so it takes the buffer as it is, and checks nothing.
fn emptied(mut buffer: Vec<u8>) -> String {
    buffer.clear();

    String::from_utf8(buffer).unwrap_or_default()
}

/// A buffer of text a turn's [`Pool`] handed out, to write and put with
/// [`Doing::put_utf8`](crate::Doing::put_utf8): it reads as the `str` it holds, and is written as a `String` is, so
/// what it holds is always UTF-8 and is never checked again. Put, its text becomes a blob, whose buffer comes back to
/// the actor once the blob is freed; dropped unput, it goes back to the actor at once, emptied, as a dropped
/// [`Buffer`](super::Buffer) does (ADR-0042, ADR-0062).
///
/// It borrows the pool, so it never outlives the turn and is never kept in the actor's state; text that is to be kept
/// there is taken out of it with [`Self::into_string`], and is then the actor's own, or made a retained
/// [`Str`] with [`Self::into_str`], which leaves the buffer to go back to the actor.
///
/// [`Doing::put_utf8`](crate::Doing::put_utf8) takes only one of these, so no text is put in a buffer made new for it
/// unseen; a `String` made outside the pool, such as one the OS handed over, is put with
/// [`Doing::put_utf8_owned`](crate::Doing::put_utf8_owned), which takes only a `String`:
///
/// ```
/// use aethereal_actor::{Guard, Refused, Turn, Utf8};
///
/// fn put<Me, F: Guard<Me>>(turn: &mut Turn<'_, Me, F>, outside: String) -> Result<[Utf8; 2], Refused> {
///     let (doing, pool) = turn.split();
///     let mut text = pool.utf8(64);
///     text.push_str("ink");
///
///     Ok([doing.put_utf8(text)?, doing.put_utf8_owned(outside)?])
/// }
/// ```
///
/// ```compile_fail,E0308
/// use aethereal_actor::{Guard, Refused, Turn, Utf8};
///
/// fn put<Me, F: Guard<Me>>(turn: &mut Turn<'_, Me, F>) -> Result<Utf8, Refused> {
///     turn.put_utf8("literal")
/// }
/// ```
///
/// ```compile_fail,E0308
/// use aethereal_actor::{Guard, Refused, Turn, Utf8};
///
/// fn put<Me, F: Guard<Me>>(turn: &mut Turn<'_, Me, F>) -> Result<Utf8, Refused> {
///     turn.put_utf8(String::new())
/// }
/// ```
///
/// ```compile_fail,E0308
/// use aethereal_actor::{Guard, Refused, Turn, Utf8};
///
/// fn put<Me, F: Guard<Me>>(turn: &mut Turn<'_, Me, F>) -> Result<Utf8, Refused> {
///     turn.put_utf8_owned("literal")
/// }
/// ```
pub struct Utf8Buffer<'p> {
    text: String,
    back: Back<'p>,
}

impl Utf8Buffer<'_> {
    /// Its text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Its text's bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        self.text.as_bytes()
    }

    /// How many bytes its text is.
    #[must_use]
    pub fn len(&self) -> usize {
        self.text.len()
    }

    /// Whether it holds no text.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// How many bytes it holds before it grows.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.text.capacity()
    }

    /// Adds `text` at its end.
    pub fn push_str(&mut self, text: &str) {
        self.text.push_str(text);
    }

    /// Streams every chunk of `rope` into this pooled buffer in one reserve, ready to put as a [`Utf8`](crate::Utf8)
    /// blob across `Actors` (ADR-0062).
    pub fn push_rope(&mut self, rope: &Rope) {
        self.text.reserve(rope.len());
        for chunk in rope.chunks() {
            self.text.push_str(chunk);
        }
    }

    /// Adds `character` at its end.
    pub fn push(&mut self, character: char) {
        self.text.push(character);
    }

    /// Empties it, keeping its room.
    pub fn clear(&mut self) {
        self.text.clear();
    }

    /// Shortens it to its first `len` bytes, keeping its room: nothing when it is no longer.
    ///
    /// # Panics
    ///
    /// Panics when `len` falls inside a character, as [`String::truncate`] does.
    pub fn truncate(&mut self, len: usize) {
        self.text.truncate(len);
    }

    /// Takes the whitespace off both its ends in its own buffer, moving what is left to its start: it allocates
    /// nothing.
    pub fn trim_in_place(&mut self) {
        let end = self.text.trim_end().len();
        self.text.truncate(end);
        let start = end - self.text.trim_start().len();
        self.text.drain(..start);
    }

    /// Lowers each ASCII letter in it, in its own buffer.
    pub fn make_ascii_lowercase(&mut self) {
        self.text.make_ascii_lowercase();
    }

    /// Raises each ASCII letter in it, in its own buffer.
    pub fn make_ascii_uppercase(&mut self) {
        self.text.make_ascii_uppercase();
    }

    /// Its text, taken out of it to be put or kept as the actor's own: the buffer then holds nothing, and gives nothing
    /// back as it drops.
    #[must_use]
    pub fn into_string(mut self) -> String {
        mem::take(&mut self.text)
    }

    /// Its text as a retained [`Str`], to keep past the turn in a view, a run of text, or a document (ADR-0062).
    ///
    /// Text of at most [`Str::INLINE_MAX`] bytes is copied into the `Str` itself, allocating nothing; longer text is
    /// copied once into the one shared buffer every clone and slice of the `Str` points into. Either way the buffer
    /// goes back to the actor as it drops, emptied, to be handed out again: an `Arc<str>` is made with its count in
    /// front of its text, so it cannot take over a `String`'s buffer, and moving the `String` in would copy it all the
    /// same and free the buffer besides.
    ///
    /// It is made here rather than as a constructor of `Str`, as `aethereal-data`, where `Str` is, sits below
    /// `aethereal-actor` and knows nothing of pools.
    #[must_use]
    pub fn into_str(self) -> Str {
        Str::copy_str(&self.text)
    }

    /// Its text as a retained chunked [`Rope`] (ADR-0062), returning this buffer to the actor's spares pool on drop.
    #[must_use]
    pub fn into_rope(self) -> Rope {
        Rope::copy_str(&self.text)
    }

    /// Puts its text in `puts` as a blob of text made by `maker`: its buffer is moved into the blob. Refused, the
    /// buffer stays in it, so it goes back to the actor as it drops (ADR-0042, ADR-0062).
    #[cfg(feature = "std")]
    pub(crate) fn put_in(mut self, puts: &mut Puts, maker: Maker) -> Result<Utf8, Refused> {
        puts.pinned_utf8(&mut self.text, maker)
    }
}

impl Deref for Utf8Buffer<'_> {
    type Target = str;

    fn deref(&self) -> &str {
        &self.text
    }
}

impl AsRef<str> for Utf8Buffer<'_> {
    fn as_ref(&self) -> &str {
        &self.text
    }
}

/// Written into as a `String` is, so `write!` formats straight into its buffer.
impl fmt::Write for Utf8Buffer<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.text.push_str(text);

        Ok(())
    }

    fn write_char(&mut self, character: char) -> fmt::Result {
        self.text.push(character);

        Ok(())
    }
}

impl Drop for Utf8Buffer<'_> {
    /// Gives the buffer back to the actor's, emptied, by the rule a dropped [`Buffer`](super::Buffer) gives its one
    /// back by.
    fn drop(&mut self) {
        self.back.keep(mem::take(&mut self.text).into_bytes());
    }
}

impl fmt::Debug for Utf8Buffer<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Utf8Buffer").field("len", &self.text.len()).field("capacity", &self.text.capacity()).finish()
    }
}

impl fmt::Display for Utf8Buffer<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

/// `N` buffers of text a turn's [`Pool`] handed out together, as one guard: it reads and is written as the
/// `[String; N]` it holds, so work can read one while it writes another. As it drops, each goes back to the actor,
/// emptied, as a dropped [`Utf8Buffer`] does; one taken out of it with [`Self::take`], to be put, is a [`Utf8Buffer`]
/// of its own, which goes back as it drops unless it is put (ADR-0042, ADR-0062).
pub struct Utf8BufferGroup<'p, const N: usize> {
    texts: [String; N],
    back: Back<'p>,
}

impl<const N: usize> Utf8BufferGroup<'_, N> {
    /// The buffer at `index`, taken out to be put with [`Doing::put_utf8`](crate::Doing::put_utf8), as a
    /// [`Utf8Buffer`] that goes back to the actor as it drops unless it is put, even when the put is refused; the
    /// group then holds an empty one there, which gives nothing back.
    ///
    /// # Panics
    ///
    /// Panics when `index` is not less than `N`.
    #[must_use]
    pub fn take(&mut self, index: usize) -> Utf8Buffer<'_> {
        Utf8Buffer { text: mem::take(&mut self.texts[index]), back: self.back.reborrow() }
    }
}

impl<const N: usize> Deref for Utf8BufferGroup<'_, N> {
    type Target = [String; N];

    fn deref(&self) -> &[String; N] {
        &self.texts
    }
}

impl<const N: usize> DerefMut for Utf8BufferGroup<'_, N> {
    fn deref_mut(&mut self) -> &mut [String; N] {
        &mut self.texts
    }
}

impl<const N: usize> Drop for Utf8BufferGroup<'_, N> {
    /// Gives each buffer back to the actor's, emptied, by the rule [`Utf8Buffer`] gives its one back by.
    fn drop(&mut self) {
        for text in &mut self.texts {
            self.back.keep(mem::take(text).into_bytes());
        }
    }
}

impl<const N: usize> fmt::Debug for Utf8BufferGroup<'_, N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let capacities = self.texts.each_ref().map(String::capacity);

        f.debug_struct("Utf8BufferGroup").field("capacities", &capacities).finish()
    }
}

#[cfg(test)]
mod tests;
