//! `Rope`: retained, growable, chunked UTF-8 text (ADR-0062).
//!
//! A [`Str`] is immutable and cannot grow in place without copying the whole string on every append; a `String`
//! grows in place but cannot be cloned into pure views without copying every byte. `Rope` bridges that gap for
//! streaming replies, logs, transcripts, diffs, and large editable buffers held in actor state (`Bare` and `Within`):
//!
//! - Appending large [`Str`] chunks (`>= 512` bytes) retains them with zero byte copies.
//! - Tiny streamed tokens coalesce in a bounded tail buffer (`<= 2048` bytes) before freezing into a shared [`Str`]
//!   chunk, keeping chunk counts bounded without re-copying the prefix.
//! - Cloning a `Rope` into a pure view is O(1) (at most two `Arc` reference increments, zero allocations).
//! - Byte and line slicing index cumulative chunk offsets in O(log N) and slice boundary chunks via zero-copy
//!   [`Str::slice`], never flattening the whole rope.
//!
//! Wire encoding writes `Shape::String` directly from chunks without flattening, so a `Rope` is wire-compatible with
//! `Str` and `String` across hot-reloads (`Within`) and plain serialization (`Bare`). It does not cross `Actors` mail
//! (where large payloads cross as `Utf8` blobs) or `Journaled` records (which
//! are immutable [`Str`]s).

mod codec;
#[cfg(test)]
mod tests;

use crate::Str;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::cmp::Ordering;
use core::fmt;
use core::hash::{Hash, Hasher};
use core::mem;
use core::ops::Range;
use core::slice;

/// Maximum bytes held in the coalescing tail before freezing into a shared [`Str`] chunk.
const TAIL_FLUSH_BYTES: usize = 2048;

/// Incoming [`Str`] chunks at least this large are appended directly with zero byte copies.
const DIRECT_CHUNK_BYTES: usize = 512;

/// Target chunk size when splitting large decoded or copied strings into chunks.
pub const DECODE_CHUNK_BYTES: usize = 4096;

/// One frozen shared chunk inside a [`Rope`], storing cumulative prefix sums for O(log N) indexing.
#[derive(Debug, Clone)]
struct Chunk {
    text: Str,
    /// Number of `'\n'` bytes in this chunk alone, so suffix prefix-sum updates never re-scan untouched chunks.
    newlines: usize,
    /// Cumulative byte length at the end of this chunk.
    end_bytes: usize,
    /// Cumulative `'\n'` count at the end of this chunk.
    end_newlines: usize,
}

impl Chunk {
    fn from_text(text: Str) -> Self {
        let newlines = count_newlines(text.as_str());
        Self { text, newlines, end_bytes: 0, end_newlines: 0 }
    }
}

/// Retained, growable, chunked UTF-8 text with O(1) cloning and O(log N) line/byte slicing (ADR-0062).
///
/// Constructors are asymmetric like [`Str`]: there is no `From<String>` or `From<&str>`, so copying a `String` or
/// `&str` into a `Rope` stays explicit at review time ([`Rope::from_owned`], [`Rope::copy_str`]).
///
/// ```compile_fail
/// use aethereal_data::Rope;
///
/// let _: Rope = String::new().into();
/// ```
///
/// ```compile_fail
/// use aethereal_data::Rope;
///
/// let _: Rope = "hi".into();
/// ```
#[derive(Clone, Default)]
pub struct Rope {
    chunks: Option<Arc<Vec<Chunk>>>,
    tail: Option<Arc<String>>,
    tail_newlines: usize,
}

impl Rope {
    /// An empty rope, allocating nothing.
    #[must_use]
    pub const fn new() -> Self {
        Self { chunks: None, tail: None, tail_newlines: 0 }
    }

    /// A rope holding `text` with zero byte copies.
    #[must_use]
    pub fn from_str_chunk(text: Str) -> Self {
        let mut rope = Self::new();
        if !text.is_empty() {
            let end_bytes = text.len();
            let end_newlines = count_newlines(text.as_str());
            rope.chunks = Some(Arc::new(alloc::vec![Chunk { text, newlines: end_newlines, end_bytes, end_newlines }]));
        }
        rope
    }

