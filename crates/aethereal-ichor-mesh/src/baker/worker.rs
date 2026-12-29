//! The blocking child that makes one bake, a slab a turn (ADR-0072), its partial mesh its own from one to the next.

use super::{Baker, Document};
use crate::part::including;
use crate::{
    BakeRefused, Baked, BakedForm, BakedLevel, BakedPart, Detail, FormBake, GroundBake, MeshPart, Morphs, Progress,
    SculptBake, SculptPart, Span,
};
use aethereal_actor::{Beginning, BlockingTurn, Fault, Handle, Refused, Resource, actor};
use aethereal_data::{Bound, Budget, Digest, Plain, from_bytes};
use aethereal_ichor_sdf::{BoneId, Form, Terrain};
use aethereal_math::Aabb;
use core::mem;

/// Counted up with every change to what a bake makes of the same document and detail, as [`BakedForm::key`] says.
const REVISION: u32 = 5;

/// How many bytes of a sculpt, unpacked, a cell counts for: reading so many takes about as long as looking at one.
const BYTES_PER_CELL: u32 = 64;

/// How many cells are cut between two looks at whether the bake is still wanted.
const CELLS_PER_LOOK: u32 = 1024;

/// How many bytes a document may take as it is read, for each it has: a node's enum is as large as its largest case.
const READ_BYTES_PER_BYTE: usize = 16;

/// What a [`BakeWorker`] begins from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ichor.mesh.bake_worker_config")]
pub struct BakeWorkerConfig {
    pub slab_cells: u32,
}

/// Asks a [`BakeWorker`] for its next slab.
///
/// Every one carries the document, the same each time, as a blocking turn reads only the blobs its own mail pins
/// (ADR-0072). The first slab reads it, and the last writes its key.
#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "aether.ichor.mesh.bake_slab")]
pub struct BakeSlab {
    pub document: Document,
}

/// What [`BakeSlab`] is answered with.
#[derive(Debug, PartialEq, Bound)]
#[kind(name = "aether.ichor.mesh.slabbed")]
pub enum Slabbed {
    /// Another is wanted.
    More,
    /// That was the last, and its worker has closed.
    Done(Baked),
}

/// The mesh as far as it is made.
#[derive(Debug)]
pub enum Making {
    /// The document has not been read: it is in the first slab, apart from the steps.
    Unread,
    /// The form, and then each sculpt it wears.
    Form {
        bake: Box<FormBake>,
        sculpts: Vec<SculptBake>,
        /// How many of the sculpts are read.
        read: usize,
    },
    Ground(Box<GroundBake>),
}

impl Resource for Making {}

/// Makes one bake, and closes.
#[derive(Bound)]
#[kind(name = "aether.ichor.mesh.bake_worker")]
pub struct BakeWorker {
    slab_cells: u32,
    making: Handle<Making>,
}

#[actor(blocking, parent = Baker, key = u64)]
impl BakeWorker {
    fn begin(config: BakeWorkerConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self { slab_cells: config.slab_cells, making: turn.keep(Making::Unread)? })
    }

    #[request]
    fn slab(&mut self, slab: BakeSlab, turn: &mut BlockingTurn<'_, Self>) -> Result<Slabbed, Fault> {
        let slabbed = match self.advance(&slab.document, turn)? {
            Ok(Progress::More) => return Ok(Slabbed::More),
            Ok(Progress::Done) => self.finish(&slab.document, turn)?,
            Err(refused) => Baked::Refused(refused),
        };
        turn.close();

        Ok(Slabbed::Done(slabbed))
    }
}

