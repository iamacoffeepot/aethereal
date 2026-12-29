//! How a bake is cut into slabs.

/// Whether a bake has more to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum Progress {
    /// Another slab is wanted.
    More,
    /// It is made.
    Done,
}

/// What is left of a slab: one for each cell looked at, for each crossing, vertex, and triangle worked out, and for
/// each few values put in order.
#[derive(Debug)]
pub struct Work {
    left: u32,
}

impl Work {
    /// A slab of `cells`, and of one at the least, so that every slab gets on.
    pub fn slab(cells: u32) -> Self {
        Self { left: cells.max(1) }
    }

    /// Counts `cells` done, which may be more than were left.
    pub fn spend(&mut self, cells: u32) {
        self.left = self.left.saturating_sub(cells);
    }

    pub fn is_spent(&self) -> bool {
        self.left == 0
    }
}