    /// Copies `text` into a chunked rope, splitting inputs larger than 4096 bytes on UTF-8 boundaries so
    /// line and byte slicing stay O(log N).
    #[must_use]
    pub fn copy_str(text: &str) -> Self {
        let mut rope = Self::new();
        if text.is_empty() {
            return rope;
        }
        if text.len() <= DECODE_CHUNK_BYTES {
            return Self::from_str_chunk(Str::copy_str(text));
        }
        let mut chunks = Vec::with_capacity(text.len().div_ceil(DECODE_CHUNK_BYTES));
        let mut offset = 0;
        let mut end_bytes = 0;
        let mut end_newlines = 0;
        while offset < text.len() {
            let mut end = (offset + DECODE_CHUNK_BYTES).min(text.len());
            while end < text.len() && !text.is_char_boundary(end) {
                end -= 1;
            }
            // Prefer breaking right after a newline near the end of the window when one exists.
            if end < text.len()
                && let Some(rel) = text[offset..end].rfind('\n')
                && rel >= DECODE_CHUNK_BYTES / 2
            {
                end = offset + rel + 1;
            }
            let part = &text[offset..end];
            let newlines = count_newlines(part);
            end_bytes += part.len();
            end_newlines += newlines;
            chunks.push(Chunk { text: Str::copy_str(part), newlines, end_bytes, end_newlines });
            offset = end;
        }
        rope.chunks = Some(Arc::new(chunks));
        rope
    }

    /// Takes ownership of `text` as a chunked rope.
    #[must_use]
    pub fn from_owned(text: String) -> Self {
        if text.is_empty() {
            return Self::new();
        }
        if text.len() <= DECODE_CHUNK_BYTES {
            return Self::from_str_chunk(Str::from_owned(text));
        }
        Self::copy_str(&text)
    }

    /// Total byte length in O(1).
    #[must_use]
    pub fn len(&self) -> usize {
        self.prefix_bytes() + self.tail_bytes()
    }

    /// Whether the rope holds zero bytes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Number of logical lines, matching `str::lines().count()`, in O(1).
    #[must_use]
    pub fn line_count(&self) -> usize {
        if self.is_empty() {
            return 0;
        }
        let newlines = self.total_newlines();
        if self.ends_with_byte(b'\n') {
            newlines
        } else {
            newlines + 1
        }
    }

    /// Number of underlying chunks (frozen chunks plus one if a non-empty tail buffer is active).
    #[must_use]
    pub fn chunk_count(&self) -> usize {
        self.frozen_slice().len() + usize::from(self.tail_bytes() > 0)
    }

    /// Appends `chunk` in amortized O(1).
    ///
    /// Chunks at least 512 bytes are retained with zero byte copies; smaller tokens coalesce into a bounded tail
    /// buffer and flush into a shared [`Str`] chunk at 2048 bytes.
    pub fn push(&mut self, chunk: Str) {
        if chunk.is_empty() {
            return;
        }
        if chunk.len() >= DIRECT_CHUNK_BYTES {
            self.freeze();
            self.push_frozen_chunk(chunk);
            return;
        }
        self.append_tail(chunk.as_str());
    }

    /// Appends borrowed UTF-8 `text` in amortized O(1) without touching earlier chunks.
    pub fn push_str(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if text.len() >= DIRECT_CHUNK_BYTES {
            self.freeze();
            if text.len() <= DECODE_CHUNK_BYTES {
                self.push_frozen_chunk(Str::copy_str(text));
            } else {
                let extra = Self::copy_str(text);
                self.push_rope(&extra);
            }
            return;
        }
        self.append_tail(text);
    }

    /// Appends every chunk of `other`, sharing its frozen [`Str`] chunks with zero byte copies.
    pub fn push_rope(&mut self, other: &Self) {
        if other.is_empty() {
            return;
        }
        if self.is_empty() {
            *self = other.clone();
            return;
        }
        for chunk in other.frozen_slice() {
            self.push(chunk.text.clone());
        }
        if let Some(tail) = other.tail_str()
            && !tail.is_empty()
        {
            self.push_str(tail);
        }
    }

