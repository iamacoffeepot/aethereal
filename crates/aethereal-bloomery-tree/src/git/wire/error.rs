//! Why Smart HTTP bytes could not be framed or parsed (ADR-0068).

use super::Service;
use crate::git::GitOidError;
use aethereal_data::Str;
use core::error::Error;
use core::fmt;

/// Why bytes are not the pkt-lines, advertisement, or response this edge reads, or a request not one it writes
/// (ADR-0068).
///
/// A `line` is the text of the pkt-line at fault, as Git sent it, with bytes that are not UTF-8 replaced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WireError {
    /// The bytes end inside a pkt-line's 4-digit length.
    TruncatedHeader {
        /// The bytes left.
        length_bytes: usize,
    },
    /// A pkt-line's length is not 4 hexadecimal digits.
    InvalidLength {
        /// The byte where the first bad digit is, counted from the start of the pkt-line.
        at: usize,
    },
    /// A pkt-line's length is `0003`, which Git reserves.
    ReservedLength,
    /// A pkt-line's length is longer than Git allows: its data more than [`MAX_DATA_BYTES`](super::MAX_DATA_BYTES).
    DataTooLong {
        /// The bytes of its data.
        length_bytes: usize,
    },
    /// The bytes end inside a pkt-line's data.
    TruncatedPayload {
        /// The bytes of data its length declares.
        declared_bytes: usize,
        /// The bytes left.
        available_bytes: usize,
    },
    /// The bytes end before the flush-pkt that closes a section.
    MissingFlush,
    /// Bytes follow the flush-pkt that closes the response.
    TrailingBytes {
        /// The bytes that follow.
        length_bytes: usize,
    },
    /// A delim-pkt or response-end-pkt, which only protocol version 2 sends, stands where a line or flush belongs.
    UnexpectedPacket,
    /// A line is not UTF-8.
    NonUtf8,
    /// A line is not of the shape its place in the stream calls for.
    MalformedLine {
        /// The line.
        line: Str,
    },
    /// An object name in a line is not 40 lowercase hexadecimal digits.
    InvalidOid(GitOidError),
    /// A ref advertisement does not open with `# service=<service>`.
    MissingServiceHeader,
    /// A ref advertisement is of another service than the one asked for.
    WrongService {
        /// The service asked for.
        expected: Service,
        /// The service it names.
        actual: Str,
    },
    /// A ref name is empty, or holds a NUL, whitespace, or control byte.
    InvalidRefName {
        /// The name.
        ref_name: Str,
    },
    /// An upload-pack request wants no object.
    EmptyWants,
    /// An upload-pack request deepens by zero commits, which Git reads as no deepening at all.
    ZeroDepth,
    /// An upload-pack response holds no `NAK` or `ACK`.
    MissingAcknowledgment,
    /// A receive-pack request updates no ref.
    EmptyUpdates,
    /// A report-status does not open with `unpack`.
    MissingUnpackStatus,
    /// A side-band packet is empty, or names a band other than 1, 2, or 3.
    InvalidSideBand,
    /// The remote sent an error on side band 3 instead of its response.
    RemoteError(Str),
}

impl From<GitOidError> for WireError {
    fn from(error: GitOidError) -> Self {
        Self::InvalidOid(error)
    }
}

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TruncatedHeader { length_bytes } => {
                write!(f, "the bytes end {length_bytes} bytes into a pkt-line's length")
            }
            Self::InvalidLength { at } => write!(f, "a pkt-line's length holds a non-hex byte at {at}"),
            Self::ReservedLength => f.write_str("a pkt-line has the reserved length 0003"),
            Self::DataTooLong { length_bytes } => {
                write!(f, "a pkt-line of {length_bytes} bytes of data is longer than {} allowed", super::MAX_DATA_BYTES)
            }
            Self::TruncatedPayload { declared_bytes, available_bytes } => {
                write!(f, "a pkt-line declares {declared_bytes} bytes of data but {available_bytes} are left")
            }
            Self::MissingFlush => f.write_str("the bytes end before the flush-pkt that closes a section"),
            Self::TrailingBytes { length_bytes } => write!(f, "{length_bytes} bytes follow the response"),
            Self::UnexpectedPacket => f.write_str("a delim-pkt or response-end-pkt stands where a line belongs"),
            Self::NonUtf8 => f.write_str("a line is not UTF-8"),
            Self::MalformedLine { line } => write!(f, "the line {line:?} is not of the shape expected"),
            Self::InvalidOid(error) => write!(f, "a line's object name is refused: {error}"),
            Self::MissingServiceHeader => f.write_str("the advertisement does not open with # service="),
            Self::WrongService { expected, actual } => {
                write!(f, "the advertisement is of {actual:?}, not {}", expected.as_str())
            }
            Self::InvalidRefName { ref_name } => write!(f, "the ref name {ref_name:?} is refused"),
            Self::EmptyWants => f.write_str("an upload-pack request wants no object"),
            Self::ZeroDepth => f.write_str("an upload-pack request deepens by zero commits"),
            Self::MissingAcknowledgment => f.write_str("an upload-pack response holds no NAK or ACK"),
            Self::EmptyUpdates => f.write_str("a receive-pack request updates no ref"),
            Self::MissingUnpackStatus => f.write_str("a report-status does not open with unpack"),
            Self::InvalidSideBand => f.write_str("a side-band packet is empty or names an unknown band"),
            Self::RemoteError(message) => write!(f, "the remote failed: {message}"),
        }
    }
}

impl Error for WireError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::InvalidOid(error) => Some(error),
            _ => None,
        }
    }
}
