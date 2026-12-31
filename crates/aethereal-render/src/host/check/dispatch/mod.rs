//! Host-side validation and ordering of compute dispatches (ADR-0021).

#[cfg(test)]
mod tests;

use crate::compute::ComputeId;
use crate::dispatch::{CreateDispatch, Dispatch, DispatchRefused, Invocations};
use crate::effect::Read;
use crate::frame::Frame;
use crate::host::check::compute::Array;
use crate::host::check::frame;
use crate::host::check::placement::{self, Finds};
use crate::host::check::storage::{self, DISPATCH_ARGUMENTS};
use crate::pass::PassName;
use crate::placement::{Bind, Resource};
use crate::program::{Access, Binding, BindingKind};
use crate::storage::StorageId;
use crate::texture::Texture3dId;
use aethereal_data::ActorId;

impl Invocations {
    /// The storage it reads its workgroups from: none for a dispatch for each element or of a grid given.
    pub(crate) const fn arguments(self) -> Option<StorageId> {
        match self {
            Self::Indirect { storage, .. } => Some(storage),
            Self::PerElement(_) | Self::Workgroups(_) => None,
        }
    }
}

/// The grid of workgroups a dispatch runs, as its check found it: worked out or given, or as many as the three words of
/// `storage` from the byte `at` hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grid {
    Workgroups([u32; 3]),
    Indirect { storage: StorageId, at: u64 },
}

/// One use of storage by what the renderer keeps: read in a pass of a frame by a placement, an effect, or a dispatch,
/// or written there by a dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Use {
    pub frame: Frame,
    pub pass: PassName,
    pub access: Access,
}

impl Use {
    /// The pair of a frame that ends on a texture and a frame it reads, by their ids, that two uses of one storage
    /// make: when one reads what the other writes, in other frames that each end on a texture. None when they make
    /// none: a frame that ends on a window runs after every frame that ends on a texture, which reads what it writes
    /// as it was written at the last `Render`, and passes of one frame are ordered by the frame.
    pub fn reads_from(self, other: Self) -> Option<(u64, u64)> {
        let (reader, writer) = match (self.access, other.access) {
            (Access::Read, Access::Write) => (self, other),
            (Access::Write, Access::Read) => (other, self),
            (Access::Read, Access::Read) | (Access::Write, Access::Write) => return None,
        };
        let (Some(reader), Some(writer)) = (reader.frame.offscreen_id(), writer.frame.offscreen_id()) else {
            return None;
        };

        (reader != writer).then_some((reader, writer))
    }

    /// Whether the two run in one pass of one frame.
    fn same_pass(self, other: Self) -> bool {
        self.frame == other.frame && self.pass == other.pass
    }
}

/// What a dispatch is checked against of the compute program it runs: what it binds, the targets of its frame it reads,
/// the size of its workgroups, and the storage it binds that ends in an array whose length is its buffer's.
pub struct Computes<'a> {
    pub bindings: &'a [Binding],
    pub targets: &'a [Read],
    pub workgroup: [u32; 3],
    pub arrays: &'a [Array],
}

/// What the renderer keeps, as a dispatch's check looks it up, beside what a placement's check does.
pub trait Dispatches: Finds {
    /// How the compute pass `pass` of `frame` as it is now reads the targets it reads, in order: refused when there is
    /// no such frame, or it has no compute pass of the name.
    fn computes(&self, frame: Frame, pass: PassName) -> Result<&[Read], DispatchRefused>;
    /// The compute program kept under `id`: none when none is.
    fn compute(&self, id: ComputeId) -> Option<Computes<'_>>;
    /// The actor that made the storage kept under `id`: none when none is.
    fn maker(&self, id: StorageId) -> Option<ActorId>;
    /// The actor that made the 3D texture kept under `id`: none when none is.
    fn texture_3d_maker(&self, id: Texture3dId) -> Option<ActorId>;
    /// The most workgroups the GPU dispatches along one dimension.
    fn most_workgroups(&self) -> u32;
}

