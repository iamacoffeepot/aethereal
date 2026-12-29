use crate::BoneId;

/// The most bones an [`Influences`] holds.
pub const MOST_INFLUENCES: usize = 8;

/// How much each bone pulls a point: each bone once, the heaviest first, and of two as heavy the lower id first.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Influences {
    bones: [(BoneId, f32); MOST_INFLUENCES],
    held: usize,
    rest: f32,
}

impl Influences {
    /// The whole pull of each bone in `shares`, which may name a bone more than once and is left sorted by bone. A
    /// share of nothing is no pull.
    ///
    /// Each bone is summed before any is let go, so a bone that comes in many light shares is not lost for that.
    #[must_use]
    pub fn gather(shares: &mut [(BoneId, f32)]) -> Self {
        shares.sort_by_key(|(bone, _)| *bone);
        let mut gathered = Self { bones: [(BoneId(0), 0.0); MOST_INFLUENCES], held: 0, rest: 0.0 };
        for pulls in shares.chunk_by(|(one, _), (next, _)| one == next) {
            let pull: f32 = pulls.iter().map(|(_, share)| share).sum();
            if pull > 0.0 {
                gathered.hold(pulls[0].0, pull);
            }
        }
        gathered
    }

    /// Puts a bone that is not held yet in its place, and the lightest into the rest when there is no room.
    fn hold(&mut self, bone: BoneId, pull: f32) {
        let place = self.bones().iter().take_while(|(_, held)| *held >= pull).count();
        if place == MOST_INFLUENCES {
            self.rest += pull;
            return;
        }

        if self.held == MOST_INFLUENCES {
            self.rest += self.bones[MOST_INFLUENCES - 1].1;
        } else {
            self.held += 1;
        }
        self.bones[place..self.held].rotate_right(1);
        self.bones[place] = (bone, pull);
    }

    /// The bones and their pulls.
    #[must_use]
    pub fn bones(&self) -> &[(BoneId, f32)] {
        &self.bones[..self.held]
    }

    /// The pull of the bones that found no place, which with the pulls of those that did sums to 1.
    #[must_use]
    pub fn rest(&self) -> f32 {
        self.rest
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    #[test]
    fn the_heaviest_bones_are_held_and_the_rest_is_told() {
        // Catches a bone let go before its later shares are counted, a full set that keeps a bone lighter than one
        // it lets go, and a pull that is dropped and told nowhere.
        let light = (0..10).map(|bone| (BoneId(bone), f32::from(bone + 1) / 128.0));
        let split = [(BoneId(20), 0.25), (BoneId(21), 0.0), (BoneId(20), 0.25)];
        let mut shares: Vec<(BoneId, f32)> = split[..2].iter().copied().chain(light).chain([split[2]]).collect();

        let influences = Influences::gather(&mut shares);
        let bones: Vec<u16> = influences.bones().iter().map(|(bone, _)| bone.0).collect();

        assert_eq!(bones, [20, 9, 8, 7, 6, 5, 4, 3]);
        assert_eq!(influences.bones()[0].1, 0.5);
        assert_eq!(influences.rest(), 6.0 / 128.0);
    }
}
