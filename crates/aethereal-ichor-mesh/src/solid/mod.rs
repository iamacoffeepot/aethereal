//! The surface of one solid, extracted a slab at a time (ICDR-0002).
//!
//! Each pass makes what the next one reads, and none does more in one call than its slab has room for:
//!
//! ```text
//! Search ─ every corner of the finest cells the surface may pass ─> Corners ─ the distance at each ─>
//! Crossings ─ where the surface crosses an edge between two corners, and which way it faces there ─>
//! Spots ─ one vertex in each cell that has a crossing ─> Follow ─ where each expression moves it ─>
//! Merged ─ one for all that a single vertex speaks for ─> Faces ─ the triangles about each crossing ─>
//! Finish ─ what the shader reads of each vertex that is left
//! ```

mod corners;
mod crossings;
mod faces;
mod finish;
mod follow;
mod merge;
mod nearby;
mod probe;
mod search;
mod spots;

use crate::detail::Lattice;
use crate::grain::Grains;
use crate::order::Ordering;
use crate::part::check_bytes;
use crate::place::Place;
use crate::work::Work;
use crate::{BakeRefused, Delta, Detail, Progress, RestVertex, Span};
use aethereal_ichor_sdf::{ExpressionId, Field, Skeleton};
use core::mem;
use corners::Corners;
use crossings::{Crossing, Crossings};
use faces::{Corner, Faced, Faces};
use finish::{Finish, MASS_METERS};
use follow::{Follow, Moves};
use merge::Merged;
use nearby::Nearby;
use probe::Probe;
use search::Search;
use spots::{Spot, Spots};

/// A closed surface: its vertices, and its triangles, counter-clockwise from outside.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SolidMesh {
    /// Its vertices, in the order of their cells.
    pub vertices: Vec<RestVertex>,
    /// Three places among the vertices for each triangle.
    pub indices: Vec<u32>,
    /// Which vertices each expression moves.
    pub spans: Vec<Span>,
    /// The moves of every span, one after another.
    pub deltas: Vec<Delta>,
}

/// The field of each expression, by its number from 0 on, and `None` past the last.
type Expressed<'a, F> = dyn Fn(usize) -> Result<Option<(ExpressionId, F)>, BakeRefused> + 'a;

/// The surface of a field on its way to being a mesh.
///
/// It is made with [`Extraction::new`], and moved on by [`Extraction::advance`] until that says it is done.
#[derive(Debug)]
pub struct Extraction<F: Field> {
    near: Nearby<F>,
    scratch: F::Scratch,
    /// What an expression's field is asked with, while the solid's own is.
    expressed_scratch: F::Scratch,
    lattice: Lattice,
    grains: Grains,
    pass: Pass<F>,
}

#[derive(Debug)]
enum Pass<F: Field> {
    Searching(Search),
    OrderingCorners(Ordering<Place>),
    Measuring(Corners),
    Crossing(Crossings),
    OrderingCells {
        crossings: Vec<Crossing>,
        touching: Ordering<(Place, u32)>,
    },
    Placing(Spots),
    /// Expressions are followed by every vertex before any is merged away, so that merging sees what they make of it.
    Following {
        crossings: Vec<Crossing>,
        spots: Vec<Spot>,
        moves: Vec<Moves>,
        follow: Box<Follow<F>>,
    },
    Merging {
        crossings: Vec<Crossing>,
        merged: Merged,
    },
    Facing(Faces),
    OrderingVertices {
        spots: Vec<Spot>,
        moves: Vec<Moves>,
        triangles: Vec<[Corner; 3]>,
        corners: Ordering<Corner>,
    },
    Finishing(Finish),
    Made(SolidMesh),
}

impl<F: Field> Extraction<F> {
    /// The surface of `field` cut as finely as `detail` says, its grain running down.
    pub fn new(field: F, detail: Detail) -> Result<Self, BakeRefused> {
        Self::grained(field, detail, Grains::of(&Skeleton { bones: Vec::new() }))
    }

    /// The same with the grain of its bones.
    pub fn grained(field: F, detail: Detail, grains: Grains) -> Result<Self, BakeRefused> {
        let lattice = Lattice::over(field.bounds(), detail)?;
        let pass = Pass::Searching(Search::new());
        // An edge begins in one cell and ends in the next, and a slope is read a little to each side.
        let near = Nearby::new(field, lattice.finest * 2.0);
        Ok(Self {
            near,
            scratch: F::Scratch::default(),
            expressed_scratch: F::Scratch::default(),
            lattice,
            grains,
            pass,
        })
    }

    /// Goes on for about `cells` more cells, and says whether that was the last of it.
    ///
    /// A refusal is final: it is given again however often this is called.
    pub fn advance(&mut self, cells: u32) -> Result<Progress, BakeRefused> {
        self.work(&|_| Ok(None), &mut Work::slab(cells))
    }