impl BakeWorker {
    fn advance(
        &mut self,
        document: &Document,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<Result<Progress, BakeRefused>, Fault> {
        if matches!(turn.open(&mut self.making)?, Making::Unread) {
            match document.read(turn) {
                Ok(read) => *turn.open(&mut self.making)? = read,
                Err(refused) => return Ok(Err(refused)),
            }
        }

        let mut left = self.slab_cells;
        while left > 0 {
            if turn.is_cancelled() {
                return Ok(Err(BakeRefused::Interrupted));
            }
            let cells = left.min(CELLS_PER_LOOK);
            // It is out of its place while it reads, as the turn is what it reads the files by.
            let mut making = mem::replace(turn.open(&mut self.making)?, Making::Unread);
            let advanced = making.advance(cells, document, turn);
            *turn.open(&mut self.making)? = making;
            match advanced {
                Ok(Progress::More) => left -= cells,
                ended => return Ok(ended),
            }
        }

        Ok(Ok(Progress::More))
    }

    /// The finished meshes as blobs, or why there are none.
    fn finish(&mut self, document: &Document, turn: &mut BlockingTurn<'_, Self>) -> Result<Baked, Fault> {
        let made = match mem::replace(turn.open(&mut self.making)?, Making::Unread).finish() {
            Ok(made) => made,
            Err(refused) => return Ok(Baked::Refused(refused)),
        };
        let key = document.key(turn);
        let corners = made.iter().map(Made::bounds).flat_map(|bounds| [bounds.min, bounds.max]);
        let bounds = corners.fold(Aabb::EMPTY, including);
        let bytes = made.iter().map(Made::bytes).sum::<usize>() as u64;
        let parts: Result<Vec<BakedPart>, Refused> = made.into_iter().map(|part| part.put(turn)).collect();

        Ok(parts.map_or(Baked::Refused(BakeRefused::TooLarge { bytes }), |parts| {
            Baked::Made(BakedForm { key, bounds, parts })
        }))
    }
}

impl Document {
    fn read(&self, turn: &BlockingTurn<'_, BakeWorker>) -> Result<Making, BakeRefused> {
        match self {
            Self::Form { form, sculpts, detail } => {
                let form: Form = decoded(turn.read(form))?;
                // Every file is opened before the form is baked, so that one that is refused is refused at once.
                let opened = (0..).zip(sculpts).map(|(sculpt, file)| {
                    SculptBake::new(turn.read(file), &form).map_err(|why| BakeRefused::Sculpt { sculpt, why })
                });
                let sculpts = opened.collect::<Result<_, _>>()?;
                let bake = Box::new(FormBake::new(form, *detail)?);
                Ok(Making::Form { bake, sculpts, read: 0 })
            }
            Self::Ground { terrain } => {
                let terrain: Terrain = decoded(turn.read(terrain))?;
                GroundBake::new(terrain).map(|bake| Making::Ground(Box::new(bake)))
            }
        }
    }

    /// The digest of the document, what it wears, its detail, and [`REVISION`].
    fn key(&self, turn: &mut BlockingTurn<'_, BakeWorker>) -> Digest {
        let (tag, bytes, sculpts, detail) = match self {
            Self::Form { form, sculpts, detail } => (0, form, &sculpts[..], *detail),
            Self::Ground { terrain } => (1, terrain, &[][..], Detail { cell_meters: 0.0, halvings: 0 }),
        };
        let mut keyed = turn.hash(bytes).bytes().to_vec();
        for sculpt in sculpts {
            keyed.extend(turn.hash(sculpt).bytes());
        }
        keyed.extend(REVISION.to_le_bytes());
        keyed.extend(detail.cell_meters.to_le_bytes());
        keyed.extend([detail.halvings, tag]);
        Digest::of(&keyed)
    }
}

fn decoded<T: Plain>(bytes: &[u8]) -> Result<T, BakeRefused> {
    from_bytes(bytes, &mut Budget::new(bytes.len().saturating_mul(READ_BYTES_PER_BYTE)))
        .map_err(|_| BakeRefused::Unreadable)
}

/// One mesh of a bake, before it is put among the blobs.
enum Made {
    Baked(MeshPart),
    Sculpted(SculptPart),
}

impl Made {
    fn bounds(&self) -> Aabb {
        match self {
            Self::Baked(part) => part.bounds(),
            Self::Sculpted(part) => part.bounds,
        }
    }

