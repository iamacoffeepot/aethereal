//! `pkt-line`: how Git frames every message of its Smart HTTP protocol (ADR-0068).
//!
//! Each pkt-line opens with its total length in 4 hexadecimal digits, the 4 included. A length of `0000` is a
//! flush-pkt, `0001` a delim-pkt, and `0002` a response-end-pkt, none of which carry data; `0003` is reserved.

use super::WireError;
use alloc::vec::Vec;

/// The most bytes of data one pkt-line carries: 65520 in all, less its 4-digit length.
pub const MAX_DATA_BYTES: usize = 65516;
/// The bytes of a pkt-line's length.
const HEADER_BYTES: usize = 4;
/// The lowercase hexadecimal digits, each at its value.
const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";

/// One pkt-line, its data borrowed from the bytes it was read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PktLine<'a> {
    /// A line carrying data, which may be empty (`0004`).
    Data(&'a [u8]),
    /// `0000`: the end of a section or message.
    Flush,
    /// `0001`: the end of a section within a protocol version 2 message.
    Delim,
    /// `0002`: the end of a protocol version 2 response.
    ResponseEnd,
}

/// Appends `data` to `out` as one pkt-line; refuses data longer than [`MAX_DATA_BYTES`].
pub fn write_pkt_line(out: &mut Vec<u8>, data: &[u8]) -> Result<(), WireError> {
    if data.len() > MAX_DATA_BYTES {
        return Err(WireError::DataTooLong { length_bytes: data.len() });
    }

    write_length(out, data.len() + HEADER_BYTES);
    out.extend_from_slice(data);
    Ok(())
}

/// Appends a flush-pkt, `0000`, to `out`.
pub fn write_flush(out: &mut Vec<u8>) {
    write_length(out, 0);
}

/// Appends a delim-pkt, `0001`, to `out`.
pub fn write_delim(out: &mut Vec<u8>) {
    write_length(out, 1);
}

/// Appends `length`, at most `0xffff`, to `out` as 4 lowercase hexadecimal digits.
fn write_length(out: &mut Vec<u8>, length: usize) {
    for shift in [12, 8, 4, 0] {
        out.push(HEX_DIGITS[(length >> shift) & 0xF]);
    }
}

/// The first pkt-line of `input`, and the bytes after it.
///
/// ```
/// use aethereal_bloomery_tree::git::wire::{PktLine, read_pkt_line};
///
/// let (line, rest) = read_pkt_line(b"0009done\n0000").unwrap();
/// assert_eq!(line, PktLine::Data(b"done\n"));
/// assert_eq!(read_pkt_line(rest).unwrap(), (PktLine::Flush, &b""[..]));
/// ```
pub fn read_pkt_line(input: &[u8]) -> Result<(PktLine<'_>, &[u8]), WireError> {
    let Some((header, rest)) = input.split_first_chunk::<HEADER_BYTES>() else {
        return Err(WireError::TruncatedHeader { length_bytes: input.len() });
    };

    let length = read_length(*header)?;
    match length {
        0 => Ok((PktLine::Flush, rest)),
        1 => Ok((PktLine::Delim, rest)),
        2 => Ok((PktLine::ResponseEnd, rest)),
        3 => Err(WireError::ReservedLength),
        _ => {
            let declared_bytes = length - HEADER_BYTES;
            if declared_bytes > MAX_DATA_BYTES {
                return Err(WireError::DataTooLong { length_bytes: declared_bytes });
            }

            let Some((data, rest)) = rest.split_at_checked(declared_bytes) else {
                return Err(WireError::TruncatedPayload { declared_bytes, available_bytes: rest.len() });
            };
            Ok((PktLine::Data(data), rest))
        }
    }
}

/// Every pkt-line of `input`, which must end where its last pkt-line does.
pub fn parse_pkt_lines(input: &[u8]) -> Result<Vec<PktLine<'_>>, WireError> {
    let mut lines = Vec::new();
    let mut rest = input;
    while !rest.is_empty() {
        let (line, after) = read_pkt_line(rest)?;
        lines.push(line);
        rest = after;
    }
    Ok(lines)
}

/// The next pkt-line of a section that a flush-pkt must close: the bytes ending first is a missing flush.
pub(super) fn read_section_line(input: &[u8]) -> Result<(PktLine<'_>, &[u8]), WireError> {
    if input.is_empty() {
        return Err(WireError::MissingFlush);
    }

    read_pkt_line(input)
}

