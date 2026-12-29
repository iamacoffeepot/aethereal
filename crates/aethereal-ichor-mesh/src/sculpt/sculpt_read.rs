use super::blocks::Block;
use super::contents::Contents;
use super::file::{block_bytes, opened};
use super::{Sculpt, SculptRefused};
use crate::Progress;
use crate::work::Work;

/// A sculpt on its way out of its file, a block at a time.
///
/// It is made with [`SculptRead::new`], and moved on by [`SculptRead::advance`] until that says it is done. It keeps no
/// copy of the file, so whoever reads holds the file's bytes and hands them to each call. However the reading is cut
/// into slabs, the sculpt is the same.
#[derive(Debug)]
pub struct SculptRead {
    contents: Contents,
    /// Every block of the file, in its order.
    blocks: Vec<Block>,
    /// How many of them are read.
    read: usize,
    /// Where in the file the next one begins.
    start: usize,
    /// What the blocks that are read held.
    sculpt: Sculpt,
}

impl SculptRead {
    /// Reads what `file` says it holds, and makes room for it.
    ///
    /// # Errors
    ///
    /// The file is none of ours, says something out of range, or is not as long as its blocks.
    pub fn new(file: &[u8]) -> Result<Self, SculptRefused> {
        let (contents, start) = opened(file)?;
        contents.check()?;
        let blocks = contents.cut()?;

        let length = contents.blocks.iter().map(|deflated| u64::from(*deflated)).sum::<u64>() + start as u64;
        let is_whole = contents.blocks.len() == blocks.len() && length == file.len() as u64;
        if !is_whole {
            return Err(SculptRefused::Unreadable);
        }
        let sculpt = contents.emptied();
        Ok(Self { contents, blocks, read: 0, start, sculpt })
    }

    /// Reads about `bytes` more, counted unpacked, and one block at the least, of the `file` it was made with. Says
    /// whether that was the last of it.
    ///
    /// # Errors
    ///
    /// What is wrong with the next block. It is not passed over: each later call refuses it again.
    pub fn advance(&mut self, file: &[u8], bytes: u32) -> Result<Progress, SculptRefused> {
        let mut work = Work::slab(bytes);
        for (block, deflated) in self.blocks.iter().zip(&self.contents.blocks).skip(self.read) {
            if work.is_spent() {
                return Ok(Progress::More);
            }
            let (unpacked, end) = block_bytes(file, self.start, *deflated, block)?;
            block.unpack(&unpacked, &self.contents, &mut self.sculpt)?;
            work.spend(u32::try_from(unpacked.len()).unwrap_or(u32::MAX));
            self.read += 1;
            self.start = end;
        }

        Ok(Progress::Done)
    }

    /// The sculpt with the rows that are read, and room for those that are not.
    #[must_use]
    pub const fn so_far(&self) -> &Sculpt {
        &self.sculpt
    }

    /// What was read.
    ///
    /// # Errors
    ///
    /// [`SculptRefused::Unfinished`] before [`SculptRead::advance`] has said it is done.
    pub fn finish(self) -> Result<Sculpt, SculptRefused> {
        if self.read == self.blocks.len() {
            Ok(self.sculpt)
        } else {
            Err(SculptRefused::Unfinished)
        }
    }
}