    /// How many bytes it takes as blobs.
    fn bytes(&self) -> usize {
        match self {
            Self::Baked(part) => part.bytes(),
            Self::Sculpted(part) => part.vertices.len() + part.indices.len() + part.deltas.len(),
        }
    }

    /// It as blobs. A sculpt's are laid out already.
    fn put(self, turn: &mut BlockingTurn<'_, BakeWorker>) -> Result<BakedPart, Refused> {
        let bounds = self.bounds();
        match self {
            Self::Baked(part) => {
                let level = BakedLevel { error_meters: 0.0, first_index: 0, indices: count(part.indices.len()) };
                Ok(BakedPart {
                    layer: part.layer,
                    vertices: turn.put(part.vertex_bytes())?,
                    indices: turn.put(part.index_bytes())?,
                    levels: vec![level],
                    bone: BoneId(0),
                    bounds,
                    morphs: moves(part.delta_bytes(), part.spans, turn)?,
                })
            }
            Self::Sculpted(part) => Ok(BakedPart {
                layer: part.layer,
                vertices: turn.put(part.vertices)?,
                indices: turn.put(part.indices)?,
                levels: part.levels,
                bone: part.bone,
                bounds,
                morphs: moves(part.deltas, part.spans, turn)?,
            }),
        }
    }
}

impl Making {
    /// Goes on by about `cells`, reading what is worn from the files that `document` names.
    fn advance(
        &mut self,
        cells: u32,
        document: &Document,
        turn: &BlockingTurn<'_, BakeWorker>,
    ) -> Result<Progress, BakeRefused> {
        match (self, document) {
            (Self::Form { bake, sculpts, read }, Document::Form { sculpts: files, .. }) => {
                if bake.advance(cells)? == Progress::More {
                    return Ok(Progress::More);
                }
                if let (Some(sculpt), Some(file)) = (sculpts.get_mut(*read), files.get(*read)) {
                    let worn = u32::try_from(*read).unwrap_or(u32::MAX);
                    let advanced = sculpt.advance(turn.read(file), cells.saturating_mul(BYTES_PER_CELL));
                    let advanced = advanced.map_err(|why| BakeRefused::Sculpt { sculpt: worn, why })?;
                    *read += usize::from(advanced == Progress::Done);
                }
                let is_read = *read == sculpts.len();
                Ok(if is_read {
                    Progress::Done
                } else {
                    Progress::More
                })
            }
            (Self::Ground(bake), _) => Ok(bake.advance(cells)),
            (Self::Unread | Self::Form { .. }, _) => Ok(Progress::Done),
        }
    }

    fn finish(self) -> Result<Vec<Made>, BakeRefused> {
        match self {
            Self::Unread => Ok(Vec::new()),
            Self::Form { mut bake, sculpts, .. } => {
                let mut made: Vec<_> = bake.finish().into_iter().map(Made::Baked).collect();
                for (sculpt, worn) in (0..).zip(sculpts) {
                    let parts = worn.finish().map_err(|why| BakeRefused::Sculpt { sculpt, why })?;
                    made.extend(parts.into_iter().map(Made::Sculpted));
                }
                Ok(made)
            }
            Self::Ground(mut bake) => Ok(bake.finish().into_iter().map(Made::Baked).collect()),
        }
    }
}

/// `length` as an index counts it: a part is held to 2^30 bytes.
fn count(length: usize) -> u32 {
    u32::try_from(length).unwrap_or(u32::MAX)
}

fn moves(deltas: Vec<u8>, spans: Vec<Span>, turn: &mut BlockingTurn<'_, BakeWorker>) -> Result<Morphs, Refused> {
    if spans.is_empty() {
        return Ok(Morphs::Still);
    }
    Ok(Morphs::Moves { deltas: turn.put(deltas)?, spans })
}
