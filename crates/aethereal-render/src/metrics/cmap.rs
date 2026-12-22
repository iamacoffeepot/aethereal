//! `cmap`: which glyph draws each character. Of the font's subtables, one Unicode subtable is read: a format 12 one,
//! which reaches every plane, before a format 4 one, which reaches only the basic multilingual plane.

use crate::font::MetricsMalformed;
use crate::metrics::codec::{Reader, Writer};

/// A font's characters and the glyphs that draw them, as runs of characters drawn by runs of glyphs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CharacterMap {
    /// Sorted by their first character, none overlapping.
    groups: Vec<Group>,
    /// The glyph that draws each ASCII character, 0 for one the font has no glyph for: what the groups say, found once
    /// when the map is made, so the characters most text is made of are found without a search.
    ascii: Box<[u16; ASCII]>,
}

/// How many characters ASCII has.
const ASCII: usize = 128;

/// A run of characters drawn by a run of glyphs: `start` by `glyph`, `start + 1` by `glyph + 1`, up to `end`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Group {
    pub start: u32,
    pub end: u32,
    pub glyph: u32,
}

/// The last character Unicode has.
pub const LAST_CHARACTER: u32 = 0x10_FFFF;

impl CharacterMap {
    /// The map of `groups`, which are sorted by their first character, none overlapping.
    #[must_use]
    pub fn new(groups: Vec<Group>) -> Self {
        let mut ascii = Box::new([0; ASCII]);
        for (character, glyph) in (0..).zip(ascii.as_mut()) {
            *glyph = searched(&groups, character).unwrap_or(0);
        }

        Self { groups, ascii }
    }

    /// The glyph that draws `character`, if the font has one.
    pub fn glyph(&self, character: u32) -> Option<u16> {
        let ascii = usize::try_from(character).ok().and_then(|at| self.ascii.get(at));
        match ascii {
            Some(&glyph) => Some(glyph).filter(|&glyph| glyph != 0),
            None => searched(&self.groups, character),
        }
    }

    /// Writes the map's groups, each its first and last character and its first glyph.
    pub(super) fn write(&self, writer: &mut Writer) {
        writer.count(self.groups.len());
        for group in &self.groups {
            writer.u32(group.start);
            writer.u32(group.end);
            writer.u32(group.glyph);
        }
    }

    /// Reads the groups [`Self::write`] wrote, of a font of `glyph_count` glyphs, refusing groups out of order, that
    /// overlap, that reach past Unicode, or whose glyphs run past the font's: the map a font's reading makes.
    pub(super) fn read_from(reader: &mut Reader<'_>, glyph_count: usize) -> Result<Self, MetricsMalformed> {
        let refused = MetricsMalformed::Characters;
        let count = reader.count(12)?;
        let mut groups = Vec::with_capacity(count);
        let mut after = 0;
        for _ in 0..count {
            let group = Group { start: reader.u32()?, end: reader.u32()?, glyph: reader.u32()? };
            let last = group.end.checked_sub(group.start).and_then(|length| group.glyph.checked_add(length));
            let drawn = last.and_then(|last| usize::try_from(last).ok()).is_some_and(|last| last < glyph_count);
            let ordered = group.start >= after && group.end <= LAST_CHARACTER;
            let kept = drawn && ordered;
            if !kept {
                return Err(refused);
            }
            after = group.end + 1;
            groups.push(group);
        }

        Ok(Self::new(groups))
    }
}

/// The glyph `groups` draw `character` by, if they draw it: a search by its first character.
fn searched(groups: &[Group], character: u32) -> Option<u16> {
    let group = groups.get(groups.partition_point(|group| group.end < character))?;
    let inside = group.start <= character;
    if !inside {
        return None;
    }
    u16::try_from(group.glyph + (character - group.start)).ok().filter(|&glyph| glyph != 0)
}

#[cfg(test)]
mod tests {
    use super::{CharacterMap, Group, searched};

    #[test]
    fn an_ascii_character_draws_by_the_glyph_its_groups_name() {
        // Catches the ASCII table built off by one, answering a character its groups leave out, or naming glyph 0 where
        // the search answers none; and a character past ASCII, across a group that straddles its end, read from the
        // table. The plain search is the oracle.
        let groups = vec![
            Group { start: 0, end: 0, glyph: 0 },
            Group { start: 32, end: 64, glyph: 3 },
            Group { start: 66, end: 66, glyph: 40 },
            Group { start: 120, end: 140, glyph: 50 },
            Group { start: 0x2026, end: 0x2026, glyph: 90 },
        ];
        let map = CharacterMap::new(groups.clone());

        for character in (0..=300).chain([0x2026, 0x2027, 0x10_FFFF]) {
            assert_eq!(map.glyph(character), searched(&groups, character), "character {character}");
        }
    }
}