    /// The same with expressions to follow. Their fields are asked for one at a time, as a face may have a hundred.
    pub fn work(&mut self, expressed: &Expressed<'_, F>, work: &mut Work) -> Result<Progress, BakeRefused> {
        loop {
            let mut probe = Probe { near: &mut self.near, scratch: &mut self.scratch, lattice: &self.lattice };
            let progress = match &mut self.pass {
                Pass::Searching(search) => search.advance(&mut probe, work)?,
                Pass::OrderingCorners(places) => places.advance(work),
                Pass::Measuring(corners) => corners.advance(&mut probe, work),
                Pass::Crossing(crossings) => crossings.advance(&mut probe, work),
                Pass::OrderingCells { touching, .. } => touching.advance(work),
                Pass::Placing(spots) => spots.advance(&mut probe, work)?,
                Pass::Following { spots, follow, .. } => {
                    follow.advance(&mut probe, &mut self.expressed_scratch, spots, work)?
                }
                Pass::Merging { merged, .. } => merged.advance(&self.lattice, work),
                Pass::Facing(faces) => faces.advance(work),
                Pass::OrderingVertices { corners, .. } => corners.advance(work),
                Pass::Finishing(finish) => finish.advance(&mut probe, &self.grains, work),
                Pass::Made(_) => return Ok(Progress::Done),
            };
            if progress == Progress::More {
                return Ok(Progress::More);
            }
            let done = mem::replace(&mut self.pass, Pass::Made(SolidMesh::default()));
            self.pass = self.after(done, expressed)?;
        }
    }

    /// The pass that comes after `done`, given what it made.
    fn after(&mut self, done: Pass<F>, expressed: &Expressed<'_, F>) -> Result<Pass<F>, BakeRefused> {
        let next = match done {
            Pass::Searching(search) => Pass::OrderingCorners(search.corners()),
            Pass::OrderingCorners(mut places) => Pass::Measuring(Corners::at(places.ordered())),
            Pass::Measuring(corners) => Pass::Crossing(Crossings::between(corners)),
            Pass::Crossing(crossings) => {
                let (crossings, touching) = crossings.found();
                Pass::OrderingCells { crossings, touching }
            }
            Pass::OrderingCells { crossings, mut touching } => Pass::Placing(Spots::of(crossings, touching.ordered())),
            Pass::Placing(spots) => {
                let (crossings, spots) = spots.placed();
                self.following(crossings, spots, Vec::new(), 0, expressed)?
            }
            Pass::Following { crossings, spots, mut moves, follow } => {
                let followed = follow.moves();
                let next = usize::from(followed.expression.0) + 1;
                if !followed.moved.is_empty() {
                    moves.push(followed);
                    // Asked before the next is followed, as a hundred that each move all of a large solid would not fit in a
                    // page. Counted as they will be written, so that every host refuses the same form.
                    let held: usize = moves.iter().map(|moves| moves.moved.len()).sum();
                    check_bytes(held.saturating_mul(Delta::BYTES))?;
                }
                self.following(crossings, spots, moves, next, expressed)?
            }
            Pass::Merging { crossings, merged } => Pass::Facing(Faces::across(crossings, merged)),
            Pass::Facing(faces) => {
                let Faced { spots, moves, triangles, corners } = faces.faced();
                Pass::OrderingVertices { spots, moves, triangles, corners }
            }
            Pass::OrderingVertices { spots, moves, triangles, mut corners } => {
                self.near.reaching(self.lattice.finest + MASS_METERS);
                Pass::Finishing(Finish::of(spots, moves, triangles, corners.ordered()))
            }
            Pass::Finishing(finish) => Pass::Made(finish.mesh()),
            Pass::Made(mesh) => Pass::Made(mesh),
        };
        Ok(next)
    }

    /// The pass that follows the expression numbered `number`, or merges what is placed when there are no more.
    fn following(
        &self,
        crossings: Vec<Crossing>,
        spots: Vec<Spot>,
        moves: Vec<Moves>,
        number: usize,
        expressed: &Expressed<'_, F>,
    ) -> Result<Pass<F>, BakeRefused> {
        let next = match expressed(number)? {
            Some((expression, field)) => {
                let follow = Box::new(Follow::new(expression, field, self.near.margin()));
                Pass::Following { crossings, spots, moves, follow }
            }
            None => Pass::Merging { crossings, merged: Merged::of(spots, moves) },
        };
        Ok(next)
    }

    /// The mesh, which is empty until [`Extraction::advance`] has said it is done.
    pub fn mesh(&self) -> &SolidMesh {
        const NOTHING: &SolidMesh =
            &SolidMesh { vertices: Vec::new(), indices: Vec::new(), spans: Vec::new(), deltas: Vec::new() };
        match &self.pass {
            Pass::Made(mesh) => mesh,
            _ => NOTHING,
        }
    }
}
