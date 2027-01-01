//! The file a sculpt is kept in: a head, its [`Contents`], and then its rows, a block at a time.

use super::blocks::Block;
use super::contents::Contents;
use super::{Progress, Sculpt, SculptRead, SculptRefused};
use aethereal_data::{Budget, EnvelopeError, FrameError, Kind, MigrateError, from_envelope_bytes, to_envelope_bytes};
use miniz_oxide::deflate::compress_to_vec_zlib;
use miniz_oxide::inflate::TINFLStatus;
use miniz_oxide::inflate::core::{DecompressorOxide, decompress, inflate_flags};

/// Counted up when a column or the cut of the blocks changes its meaning, which the kind of the contents does not show.
const COLUMNS: u32 = 1;

/// The most bytes the contents may take unpacked. They are read at once, so this bounds how long that holds up a frame.
const MOST_CONTENTS_BYTES: usize = 1 << 20;

/// The most room the contents may take once they are read. An empty name takes the most for what it is written in: 32
/// bytes for 4. So contents that are kept are always read, and a count that no bytes stand behind asks for no more.
const MOST_CONTENTS_ROOM: usize = 8 * MOST_CONTENTS_BYTES;

/// How hard the bytes are packed: a sculpt is written once.
const EFFORT: u8 = 9;

/// The kind key of the contents, the columns revision, and how many bytes the contents envelope takes deflated and
/// unpacked: 8, 4, 4, and 4 bytes, little-endian.
const HEAD_BYTES: usize = 20;

impl Sculpt {
    /// The file that keeps it.
    ///
    /// # Errors
    ///
    /// What of it cannot be kept.
    pub fn to_file(&self) -> Result<Vec<u8>, SculptRefused> {
        self.check()?;
        Packed::of(self)?.sealed()
    }

    /// The sculpt that `file` keeps, read in one call. [`SculptRead`] reads it in slabs.
    ///
    /// # Errors
    ///
    /// What is wrong with it. A file that says anything out of range is refused, and never read in part.
    pub fn from_file(file: &[u8]) -> Result<Self, SculptRefused> {
        let mut read = SculptRead::new(file)?;
        while read.advance(file, u32::MAX)? == Progress::More {}
        read.finish()
    }
}

/// A sculpt as its file holds it, before the head and the contents are put on.
#[derive(Debug)]
pub struct Packed {
    pub contents: Contents,
    /// Every block, deflated, one after another.
    pub blocks: Vec<u8>,
}

impl Packed {
    /// `sculpt` as it is, right or wrong: whoever keeps it checks it first.
    pub fn of(sculpt: &Sculpt) -> Result<Self, SculptRefused> {
        let mut contents = Contents::of(sculpt)?;
        let mut blocks = Vec::new();
        for block in contents.cut()? {
            let deflated = compress_to_vec_zlib(&block.pack(sculpt, &contents)?, EFFORT);
            contents.blocks.push(narrow(deflated.len())?);
            blocks.extend(deflated);
        }

        Ok(Self { contents, blocks })
    }

    /// The file of it.
    pub fn sealed(&self) -> Result<Vec<u8>, SculptRefused> {
        let contents = to_envelope_bytes(&self.contents).map_err(|_| too_large(usize::MAX))?;
        if contents.len() > MOST_CONTENTS_BYTES {
            return Err(too_large(contents.len()));
        }
        headed(&contents, &self.blocks)
    }
}

/// The file whose contents are written as `contents`, whatever they say.
pub fn headed(contents: &[u8], blocks: &[u8]) -> Result<Vec<u8>, SculptRefused> {
    let deflated = compress_to_vec_zlib(contents, EFFORT);

    let mut file = Vec::from(layout());
    file.extend(narrow(deflated.len())?.to_le_bytes());
    file.extend(narrow(contents.len())?.to_le_bytes());
    file.extend(deflated);
    file.extend(blocks);
    Ok(file)
}

/// What a file says it holds, and where in the file its blocks begin.
pub fn opened(file: &[u8]) -> Result<(Contents, usize), SculptRefused> {
    let (head, rest) = file.split_first_chunk::<HEAD_BYTES>().ok_or(SculptRefused::Unreadable)?;
    let (written, lengths) = head.split_at(layout().len());
    if written != layout() {
        return Err(SculptRefused::Layout);
    }
    let (deflated, unpacked) = lengths.split_at(4);
    let (deflated, unpacked) = (length(deflated), length(unpacked));
    if unpacked > MOST_CONTENTS_BYTES {
        return Err(too_large(unpacked));
    }

    let contents = inflated(rest.get(..deflated).ok_or(SculptRefused::Unreadable)?, unpacked)?;
    let contents = from_envelope_bytes(&contents, &mut Budget::new(MOST_CONTENTS_ROOM)).map_err(envelope_refused)?;
    Ok((contents, HEAD_BYTES + deflated))
}

/// The bytes that `deflated` is of, where it is all of them and there are `length`.
pub fn inflated(deflated: &[u8], length: usize) -> Result<Vec<u8>, SculptRefused> {
    let mut bytes = vec![0; length];
    let flags = inflate_flags::TINFL_FLAG_PARSE_ZLIB_HEADER | inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF;
    let (status, read, written) = decompress(&mut DecompressorOxide::new(), deflated, &mut bytes, 0, flags);

    let is_whole = status == TINFLStatus::Done && read == deflated.len() && written == length;
    if is_whole {
        Ok(bytes)
    } else {
        Err(SculptRefused::Unreadable)
    }
}

/// The bytes of `block`, found in `file` from `start` on, and where the next one begins.
pub fn block_bytes(file: &[u8], start: usize, deflated: u32, block: &Block) -> Result<(Vec<u8>, usize), SculptRefused> {
    let end = start.checked_add(deflated as usize).ok_or(SculptRefused::Unreadable)?;
    let bytes = inflated(file.get(start..end).ok_or(SculptRefused::Unreadable)?, block.bytes())?;
    Ok((bytes, end))
}

/// What a file begins with when this release can read it: [`Contents::KEY`] (stable across header layout evolution)
/// followed by [`COLUMNS`].
fn layout() -> [u8; 12] {
    let mut layout = [0; 12];
    let (kind, columns) = layout.split_at_mut(8);
    kind.copy_from_slice(&Contents::KEY.plain_bytes());
    columns.copy_from_slice(&COLUMNS.to_le_bytes());
    layout
}

/// Maps an [`EnvelopeError`] from decoding the deflated [`Contents`] envelope to [`SculptRefused`].
const fn envelope_refused(error: EnvelopeError) -> SculptRefused {
    match error {
        EnvelopeError::Outer(FrameError::OutdatedLayout { .. })
        | EnvelopeError::Inner(FrameError::OutdatedLayout { .. })
        | EnvelopeError::Migrate(
            MigrateError::Missing { .. } | MigrateError::Mismatch { .. } | MigrateError::UnknownVariant { .. },
        ) => SculptRefused::Layout,
        _ => SculptRefused::Unreadable,
    }
}

fn length(bytes: &[u8]) -> usize {
    bytes.iter().rev().fold(0, |length, byte| length << 8 | usize::from(*byte))
}

fn narrow(length: usize) -> Result<u32, SculptRefused> {
    u32::try_from(length).map_err(|_| too_large(length))
}

const fn too_large(bytes: usize) -> SculptRefused {
    SculptRefused::TooLarge { bytes: bytes as u64 }
}