    /// Freezes any active coalescing tail into a shared [`Str`] chunk so subsequent [`Self::strs`] calls allocate
    /// nothing.
    pub fn freeze(&mut self) {
        let Some(tail_arc) = self.tail.take() else {
            return;
        };
        let tail_newlines = mem::take(&mut self.tail_newlines);
        if tail_arc.is_empty() {
            return;
        }
        let text = match Arc::try_unwrap(tail_arc) {
            Ok(owned) => Str::from_owned(owned),
            Err(shared) => Str::copy_str(&shared),
        };
        let end_bytes = self.prefix_bytes() + text.len();
        let end_newlines = self.prefix_newlines() + tail_newlines;
        let vec = Arc::make_mut(self.chunks.get_or_insert_with(|| Arc::new(Vec::new())));
        vec.push(Chunk { text, newlines: tail_newlines, end_bytes, end_newlines });
    }

    /// Empties the rope, releasing its chunks.
    pub fn clear(&mut self) {
        self.chunks = None;
        self.tail = None;
        self.tail_newlines = 0;
    }

    /// Inserts `chunk` at UTF-8 character boundary `byte_index`, splitting at most one chunk via zero-copy
    /// [`Str::slice`].
    ///
    /// # Panics
    ///
    /// Panics if `byte_index > self.len()` or does not lie on a UTF-8 character boundary.
    pub fn insert(&mut self, byte_index: usize, chunk: Str) {
        assert!(byte_index <= self.len(), "byte_index {byte_index} out of bounds for len {}", self.len());
        if chunk.is_empty() {
            assert!(self.is_char_boundary(byte_index), "byte_index {byte_index} is not a char boundary");
            return;
        }
        if byte_index == self.len() {
            self.push(chunk);
            return;
        }
        let prefix = self.prefix_bytes();
        if byte_index >= prefix
            && let Some(tail_arc) = self.tail.as_mut()
            && tail_arc.len() + chunk.len() < TAIL_FLUSH_BYTES
        {
            let local = byte_index - prefix;
            let tail = Arc::make_mut(tail_arc);
            assert!(tail.is_char_boundary(local), "byte_index {byte_index} is not a char boundary");
            tail.insert_str(local, chunk.as_str());
            self.tail_newlines += count_newlines(chunk.as_str());
            return;
        }
        self.freeze();
        let vec = Arc::make_mut(self.chunks.get_or_insert_with(|| Arc::new(Vec::new())));
        let idx = vec.partition_point(|entry| entry.end_bytes < byte_index);
        let chunk_start = if idx == 0 {
            0
        } else {
            vec[idx - 1].end_bytes
        };
        let local = byte_index - chunk_start;
        if local == 0 {
            if idx > 0 && vec[idx - 1].text.len() + chunk.len() <= DIRECT_CHUNK_BYTES {
                let mut merged = String::with_capacity(vec[idx - 1].text.len() + chunk.len());
                merged.push_str(vec[idx - 1].text.as_str());
                merged.push_str(chunk.as_str());
                vec[idx - 1].newlines += count_newlines(chunk.as_str());
                vec[idx - 1].text = Str::from_owned(merged);
                recompute_prefix_sums(vec, idx - 1);
            } else {
                vec.insert(idx, Chunk::from_text(chunk));
                recompute_prefix_sums(vec, idx);
            }
        } else if local == vec[idx].text.len() {
            if vec[idx].text.len() + chunk.len() <= DIRECT_CHUNK_BYTES {
                let mut merged = String::with_capacity(vec[idx].text.len() + chunk.len());
                merged.push_str(vec[idx].text.as_str());
                merged.push_str(chunk.as_str());
                vec[idx].newlines += count_newlines(chunk.as_str());
                vec[idx].text = Str::from_owned(merged);
                recompute_prefix_sums(vec, idx);
            } else {
                vec.insert(idx + 1, Chunk::from_text(chunk));
                recompute_prefix_sums(vec, idx + 1);
            }
        } else {
            let existing = vec[idx].text.clone();
            assert!(existing.is_char_boundary(local), "byte_index {byte_index} is not a char boundary");
            let left = existing.slice(0..local);
            let right = existing.slice(local..existing.len());
            vec[idx] = Chunk::from_text(left);
            let insert_at = idx + 1;
            vec.splice(insert_at..insert_at, [Chunk::from_text(chunk), Chunk::from_text(right)]);
            recompute_prefix_sums(vec, idx);
        }
    }

