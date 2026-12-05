//! `side-band-64k`: how Git multiplexes data, progress, and errors over one stream of pkt-lines (ADR-0068).
//!
//! Each pkt-line's first byte names its band: 1 carries the data, 2 progress for a person to read, and 3 an error
//! that ends the response. A flush-pkt ends the stream.

use super::WireError;
use super::pkt_line::{PktLine, read_section_line, text_line};
use aethereal_data::Str;
use alloc::string::String;
use alloc::vec::Vec;

/// The band carrying the response's data.
const DATA_BAND: u8 = 1;
/// The band carrying progress.
const PROGRESS_BAND: u8 = 2;
/// The band carrying an error.
const ERROR_BAND: u8 = 3;

/// What a side-band stream carried: band 1's bytes joined, and each of band 2's messages.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct Demuxed {
    /// The bytes of band 1, in order.
    pub(super) data: Vec<u8>,
    /// Each packet of band 2, as text.
    pub(super) progress: Vec<Str>,
}

/// Demultiplexes the side-band pkt-lines of `input` up to the flush-pkt that ends them, which must end `input`.
pub(super) fn demux(input: &[u8]) -> Result<Demuxed, WireError> {
    let mut demuxed = Demuxed::default();
    let mut rest = input;
    loop {
        let (line, after) = read_section_line(rest)?;
        rest = after;
        let data = match line {
            PktLine::Data(data) => data,
            PktLine::Flush => break,
            PktLine::Delim | PktLine::ResponseEnd => return Err(WireError::UnexpectedPacket),
        };

        let Some((&band, payload)) = data.split_first() else {
            return Err(WireError::InvalidSideBand);
        };
        match band {
            DATA_BAND => demuxed.data.extend_from_slice(payload),
            PROGRESS_BAND => demuxed.progress.push(lossy(payload)),
            ERROR_BAND => return Err(WireError::RemoteError(lossy(text_line(payload)))),
            _ => return Err(WireError::InvalidSideBand),
        }
    }

    if !rest.is_empty() {
        return Err(WireError::TrailingBytes { length_bytes: rest.len() });
    }
    Ok(demuxed)
}

/// `bytes` as text, each run that is not UTF-8 replaced with U+FFFD.
pub(super) fn lossy(bytes: &[u8]) -> Str {
    Str::from_owned(String::from_utf8_lossy(bytes).into_owned())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::git::wire::{write_flush, write_pkt_line};

    /// One packet of `band` carrying `payload`, appended to `out`.
    pub(in crate::git::wire) fn write_band(out: &mut Vec<u8>, band: u8, payload: &[u8]) {
        let mut data = Vec::with_capacity(payload.len() + 1);
        data.push(band);
        data.extend_from_slice(payload);
        assert_eq!(write_pkt_line(out, &data), Ok(()));
    }

    #[test]
    fn bands_split_into_data_and_progress_and_the_error_band_fails() {
        // Catches data read from the wrong band, its packets joined out of order or with their band byte, progress
        // taken for data, an error band ignored, and an empty packet or unknown band read as data.
        let mut input = Vec::new();
        write_band(&mut input, DATA_BAND, b"PA");
        write_band(&mut input, PROGRESS_BAND, b"Counting objects: 3\r");
        write_band(&mut input, DATA_BAND, b"CK");
        write_flush(&mut input);
        let Ok(demuxed) = demux(&input) else {
            panic!("the stream demultiplexes");
        };
        assert_eq!(demuxed.data, b"PACK");
        assert_eq!(demuxed.progress, [Str::from_static("Counting objects: 3\r")]);

        let mut failed = Vec::new();
        write_band(&mut failed, ERROR_BAND, b"access denied\n");
        assert_eq!(demux(&failed), Err(WireError::RemoteError(Str::from_static("access denied"))));

        let mut unknown = Vec::new();
        write_band(&mut unknown, 4, b"x");
        assert_eq!(demux(&unknown), Err(WireError::InvalidSideBand));
        assert_eq!(demux(b"0004"), Err(WireError::InvalidSideBand));
        assert_eq!(demux(b"0006\x01P"), Err(WireError::MissingFlush));
        assert_eq!(demux(b"0000x"), Err(WireError::TrailingBytes { length_bytes: 1 }));
    }
}
