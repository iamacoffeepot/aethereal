//! Inflating one entry's zlib stream, held to the size its header declares (ADR-0068).

use super::PackFormatError;
use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use miniz_oxide::inflate::stream::{InflateState, inflate};
use miniz_oxide::{DataFormat, MZError, MZFlush, MZStatus};

/// Inflates the zlib streams of a pack's entries one after another, reusing one decompressor.
pub(super) struct Inflater {
    state: Box<InflateState>,
}

impl Inflater {
    /// An inflater for zlib streams.
    pub(super) fn new() -> Self {
        Self { state: InflateState::new_boxed(DataFormat::Zlib) }
    }

    /// The bytes of the zlib stream at the start of `input`, which must inflate to exactly `declared_bytes`, and the
    /// bytes of `input` the stream took, for the entry at `offset`.
    ///
    /// The output is allocated once at `declared_bytes` and one byte more, so a stream that inflates past its
    /// declaration is stopped at that byte, however much more it would make.
    pub(super) fn inflate(
        &mut self,
        input: &[u8],
        declared_bytes: usize,
        offset: usize,
    ) -> Result<(Vec<u8>, usize), PackFormatError> {
        self.state.reset(DataFormat::Zlib);
        let mut output = vec![0; declared_bytes + 1];
        let mut consumed_bytes = 0;
        let mut written_bytes = 0;
        loop {
            let result =
                inflate(&mut self.state, &input[consumed_bytes..], &mut output[written_bytes..], MZFlush::None);
            consumed_bytes += result.bytes_consumed;
            written_bytes += result.bytes_written;

            if written_bytes > declared_bytes {
                return Err(PackFormatError::InflatedSize { offset, declared_bytes });
            }

            match result.status {
                Ok(MZStatus::StreamEnd) => break,
                // No progress with room left to write means the input ran out before the stream ended.
                Ok(MZStatus::Ok) if result.bytes_consumed == 0 && result.bytes_written == 0 => {
                    return Err(PackFormatError::Truncated { offset });
                }
                Ok(MZStatus::Ok) => {}
                Err(MZError::Buf) => return Err(PackFormatError::Truncated { offset }),
                Ok(MZStatus::NeedDict) | Err(_) => return Err(PackFormatError::Inflate { offset }),
            }
        }

        if written_bytes != declared_bytes {
            return Err(PackFormatError::InflatedSize { offset, declared_bytes });
        }

        output.truncate(declared_bytes);
        Ok((output, consumed_bytes))
    }
}