    /// Removes the byte `range`, slicing boundary chunks with zero-copy [`Str::slice`].
    ///
    /// # Panics
    ///
    /// Panics if `range` is out of bounds, reversed, or either endpoint is not on a UTF-8 character boundary.
    pub fn remove(&mut self, range: Range<usize>) {
        assert!(
            range.start <= range.end && range.end <= self.len(),
            "range {range:?} out of bounds for len {}",
            self.len()
        );
        if range.start == range.end {
            assert!(self.is_char_boundary(range.start), "range start {} is not a char boundary", range.start);
            return;
        }
        let prefix = self.prefix_bytes();
        if range.start >= prefix
            && let Some(tail_arc) = self.tail.as_mut()
        {
            let local_start = range.start - prefix;
            let local_end = range.end - prefix;
            let tail = Arc::make_mut(tail_arc);
            assert!(
                tail.is_char_boundary(local_start) && tail.is_char_boundary(local_end),
                "range {range:?} is not on char boundaries"
            );
            let removed_newlines = count_newlines(&tail[local_start..local_end]);
            tail.replace_range(local_start..local_end, "");
            self.tail_newlines -= removed_newlines;
            if tail.is_empty() {
                self.tail = None;
            }
            return;
        }
        self.freeze();
        let Some(vec_arc) = self.chunks.as_mut() else {
            return;
        };
        let vec = Arc::make_mut(vec_arc);
        let first = vec.partition_point(|entry| entry.end_bytes <= range.start);
        let last = vec.partition_point(|entry| entry.end_bytes < range.end);
        let first_start = if first == 0 {
            0
        } else {
            vec[first - 1].end_bytes
        };
        let last_start = if last == 0 {
            0
        } else {
            vec[last - 1].end_bytes
        };
        let local_start = range.start - first_start;
        let local_end = range.end - last_start;
        let first_text = vec[first].text.clone();
        let last_text = vec[last].text.clone();
        assert!(
            first_text.is_char_boundary(local_start) && last_text.is_char_boundary(local_end),
            "range {range:?} is not on char boundaries"
        );
        let mut replacement = Vec::with_capacity(2);
        if local_start > 0 {
            replacement.push(Chunk::from_text(first_text.slice(0..local_start)));
        }
        if local_end < last_text.len() {
            replacement.push(Chunk::from_text(last_text.slice(local_end..last_text.len())));
        }
        vec.splice(first..=last, replacement);
        if vec.is_empty() {
            self.chunks = None;
        } else {
            recompute_prefix_sums(vec, first);
        }
    }

    /// Whether `byte_index` lies on a UTF-8 character boundary.
    #[must_use]
    pub fn is_char_boundary(&self, byte_index: usize) -> bool {
        if byte_index == 0 || byte_index == self.len() {
            return true;
        }
        if byte_index > self.len() {
            return false;
        }
        let prefix = self.prefix_bytes();
        if byte_index >= prefix {
            return self.tail_str().is_some_and(|tail| tail.is_char_boundary(byte_index - prefix));
        }
        let frozen = self.frozen_slice();
        let idx = frozen.partition_point(|entry| entry.end_bytes <= byte_index);
        let start = if idx == 0 {
            0
        } else {
            frozen[idx - 1].end_bytes
        };
        frozen[idx].text.is_char_boundary(byte_index - start)
    }