/// Checks a dispatch `by` asks for before it is made: that its pass is a compute pass of its frame, that its compute
/// program is kept, reads what the pass reads, and is bound as it binds, only storage `by` made where it writes, and nothing it writes twice, that it
/// runs no more workgroups than the GPU dispatches, or reads them from storage they fit in, and that no two
/// dispatches write one storage in no order, and no frames read each other round. Answers the grid it runs.
pub fn check(create: &CreateDispatch, by: ActorId, kept: &impl Dispatches) -> Result<Grid, DispatchRefused> {
    let join = &create.join;
    let read = kept.computes(join.frame, join.pass)?;
    let compute = kept.compute(join.compute).ok_or(DispatchRefused::Compute)?;
    if compute.targets != read {
        return Err(DispatchRefused::Reads);
    }
    placement::check_bindings(&join.bindings, compute.bindings, kept)
        .map_err(|why| DispatchRefused::Bindings { why })?;
    let stored = stored(&join.bindings, compute.bindings);
    // Workgroups read from storage are a read of it in the dispatch's pass, as storage it binds to read is.
    let counted = create.size.arguments().map(|storage| (storage, Access::Read));
    let accessed: Vec<(StorageId, Access)> =
        stored.iter().map(|(_, storage, access)| (*storage, *access)).chain(counted).collect();
    for (bind, storage, access) in &stored {
        if *access == Access::Read {
            continue;
        }
        let (group, binding) = (bind.group, bind.binding);
        let mine = kept.maker(*storage) == Some(by);
        if !mine {
            return Err(DispatchRefused::NotOwner { group, binding });
        }
        let aliased = accessed.iter().filter(|(other, _)| other == storage).count() > 1;
        if aliased {
            return Err(DispatchRefused::Aliased { group, binding });
        }
    }
    let textured = textured_3d(&join.bindings, compute.bindings);
    let textured_access: Vec<(Texture3dId, Access)> =
        textured.iter().map(|(_, texture, access)| (*texture, *access)).collect();
    for (bind, texture, access) in &textured {
        if *access == Access::Read {
            continue;
        }
        let (group, binding) = (bind.group, bind.binding);
        let mine = kept.texture_3d_maker(*texture) == Some(by);
        if !mine {
            return Err(DispatchRefused::NotOwner { group, binding });
        }
        let aliased = textured_access.iter().filter(|(other, _)| other == texture).count() > 1;
        if aliased {
            return Err(DispatchRefused::Aliased { group, binding });
        }
    }
    let grid = grid(create.size, &join.bindings, &compute, kept)?;
    if let Grid::Workgroups(workgroups) = grid {
        let most = kept.most_workgroups();
        let past = workgroups.iter().any(|along| *along > most);
        if past {
            return Err(DispatchRefused::Size { workgroups, most });
        }
    }
    check_order(join, &accessed, &textured_access, kept)?;

    Ok(grid)
}

/// Each 3D texture `bindings` binds, beside the bind and how the compute program, which binds what `listed` lists, uses
/// it there (`Read` for sampled `Texture3d`, `Write` for `StorageTexture3d`).
fn textured_3d<'a>(bindings: &'a [Bind], listed: &[Binding]) -> Vec<(&'a Bind, Texture3dId, Access)> {
    bindings
        .iter()
        .filter_map(|bind| {
            let Resource::Texture3d(texture) = bind.to else {
                return None;
            };
            let found = listed.iter().find(|listed| listed.group == bind.group && listed.binding == bind.binding)?;
            let access = match found.kind {
                BindingKind::Texture3d => Access::Read,
                BindingKind::StorageTexture3d { .. } => Access::Write,
                BindingKind::Uniform { .. }
                | BindingKind::Storage { .. }
                | BindingKind::Texture
                | BindingKind::DepthTexture
                | BindingKind::Sampler
                | BindingKind::ComparisonSampler => return None,
            };
            Some((bind, texture, access))
        })
        .collect()
}

/// Each storage `bindings` binds, beside the bind and how the compute program, which binds what `listed` lists, uses
/// it there.
fn stored<'a>(bindings: &'a [Bind], listed: &[Binding]) -> Vec<(&'a Bind, StorageId, Access)> {
    bindings
        .iter()
        .filter_map(|bind| {
            let Resource::Storage(storage) = bind.to else {
                return None;
            };
            let found = listed.iter().find(|listed| listed.group == bind.group && listed.binding == bind.binding)?;
            let BindingKind::Storage { access, .. } = found.kind else {
                return None;
            };
            Some((bind, storage, access))
        })
        .collect()
}

