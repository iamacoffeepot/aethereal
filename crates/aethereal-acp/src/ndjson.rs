//! Newline-delimited JSON, ACP's stdio framing: each message is one line of UTF-8, ended by `\n` (ADR-0070).

use aethereal_data::{Plain, Str};
use core::{mem, str};

/// The most bytes of a line a framer takes by default: 16 MiB, room for a prompt's image in Base64, or a large tool
/// call's output, on one line.
pub const DEFAULT_MAX_LINE_BYTES: u64 = 16 * 1024 * 1024;

/// Why a line was dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameError {
    /// It ran past the framer's most bytes. What was read of it is dropped, and the rest of it up to its `\n` is
    /// passed over unkept, so the framer's memory stays bounded and the next line reads whole.
    TooLong { max_line_bytes: u64 },
    /// It is not UTF-8.
    InvalidUtf8,
}

/// Whether the framer keeps the line it is reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Line {
    /// It does.
    Keeping,
    /// The line ran past the most bytes, and was refused: the rest of it is passed over up to its `\n`.
    Passing,
}

/// Cuts a stream of bytes into lines, each one frame: split at `\n`, a `\r` before it dropped, and a line holding only
/// whitespace, as a keepalive is, passed over. A line is kept to its most bytes; past them it is refused, never
/// grown without bound.
#[derive(Debug, Plain)]
pub struct NdjsonFramer {
    max_line_bytes: u64,
    /// What has been read of the line not yet ended.
    partial: Vec<u8>,
    line: Line,
}

impl NdjsonFramer {
    /// A framer that takes lines of at most `max_line_bytes` bytes, the `\n` not counted.
    #[must_use]
    pub const fn new(max_line_bytes: u64) -> Self {
        Self { max_line_bytes, partial: Vec::new(), line: Line::Keeping }
    }

    /// Each line `bytes` ends, in order, as its text or why it was dropped. A line not yet ended is kept for the next
    /// push.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Result<Str, FrameError>> {
        let mut lines = Vec::new();
        let mut rest = bytes;
        while let Some(end) = rest.iter().position(|byte| *byte == b'\n') {
            let (line, after) = rest.split_at(end);
            if let Some(ended) = self.end(line) {
                lines.push(ended);
            }
            rest = after.get(1..).unwrap_or_default();
        }
        if let Some(refused) = self.keep(rest) {
            lines.push(Err(refused));
        }

        lines
    }

    /// The last line, once the stream has ended without a `\n` after it: none when nothing was left.
    pub fn finish(&mut self) -> Option<Result<Str, FrameError>> {
        self.end(&[])
    }

    /// Keeps `bytes` of the line not yet ended, or refuses the line once they take it past the most bytes.
    fn keep(&mut self, bytes: &[u8]) -> Option<FrameError> {
        if self.line == Line::Passing {
            return None;
        }
        let kept = u64::try_from(self.partial.len() + bytes.len()).unwrap_or(u64::MAX);
        if kept > self.max_line_bytes {
            self.partial = Vec::new();
            self.line = Line::Passing;
            return Some(FrameError::TooLong { max_line_bytes: self.max_line_bytes });
        }
        self.partial.extend_from_slice(bytes);

        None
    }

    /// The line `last` ends, its first bytes those kept before: none when it was refused already, or holds only
    /// whitespace.
    fn end(&mut self, last: &[u8]) -> Option<Result<Str, FrameError>> {
        if self.line == Line::Passing {
            self.line = Line::Keeping;
            return None;
        }
        if let Some(refused) = self.keep(last) {
            self.line = Line::Keeping;
            return Some(Err(refused));
        }
        let mut bytes = mem::take(&mut self.partial);
        if bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
        if bytes.iter().all(u8::is_ascii_whitespace) {
            return None;
        }

        Some(str::from_utf8(&bytes).map(Str::copy_str).map_err(|_| FrameError::InvalidUtf8))
    }
}

impl Default for NdjsonFramer {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_LINE_BYTES)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lines `chunks`, pushed in turn, end in a framer of `max_line_bytes`, and what finishing it leaves.
    fn framed(max_line_bytes: u64, chunks: &[&[u8]]) -> Vec<Result<Str, FrameError>> {
        let mut framer = NdjsonFramer::new(max_line_bytes);
        let mut lines: Vec<_> = chunks.iter().flat_map(|chunk| framer.push(chunk)).collect();
        lines.extend(framer.finish());

        lines
    }

    #[test]
    fn a_line_split_across_reads_is_whole_and_carriage_returns_and_blank_lines_go() {
        // Catches a line handed out at the end of a read rather than of the line, a `\r` left on a line a Windows
        // agent ends with `\r\n`, so its JSON reads with trailing junk, and a keepalive blank line handed on as a frame.
        let lines = framed(64, &[b"{\"a\":", b"1}\r\n\n  \r\n{\"b\"", b":2}\n"]);

        assert_eq!(lines, [Ok(Str::from_static("{\"a\":1}")), Ok(Str::from_static("{\"b\":2}"))]);
    }

    #[test]
    fn an_oversized_line_is_refused_once_and_the_next_reads_whole() {
        // Catches a framer that keeps growing past its limit, one that reports the same line again for each read past
        // it, and one that loses the line after it, or reads the oversized line's tail as a line of its own.
        let lines = framed(8, &[b"0123456", b"789abc", b"def\n{\"ok\":1}\n"]);

        assert_eq!(lines, [Err(FrameError::TooLong { max_line_bytes: 8 }), Ok(Str::from_static("{\"ok\":1}"))]);
    }

    #[test]
    fn a_line_past_the_limit_within_one_read_is_refused() {
        // Catches a limit checked only on the bytes kept between reads, so a long line within one read passes it.
        let lines = framed(4, &[b"123456\nab\n"]);

        assert_eq!(lines, [Err(FrameError::TooLong { max_line_bytes: 4 }), Ok(Str::from_static("ab"))]);
    }

    #[test]
    fn a_line_of_invalid_utf8_is_refused_and_the_stream_reads_on() {
        // Catches a framer that panics on bytes that are not UTF-8, or stops at them.
        let lines = framed(64, &[b"\xff\xfe\n{}\n"]);

        assert_eq!(lines, [Err(FrameError::InvalidUtf8), Ok(Str::from_static("{}"))]);
    }

    #[test]
    fn a_last_line_with_no_newline_is_read_once_the_stream_ends() {
        // Catches the last message of an agent that exits without a newline lost.
        let lines = framed(64, &[b"{}\n{\"last\":true}"]);

        assert_eq!(lines, [Ok(Str::from_static("{}")), Ok(Str::from_static("{\"last\":true}"))]);
    }
}