    /// Returns a rope covering the byte `range`, sharing underlying [`Str`] buffers without copying the prefix or
    /// interior chunks.
    ///
    /// # Panics
    ///
    /// Panics if `range` is out of bounds, reversed, or not on UTF-8 character boundaries.
    #[must_use]
    pub fn slice(&self, range: Range<usize>) -> Self {
        assert!(
            range.start <= range.end && range.end <= self.len(),
            "range {range:?} out of bounds for len {}",
            self.len()
        );
        if range.start == range.end {
            assert!(self.is_char_boundary(range.start), "range start {} is not a char boundary", range.start);
            return Self::new();
        }
        if range.start == 0 && range.end == self.len() {
            return self.clone();
        }
        let mut out = Vec::new();
        let mut end_bytes = 0;
        let mut end_newlines = 0;
        let prefix = self.prefix_bytes();
        let frozen = self.frozen_slice();

        if range.start < prefix {
            let frozen_end = range.end.min(prefix);
            let first = frozen.partition_point(|entry| entry.end_bytes <= range.start);
            let last = frozen.partition_point(|entry| entry.end_bytes < frozen_end);
            for (offset_idx, entry) in frozen[first..=last].iter().enumerate() {
                let idx = first + offset_idx;
                let start = if idx == 0 {
                    0
                } else {
                    frozen[idx - 1].end_bytes
                };
                let lo = range.start.saturating_sub(start);
                let hi = (frozen_end - start).min(entry.text.len());
                assert!(
                    entry.text.is_char_boundary(lo) && entry.text.is_char_boundary(hi),
                    "range {range:?} is not on char boundaries"
                );
                let sliced = if lo == 0 && hi == entry.text.len() {
                    entry.text.clone()
                } else {
                    entry.text.slice(lo..hi)
                };
                if !sliced.is_empty() {
                    let newlines = if lo == 0 && hi == entry.text.len() {
                        entry.newlines
                    } else {
                        count_newlines(sliced.as_str())
                    };
                    end_bytes += sliced.len();
                    end_newlines += newlines;
                    out.push(Chunk { text: sliced, newlines, end_bytes, end_newlines });
                }
            }
        }
        if range.end > prefix
            && let Some(tail) = self.tail_str()
        {
            let lo = range.start.saturating_sub(prefix);
            let hi = range.end - prefix;
            assert!(
                tail.is_char_boundary(lo) && tail.is_char_boundary(hi),
                "range {range:?} is not on char boundaries"
            );
            let part = &tail[lo..hi];
            if !part.is_empty() {
                let newlines = count_newlines(part);
                end_bytes += part.len();
                end_newlines += newlines;
                out.push(Chunk { text: Str::copy_str(part), newlines, end_bytes, end_newlines });
            }
        }
        if out.is_empty() {
            Self::new()
        } else {
            Self { chunks: Some(Arc::new(out)), tail: None, tail_newlines: 0 }
        }
    }

    /// Byte offset where 0-based `line_index` begins, or `self.len()` when `line_index >= self.line_count()`.
    #[must_use]
    pub fn line_to_byte(&self, line_index: usize) -> usize {
        if line_index == 0 {
            return 0;
        }
        let target_newline = line_index;
        let frozen = self.frozen_slice();
        let prefix_nl = self.prefix_newlines();
        if target_newline <= prefix_nl {
            let idx = frozen.partition_point(|entry| entry.end_newlines < target_newline);
            let prev_nl = if idx == 0 {
                0
            } else {
                frozen[idx - 1].end_newlines
            };
            let start = if idx == 0 {
                0
            } else {
                frozen[idx - 1].end_bytes
            };
            let needed = target_newline - prev_nl;
            return start + nth_newline_after(frozen[idx].text.as_str(), needed);
        }
        let remaining = target_newline - prefix_nl;
        if let Some(tail) = self.tail_str()
            && remaining <= self.tail_newlines
        {
            return self.prefix_bytes() + nth_newline_after(tail, remaining);
        }
        self.len()
    }

    /// Returns 0-based `line_index` (excluding its trailing `'\n'` or `"\r\n"`), or `None` past [`Self::line_count`].
    #[must_use]
    pub fn line(&self, line_index: usize) -> Option<Self> {
        if line_index >= self.line_count() {
            return None;
        }
        let start = self.line_to_byte(line_index);
        let mut end = self.line_to_byte(line_index + 1);
        if end > start && self.byte_at(end - 1) == Some(b'\n') {
            end -= 1;
            if end > start && self.byte_at(end - 1) == Some(b'\r') {
                end -= 1;
            }
        }
        Some(self.slice(start..end))
    }

