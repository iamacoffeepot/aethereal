/// A corner of the lattice, or the cell above it along every axis: its three coordinates, their bits interleaved.
///
/// In this order the cells of any cube that halving makes are one run, so a coarser cell is a range of finer ones, and
/// places near each other in it are near each other in space.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place(u64);

/// The bits of the first coordinate. Those of the second and the third are one and two above them.
const FIRST: u64 = 0x1249_2492_4924_9249;

impl Place {
    /// How many bits a coordinate has.
    pub const BITS: u32 = 21;

    /// The least place there is, the first cell of the cube that holds every other.
    pub const LEAST: Self = Self(0);

    /// The place at `coordinates`, each below two to the [`Place::BITS`].
    pub fn new(coordinates: [u32; 3]) -> Self {
        let [first, second, third] = coordinates.map(spread);
        Self(first | second << 1 | third << 2)
    }

    pub fn coordinates(self) -> [u32; 3] {
        [0, 1, 2].map(|axis| gather(self.0 >> axis))
    }

    /// The next place along `axis`.
    pub fn after(self, axis: usize) -> Self {
        let bits = FIRST << axis;
        Self(((self.0 | !bits).wrapping_add(1) & bits) | (self.0 & !bits))
    }

    /// The place before along `axis`.
    pub fn before(self, axis: usize) -> Self {
        let bits = FIRST << axis;
        Self(((self.0 & bits).wrapping_sub(1) & bits) | (self.0 & !bits))
    }

    /// The eight corners of the cell at this place.
    pub fn corners(self) -> [Self; 8] {
        let mut corners = [self; 8];
        for (number, corner) in corners.iter_mut().enumerate() {
            for axis in (0..3).filter(|axis| number >> axis & 1 == 1) {
                *corner = corner.after(axis);
            }
        }
        corners
    }

    /// The eight halves of the cube here that has been doubled `level` times, at least once, in their order.
    pub fn halves(self, level: u32) -> impl DoubleEndedIterator<Item = Self> {
        (0..8).map(move |half: u64| Self(self.0 | half << (3 * (level - 1))))
    }

    /// The cube that has been doubled `level` times which holds this place: the same number for all it holds.
    pub fn cube(self, level: u32) -> u64 {
        self.0 >> (3 * level)
    }

    /// The first place of the cube that has been doubled `level` times which holds this one.
    pub fn first_of(self, level: u32) -> Self {
        Self(self.cube(level) << (3 * level))
    }
}

/// The bits of `coordinate`, each two apart from the next.
fn spread(coordinate: u32) -> u64 {
    let mut bits = u64::from(coordinate);
    for (shift, kept) in [
        (32, 0x001f_0000_0000_ffff),
        (16, 0x001f_0000_ff00_00ff),
        (8, 0x100f_00f0_0f00_f00f),
        (4, 0x10c3_0c30_c30c_30c3),
        (2, FIRST),
    ] {
        bits = (bits | bits << shift) & kept;
    }
    bits
}

/// Every third bit of `spread`, side by side.
fn gather(spread: u64) -> u32 {
    let mut bits = spread & FIRST;
    for (shift, kept) in [
        (2, 0x10c3_0c30_c30c_30c3),
        (4, 0x100f_00f0_0f00_f00f),
        (8, 0x001f_0000_ff00_00ff),
        (16, 0x001f_0000_0000_ffff),
        (32, 0x0000_0000_001f_ffff),
    ] {
        bits = (bits | bits >> shift) & kept;
    }
    #[expect(clippy::cast_possible_truncation, reason = "21 bits are left")]
    let gathered = bits as u32;
    gathered
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_moves_one_coordinate_by_one() {
        // Catches a carry that spills into another axis' bits, which would join a cell to one across the lattice.
        let mut place = Place::LEAST;
        let mut coordinates = [0_u32; 3];
        for step in 0..3_000_usize {
            let axis = step * step % 3;
            let run = 1 + step % 97;
            for _ in 0..run {
                place = place.after(axis);
                coordinates[axis] += 1;
            }
            if step % 5 == 0 {
                place = place.before(axis);
                coordinates[axis] -= 1;
            }

            assert_eq!(place.coordinates(), coordinates);
        }
    }

    #[test]
    fn the_halves_of_a_cube_fill_it() {
        // Catches a half put at the wrong scale: the search would leave out a part of space, or look at one twice.
        let cube = Place::LEAST.halves(4).nth(5).map_or(Place::LEAST, |half| half);
        let corners: Vec<[u32; 3]> = cube.halves(3).map(Place::coordinates).collect();

        assert_eq!(cube.coordinates(), [8, 0, 8]);
        assert_eq!(corners[0], [8, 0, 8]);
        assert_eq!(corners[7], [12, 4, 12]);
        assert!(cube.halves(3).all(|half| half.cube(3) == cube.cube(3)));
    }
}