/// The grid `size` runs of `compute`, binding `bindings`: workgroups as given, or those that cover one invocation for each
/// element of the storage named, along the first dimension, or as many as storage they fit in holds.
fn grid(
    size: Invocations,
    bindings: &[Bind],
    compute: &Computes<'_>,
    kept: &impl Finds,
) -> Result<Grid, DispatchRefused> {
    let storage = match size {
        Invocations::Workgroups(workgroups) => return Ok(Grid::Workgroups(workgroups)),
        Invocations::Indirect { storage, at } => {
            let bytes = kept.storage(storage).ok_or(DispatchRefused::Storage)?;
            if !storage::fits(bytes, at, DISPATCH_ARGUMENTS) {
                return Err(DispatchRefused::Arguments { at, bytes });
            }
            return Ok(Grid::Indirect { storage, at });
        }
        Invocations::PerElement(storage) => storage,
    };
    let array = bindings
        .iter()
        .filter(|bind| bind.to == Resource::Storage(storage))
        .find_map(|bind| compute.arrays.iter().find(|array| array.group == bind.group && array.binding == bind.binding))
        .ok_or(DispatchRefused::Elements)?;
    let bytes = kept.storage(storage).ok_or(DispatchRefused::Elements)?;
    // More workgroups than a word counts are more than any GPU dispatches, and are refused as the most it does.
    let workgroups = array.elements(bytes).div_ceil(u64::from(compute.workgroup[0]));
    let counted = u32::try_from(workgroups).unwrap_or(u32::MAX);

    Ok(Grid::Workgroups([counted, 1, 1]))
}

/// Checks that `join`, using storage as `accessed` says, has no frames read each other round, with what is read already,
/// and that what it writes no other dispatch of its pass uses, nor reads what one writes, and no dispatch of a frame
/// it is in no order with writes.
fn check_order(
    join: &Dispatch,
    accessed: &[(StorageId, Access)],
    textured: &[(Texture3dId, Access)],
    kept: &impl Finds,
) -> Result<(), DispatchRefused> {
    let mut reads = kept.reads();
    if let Some(reader) = join.frame.offscreen_id() {
        for bind in &join.bindings {
            let Resource::Texture(texture) = bind.to else {
                continue;
            };
            let Some(read) = kept.drawn_by(texture) else {
                continue;
            };
            if frame::reaches(&reads, read, reader) {
                return Err(DispatchRefused::Round);
            }
            reads.push((reader, read));
        }
    }
    let storage_uses = accessed.iter().flat_map(|(storage, access)| {
        let mine = Use { frame: join.frame, pass: join.pass, access: *access };
        kept.uses(*storage).into_iter().map(move |theirs| (mine, theirs))
    });
    let texture_3d_uses = textured.iter().flat_map(|(texture, access)| {
        let mine = Use { frame: join.frame, pass: join.pass, access: *access };
        kept.texture_3d_uses(*texture).into_iter().map(move |theirs| (mine, theirs))
    });
    let uses: Vec<(Use, Use)> = storage_uses.chain(texture_3d_uses).collect();
    for (mine, theirs) in &uses {
        let Some((reader, read)) = mine.reads_from(*theirs) else {
            continue;
        };
        if frame::reaches(&reads, read, reader) {
            return Err(DispatchRefused::Round);
        }
        reads.push((reader, read));
    }
    for (mine, theirs) in uses {
        let writes = mine.access == Access::Write;
        let either = writes || theirs.access == Access::Write;
        let both = writes && theirs.access == Access::Write;
        let same_pass = mine.same_pass(theirs);
        let in_one_pass = same_pass && either;
        let unordered = both && !same_pass && !ordered(mine.frame, theirs.frame, &reads);
        if in_one_pass || unordered {
            return Err(DispatchRefused::Written);
        }
    }

    Ok(())
}

/// Each dispatch of `writers`, each a dispatch, its frame, and a storage it writes, that writes a storage another
/// writes in a frame it is in no order with, as `reads` holds the frames' reads: what a released placement leaves of
/// two writers it ordered when they were made, which are not run until their frames are ordered again.
pub fn unordered(writers: &[(u64, Frame, u64)], reads: &[(u64, u64)]) -> Vec<u64> {
    let mut held: Vec<u64> = writers
        .iter()
        .filter(|(id, frame, storage)| {
            writers.iter().any(|(other, theirs, written)| {
                let rival = other != id && written == storage;
                rival && !ordered(*frame, *theirs, reads)
            })
        })
        .map(|(id, _, _)| *id)
        .collect();
    held.sort_unstable();
    held.dedup();

    held
}

/// Whether frames `one` and `other` run in an order: one frame, a frame that ends on a texture and a window's main
/// frame, which runs after every such frame, or two that end on textures one of which reads the other, through
/// frames between or at once, as `reads` holds.
fn ordered(one: Frame, other: Frame, reads: &[(u64, u64)]) -> bool {
    match (one.offscreen_id(), other.offscreen_id()) {
        (Some(one), Some(other)) => frame::reaches(reads, one, other) || frame::reaches(reads, other, one),
        (None, None) => one == other,
        (None, Some(_)) | (Some(_), None) => true,
    }
}