    /// Returns a rope spanning the 0-based line `range`, clamped to [`Self::line_count`], without flattening.
    #[must_use]
    pub fn lines(&self, range: Range<usize>) -> Self {
        let total = self.line_count();
        let start_line = range.start.min(total);
        let end_line = range.end.min(total);
        if start_line >= end_line {
            return Self::new();
        }
        let start = self.line_to_byte(start_line);
        let end = self.line_to_byte(end_line);
        self.slice(start..end)
    }

    /// Byte at `index` in O(log C).
    #[must_use]
    pub fn byte_at(&self, index: usize) -> Option<u8> {
        if index >= self.len() {
            return None;
        }
        let prefix = self.prefix_bytes();
        if index >= prefix {
            return self.tail_str().and_then(|tail| tail.as_bytes().get(index - prefix).copied());
        }
        let frozen = self.frozen_slice();
        let idx = frozen.partition_point(|entry| entry.end_bytes <= index);
        let start = if idx == 0 {
            0
        } else {
            frozen[idx - 1].end_bytes
        };
        frozen[idx].text.as_bytes().get(index - start).copied()
    }

    /// Start of the line containing byte offset `at` (clamped to `self.len()`), in O(log C) without flattening.
    #[must_use]
    pub fn line_start(&self, at: usize) -> usize {
        let at = at.min(self.len());
        if at == 0 {
            return 0;
        }
        let prefix = self.prefix_bytes();
        if at > prefix
            && let Some(tail) = self.tail_str()
            && let Some(rel) = tail.as_bytes()[..at - prefix].iter().rposition(|byte| *byte == b'\n')
        {
            return prefix + rel + 1;
        }
        let frozen = self.frozen_slice();
        if frozen.is_empty() {
            return 0;
        }
        let search_end = at.min(prefix);
        if search_end == 0 {
            return 0;
        }
        let mut idx = frozen.partition_point(|entry| entry.end_bytes < search_end);
        if idx >= frozen.len() {
            idx = frozen.len() - 1;
        }
        loop {
            let start = if idx == 0 {
                0
            } else {
                frozen[idx - 1].end_bytes
            };
            let limit = (search_end - start).min(frozen[idx].text.len());
            if let Some(rel) = frozen[idx].text.as_bytes()[..limit].iter().rposition(|byte| *byte == b'\n') {
                return start + rel + 1;
            }
            if idx == 0 {
                return 0;
            }
            idx -= 1;
        }
    }

    /// Whether the rope begins with `prefix`, checked across chunk boundaries without flattening.
    #[must_use]
    pub fn starts_with(&self, prefix: &str) -> bool {
        if prefix.len() > self.len() {
            return false;
        }
        let mut remaining = prefix.as_bytes();
        for chunk in self.chunks() {
            let bytes = chunk.as_bytes();
            let take = bytes.len().min(remaining.len());
            if bytes[..take] != remaining[..take] {
                return false;
            }
            remaining = &remaining[take..];
            if remaining.is_empty() {
                return true;
            }
        }
        remaining.is_empty()
    }

    /// Whether `self` is a byte-for-byte prefix of `other`, checked across chunk boundaries without flattening.
    #[must_use]
    pub fn is_prefix_of(&self, other: &str) -> bool {
        if self.len() > other.len() {
            return false;
        }
        let mut offset = 0;
        for chunk in self.chunks() {
            if !other[offset..].starts_with(chunk) {
                return false;
            }
            offset += chunk.len();
        }
        true
    }