/// `data` without the one newline Git ends a text line with, when it ends with one.
pub(super) fn text_line(data: &[u8]) -> &[u8] {
    data.strip_suffix(b"\n").unwrap_or(data)
}

/// The value of a pkt-line's 4-digit length, in either case as Git reads it.
fn read_length(header: [u8; HEADER_BYTES]) -> Result<usize, WireError> {
    let mut length = 0;
    for (at, digit) in header.into_iter().enumerate() {
        let value = char::from(digit).to_digit(16).ok_or(WireError::InvalidLength { at })?;
        length = length << 4 | value as usize;
    }
    Ok(length)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn the_special_lengths_read_as_their_packets_and_0003_is_refused() {
        // Catches a reader that takes `0000`..`0002` for empty data lines, or accepts the reserved `0003` as one.
        assert_eq!(read_pkt_line(b"0000rest"), Ok((PktLine::Flush, &b"rest"[..])));
        assert_eq!(read_pkt_line(b"0001"), Ok((PktLine::Delim, &b""[..])));
        assert_eq!(read_pkt_line(b"0002"), Ok((PktLine::ResponseEnd, &b""[..])));
        assert_eq!(read_pkt_line(b"0003"), Err(WireError::ReservedLength));
        assert_eq!(read_pkt_line(b"0004"), Ok((PktLine::Data(b""), &b""[..])));
    }

    #[test]
    fn written_lines_read_back_with_their_length_counting_its_own_digits() {
        // Tripwire: Git's framing of `want` with its newline and of an empty line. Catches a length that leaves out
        // its own 4 digits, written in decimal or in uppercase.
        let mut out = Vec::new();
        assert_eq!(write_pkt_line(&mut out, b"hello world\n"), Ok(()));
        assert_eq!(write_pkt_line(&mut out, b""), Ok(()));
        write_delim(&mut out);
        write_flush(&mut out);
        assert_eq!(out, b"0010hello world\n000400010000");
        assert_eq!(
            parse_pkt_lines(&out),
            Ok(vec![PktLine::Data(b"hello world\n"), PktLine::Data(b""), PktLine::Delim, PktLine::Flush])
        );
    }

    #[test]
    fn the_longest_line_is_65516_bytes_of_data() {
        // Catches an off-by-four bound, refusing the longest line Git writes or writing one it refuses.
        let longest = vec![b'x'; MAX_DATA_BYTES];
        let mut out = Vec::new();
        assert_eq!(write_pkt_line(&mut out, &longest), Ok(()));
        assert_eq!(&out[..HEADER_BYTES], b"fff0");
        assert_eq!(read_pkt_line(&out).map(|(line, _)| line), Ok(PktLine::Data(&longest[..])));
        assert_eq!(
            write_pkt_line(&mut Vec::new(), &vec![b'x'; MAX_DATA_BYTES + 1]),
            Err(WireError::DataTooLong { length_bytes: MAX_DATA_BYTES + 1 })
        );
        assert_eq!(read_pkt_line(b"fff1"), Err(WireError::DataTooLong { length_bytes: MAX_DATA_BYTES + 1 }));
    }

    #[test]
    fn bad_digits_and_cut_frames_are_refused() {
        // Catches a reader that skips a non-hex digit, reads past the end of a short header, or hands back fewer
        // bytes than a line declares.
        assert_eq!(read_pkt_line(b"00g4"), Err(WireError::InvalidLength { at: 2 }));
        assert_eq!(read_pkt_line(b"+004"), Err(WireError::InvalidLength { at: 0 }));
        assert_eq!(
            read_pkt_line(b"00A0"),
            Err(WireError::TruncatedPayload { declared_bytes: 156, available_bytes: 0 })
        );
        assert_eq!(read_pkt_line(b"000"), Err(WireError::TruncatedHeader { length_bytes: 3 }));
        assert_eq!(
            read_pkt_line(b"0009don"),
            Err(WireError::TruncatedPayload { declared_bytes: 5, available_bytes: 3 })
        );
        assert_eq!(parse_pkt_lines(b"0000000"), Err(WireError::TruncatedHeader { length_bytes: 3 }));
    }
}