    /// Zero-allocation iterator over every `&str` chunk in order.
    #[must_use]
    pub fn chunks(&self) -> Chunks<'_> {
        Chunks { frozen: self.frozen_slice().iter(), tail: self.tail_str().filter(|tail| !tail.is_empty()) }
    }

    /// Iterator over every [`Str`] chunk in order (O(1) refcount clone for frozen chunks; copies only an unfrozen
    /// tail).
    #[must_use]
    pub fn strs(&self) -> Strs<'_> {
        Strs { frozen: self.frozen_slice().iter(), tail: self.tail_str().filter(|tail| !tail.is_empty()) }
    }

    /// Flattens the rope into a single contiguous [`Str`].
    ///
    /// Zero-copy when empty or holding a single frozen chunk; allocates once when spanning multiple chunks. Prefer
    /// [`Self::chunks`], [`Self::strs`], or [`Self::slice`] when contiguous text is not required.
    #[must_use]
    pub fn to_str(&self) -> Str {
        let frozen = self.frozen_slice();
        let tail = self.tail_str().filter(|text| !text.is_empty());
        match (frozen, tail) {
            ([], None) => Str::empty(),
            ([one], None) => one.text.clone(),
            ([], Some(only)) => Str::copy_str(only),
            _ => {
                let mut flat = String::with_capacity(self.len());
                for chunk in self.chunks() {
                    flat.push_str(chunk);
                }
                Str::from_owned(flat)
            }
        }
    }

    fn frozen_slice(&self) -> &[Chunk] {
        self.chunks.as_deref().map_or(&[], Vec::as_slice)
    }

    fn tail_str(&self) -> Option<&str> {
        self.tail.as_deref().map(String::as_str)
    }

    fn prefix_bytes(&self) -> usize {
        self.frozen_slice().last().map_or(0, |chunk| chunk.end_bytes)
    }

    fn prefix_newlines(&self) -> usize {
        self.frozen_slice().last().map_or(0, |chunk| chunk.end_newlines)
    }

    fn tail_bytes(&self) -> usize {
        self.tail.as_deref().map_or(0, String::len)
    }

    fn total_newlines(&self) -> usize {
        self.prefix_newlines() + self.tail_newlines
    }

    fn ends_with_byte(&self, byte: u8) -> bool {
        if let Some(tail) = self.tail_str()
            && let Some(last) = tail.as_bytes().last()
        {
            return *last == byte;
        }
        self.frozen_slice().last().and_then(|chunk| chunk.text.as_bytes().last()).copied() == Some(byte)
    }

    fn push_frozen_chunk(&mut self, text: Str) {
        let newlines = count_newlines(text.as_str());
        let end_bytes = self.prefix_bytes() + text.len();
        let end_newlines = self.prefix_newlines() + newlines;
        let vec = Arc::make_mut(self.chunks.get_or_insert_with(|| Arc::new(Vec::new())));
        vec.push(Chunk { text, newlines, end_bytes, end_newlines });
    }

    fn append_tail(&mut self, text: &str) {
        let newlines = count_newlines(text);
        let tail_arc = self.tail.get_or_insert_with(|| Arc::new(String::with_capacity(text.len().max(64))));
        let tail = Arc::make_mut(tail_arc);
        tail.push_str(text);
        self.tail_newlines += newlines;
        if tail.len() >= TAIL_FLUSH_BYTES {
            self.freeze();
        }
    }
}

/// Iterator over borrowed `&str` chunks of a [`Rope`].
pub struct Chunks<'rope> {
    frozen: slice::Iter<'rope, Chunk>,
    tail: Option<&'rope str>,
}

impl<'rope> Iterator for Chunks<'rope> {
    type Item = &'rope str;

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(chunk) = self.frozen.next() {
            return Some(chunk.text.as_str());
        }
        self.tail.take()
    }
}

/// Iterator over [`Str`] chunks of a [`Rope`].
pub struct Strs<'rope> {
    frozen: slice::Iter<'rope, Chunk>,
    tail: Option<&'rope str>,
}

impl Iterator for Strs<'_> {
    type Item = Str;

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(chunk) = self.frozen.next() {
            return Some(chunk.text.clone());
        }
        self.tail.take().map(Str::copy_str)
    }
}

impl fmt::Write for Rope {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.push_str(text);
        Ok(())
    }
}

impl fmt::Display for Rope {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for chunk in self.chunks() {
            formatter.write_str(chunk)?;
        }
        Ok(())
    }
}

impl fmt::Debug for Rope {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("\"")?;
        for chunk in self.chunks() {
            for escaped in chunk.escape_debug() {
                fmt::Write::write_char(formatter, escaped)?;
            }
        }
        formatter.write_str("\"")
    }
}

impl PartialEq for Rope {
    fn eq(&self, other: &Self) -> bool {
        if self.len() != other.len() {
            return false;
        }
        // Fast path: identical Arc pointers for both chunks and tail.
        let same_chunks = match (&self.chunks, &other.chunks) {
            (None, None) => true,
            (Some(left), Some(right)) => Arc::ptr_eq(left, right),
            _ => false,
        };
        let same_tail = match (&self.tail, &other.tail) {
            (None, None) => true,
            (Some(left), Some(right)) => Arc::ptr_eq(left, right),
            _ => false,
        };
        if same_chunks && same_tail {
            return true;
        }
        compare_chunks(self.chunks(), other.chunks()) == Ordering::Equal
    }
}

impl Eq for Rope {}

impl PartialEq<str> for Rope {
    fn eq(&self, other: &str) -> bool {
        self.len() == other.len() && self.is_prefix_of(other)
    }
}

impl PartialEq<&str> for Rope {
    fn eq(&self, other: &&str) -> bool {
        *self == **other
    }
}

impl PartialEq<Str> for Rope {
    fn eq(&self, other: &Str) -> bool {
        *self == *other.as_str()
    }
}

impl PartialEq<String> for Rope {
    fn eq(&self, other: &String) -> bool {
        *self == *other.as_str()
    }
}

impl PartialOrd for Rope {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Rope {
    fn cmp(&self, other: &Self) -> Ordering {
        compare_chunks(self.chunks(), other.chunks())
    }
}

impl Hash for Rope {
    fn hash<H: Hasher>(&self, state: &mut H) {
        for chunk in self.chunks() {
            state.write(chunk.as_bytes());
        }
        state.write_u8(0xff);
    }
}

fn count_newlines(text: &str) -> usize {
    let mut count = 0;
    for &byte in text.as_bytes() {
        count += usize::from(byte == b'\n');
    }
    count
}

fn nth_newline_after(text: &str, count: usize) -> usize {
    let mut seen = 0;
    for (idx, byte) in text.as_bytes().iter().enumerate() {
        if *byte == b'\n' {
            seen += 1;
            if seen == count {
                return idx + 1;
            }
        }
    }
    text.len()
}

fn recompute_prefix_sums(vec: &mut [Chunk], from: usize) {
    let (mut bytes, mut newlines) = if from == 0 {
        (0, 0)
    } else {
        (vec[from - 1].end_bytes, vec[from - 1].end_newlines)
    };
    for chunk in &mut vec[from..] {
        bytes += chunk.text.len();
        newlines += chunk.newlines;
        chunk.end_bytes = bytes;
        chunk.end_newlines = newlines;
    }
}

fn compare_chunks<'a>(mut left: Chunks<'a>, mut right: Chunks<'a>) -> Ordering {
    let mut left_bytes: &[u8] = &[];
    let mut right_bytes: &[u8] = &[];
    loop {
        if left_bytes.is_empty() {
            if let Some(chunk) = left.next() {
                left_bytes = chunk.as_bytes();
            } else {
                while right_bytes.is_empty() {
                    let Some(chunk) = right.next() else {
                        return Ordering::Equal;
                    };
                    right_bytes = chunk.as_bytes();
                }
                return Ordering::Less;
            }
        }
        if right_bytes.is_empty() {
            match right.next() {
                Some(chunk) => right_bytes = chunk.as_bytes(),
                None => return Ordering::Greater,
            }
        }
        let step = left_bytes.len().min(right_bytes.len());
        match left_bytes[..step].cmp(&right_bytes[..step]) {
            Ordering::Equal => {
                left_bytes = &left_bytes[step..];
                right_bytes = &right_bytes[step..];
            }
            order => return order,
        }
    }
}
