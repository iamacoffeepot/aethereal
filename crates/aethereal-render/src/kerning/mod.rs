//! Pair kerning: how much closer, or further apart, a font sets two glyphs side by side. Read from `GPOS`'s pair
//! adjustments under its `kern` feature, or, for a font without them, from the older `kern` table. Every list is
//! sorted, each entry once, and searched by halves: a shape that is written as it is held. A font's kern feature is
//! many small subtables, most of which cannot hold a given pair because they do not cover its left glyph, so the
//! kerning is indexed once, when it is built, by left glyph: a pair searches the index for its left glyph, then only
//! the subtables that cover it, each already narrowed to that glyph's run of pairs or its class.

#[cfg(test)]
mod tests;

use crate::font::MetricsMalformed;
use crate::metrics::codec::{Reader, Writer};

/// The pairs a font kerns: lookups, each applied in turn, their adjustments summed. Each lookup is subtables, of
/// which the first that holds a pair adjusts it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Kerning {
    lookups: Vec<Vec<Pairs>>,
    /// Derived from `lookups` when the kerning is built, and never written: two kernings with equal lookups have
    /// equal indexes.
    index: Index,
}

/// Each left glyph some subtable covers, and the subtables that cover it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Index {
    /// The left glyphs covered, sorted, each once.
    lefts: Vec<u16>,
    /// Where each left glyph's covers start in `covers`, and, last, where they end: one more than `lefts`.
    starts: Vec<u32>,
    /// The subtables that cover each left glyph, in lookup order, then subtable order.
    covers: Vec<Cover>,
}

/// A subtable that covers a left glyph, and where in it that glyph's pairs are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cover {
    lookup: u32,
    subtable: u32,
    reach: Reach,
}

/// Where a subtable keeps one left glyph's pairs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// The run of listed pairs whose left glyph it is, sorted by their right.
    Listed { from: u32, to: u32 },
    /// The glyph's class: its row of adjustments.
    Classed { row: u16 },
}

/// One subtable of pairs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pairs {
    /// Each pair listed, with its adjustment in font units, sorted by its left glyph then its right, each pair once:
    /// `GPOS` pair adjustment format 1, and `kern` format 0.
    Listed(Vec<Pair>),
    /// Pairs by the classes of their glyphs: `GPOS` pair adjustment format 2.
    Classes(Classes),
}

/// A pair kerned, and its adjustment in font units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pair {
    pub left: u16,
    pub right: u16,
    pub adjustment: i16,
}

/// Pairs kerned by class: a pair whose left glyph is covered is adjusted by the value its glyphs' classes meet at, zero
/// when either glyph is in no class.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Classes {
    /// The left glyphs the subtable covers, sorted, each once.
    pub covered: Vec<u16>,
    /// Each left glyph's class, those not listed in class 0, sorted by glyph, each once.
    pub left: Vec<Class>,
    /// Each right glyph's class, those not listed in class 0, sorted by glyph, each once.
    pub right: Vec<Class>,
    /// How many classes right glyphs have: the length of each left class's row.
    pub row: u16,
    /// The adjustment for each left class and right class, a row for each left class.
    pub adjustments: Vec<i16>,
}

/// A glyph's class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Class {
    pub glyph: u16,
    pub class: u16,
}

/// The byte written before a subtable of listed pairs.
const LISTED: u8 = 0;

/// The byte written before a subtable of pairs by class.
const CLASSED: u8 = 1;

impl Kerning {
    /// The kerning of `lookups`, indexed by left glyph.
    pub fn new(lookups: Vec<Vec<Pairs>>) -> Self {
        let index = Index::of(&lookups);
        Self { lookups, index }
    }

    /// The adjustment between `left` and `right`, in font units.
    pub fn between(&self, left: u16, right: u16) -> i32 {
        self.index
            .covers(left)
            .chunk_by(|before, after| before.lookup == after.lookup)
            .filter_map(|lookup| lookup.iter().find_map(|cover| self.adjust(*cover, right)))
            .map(i32::from)
            .sum()
    }

    /// The adjustment `cover`'s subtable makes between its left glyph and `right`, if it holds the pair.
    fn adjust(&self, cover: Cover, right: u16) -> Option<i16> {
        let pairs = self.lookups.get(cover.lookup as usize)?.get(cover.subtable as usize)?;
        match (pairs, cover.reach) {
            (Pairs::Listed(listed), Reach::Listed { from, to }) => {
                let run = listed.get(from as usize..to as usize)?;
                let at = run.binary_search_by_key(&right, |pair| pair.right).ok()?;
                run.get(at).map(|pair| pair.adjustment)
            }
            (Pairs::Classes(classes), Reach::Classed { row }) => Some(classes.at(row, right)),
            _ => None,
        }
    }

    /// Writes each lookup, each its subtables.
    pub fn write(&self, writer: &mut Writer) {
        writer.count(self.lookups.len());
        for lookup in &self.lookups {
            writer.count(lookup.len());
            for pairs in lookup {
                pairs.write(writer);
            }
        }
    }

    /// Reads the lookups [`Self::write`] wrote.
    pub fn read_from(reader: &mut Reader<'_>) -> Result<Self, MetricsMalformed> {
        // A lookup is at least its count of subtables, and a subtable at least its form and a count.
        let lookups = (0..reader.count(8)?)
            .map(|_| (0..reader.count(9)?).map(|_| Pairs::read_from(reader)).collect())
            .collect::<Result<Vec<Vec<Pairs>>, MetricsMalformed>>()?;

        Ok(Self::new(lookups))
    }
}

impl Index {
    /// The index of `lookups`: each left glyph a subtable covers, with every subtable that covers it.
    fn of(lookups: &[Vec<Pairs>]) -> Self {
        let mut covered = Vec::new();
        for (lookup, subtables) in (0u32..).zip(lookups) {
            for (subtable, pairs) in (0u32..).zip(subtables) {
                pairs.cover(|left, reach| covered.push((left, Cover { lookup, subtable, reach })));
            }
        }
        // Stable, so each glyph's covers stay in lookup order, then subtable order.
        covered.sort_by_key(|(left, _)| *left);

        let mut index = Self { lefts: Vec::new(), starts: Vec::new(), covers: Vec::with_capacity(covered.len()) };
        for (left, cover) in covered {
            if index.lefts.last() != Some(&left) {
                index.lefts.push(left);
                index.starts.push(index.end());
            }
            index.covers.push(cover);
        }
        index.starts.push(index.end());

        index
    }

    /// Where the next cover goes in `covers`.
    fn end(&self) -> u32 {
        u32::try_from(self.covers.len()).unwrap_or(u32::MAX)
    }

    /// The subtables that cover `left`, none when no subtable does.
    fn covers(&self, left: u16) -> &[Cover] {
        match self.lefts.binary_search(&left) {
            Ok(at) => self.run(at),
            Err(_) => &[],
        }
    }

    /// The covers of the `at`th left glyph.
    fn run(&self, at: usize) -> &[Cover] {
        let from = self.starts.get(at).map_or(0, |start| *start as usize);
        let to = self.starts.get(at + 1).map_or(0, |end| *end as usize);
        self.covers.get(from..to).unwrap_or_default()
    }
}

impl Pairs {
    /// Hands `cover` each left glyph this subtable covers, with where its pairs are.
    fn cover(&self, mut cover: impl FnMut(u16, Reach)) {
        match self {
            Self::Listed(pairs) => {
                let mut from = 0u32;
                for run in pairs.chunk_by(|before, after| before.left == after.left) {
                    let to = from.saturating_add(u32::try_from(run.len()).unwrap_or(u32::MAX));
                    let left = run.first().map_or(0, |pair| pair.left);
                    cover(left, Reach::Listed { from, to });
                    from = to;
                }
            }
            Self::Classes(classes) => {
                for left in &classes.covered {
                    cover(*left, Reach::Classed { row: class_of(&classes.left, *left) });
                }
            }
        }
    }

    /// Writes the subtable: its form, then its lists.
    fn write(&self, writer: &mut Writer) {
        match self {
            Self::Listed(pairs) => {
                writer.u8(LISTED);
                writer.count(pairs.len());
                for pair in pairs {
                    writer.u16(pair.left);
                    writer.u16(pair.right);
                    writer.i16(pair.adjustment);
                }
            }
            Self::Classes(classes) => {
                writer.u8(CLASSED);
                classes.write(writer);
            }
        }
    }

    /// Reads a subtable [`Self::write`] wrote, refusing pairs out of order or listed twice.
    fn read_from(reader: &mut Reader<'_>) -> Result<Self, MetricsMalformed> {
        match reader.u8()? {
            LISTED => {
                let pairs = (0..reader.count(6)?)
                    .map(|_| Ok(Pair { left: reader.u16()?, right: reader.u16()?, adjustment: reader.i16()? }))
                    .collect::<Result<Vec<_>, MetricsMalformed>>()?;
                let sorted =
                    pairs.is_sorted_by(|before, after| (before.left, before.right) < (after.left, after.right));
                if !sorted {
                    return Err(MetricsMalformed::Kerning);
                }
                Ok(Self::Listed(pairs))
            }
            CLASSED => Classes::read_from(reader).map(Self::Classes),
            _ => Err(MetricsMalformed::Kerning),
        }
    }
}

impl Classes {
    /// The adjustment between a covered left glyph of class `row` and `right`.
    fn at(&self, row: u16, right: u16) -> i16 {
        let column = usize::from(class_of(&self.right, right));
        let index = usize::from(row) * usize::from(self.row) + column;
        self.adjustments.get(index).copied().unwrap_or(0)
    }

    /// Writes the covered glyphs, the left glyphs' classes and the right's, the row's length, and the adjustments.
    fn write(&self, writer: &mut Writer) {
        writer.count(self.covered.len());
        for glyph in &self.covered {
            writer.u16(*glyph);
        }
        for classes in [&self.left, &self.right] {
            writer.count(classes.len());
            for class in classes {
                writer.u16(class.glyph);
                writer.u16(class.class);
            }
        }
        writer.u16(self.row);
        writer.count(self.adjustments.len());
        for adjustment in &self.adjustments {
            writer.i16(*adjustment);
        }
    }

    /// Reads a subtable [`Self::write`] wrote, refusing glyphs out of order or listed twice.
    fn read_from(reader: &mut Reader<'_>) -> Result<Self, MetricsMalformed> {
        let covered = (0..reader.count(2)?).map(|_| reader.u16()).collect::<Result<Vec<_>, _>>()?;
        let left = read_classes(reader)?;
        let right = read_classes(reader)?;
        let row = reader.u16()?;
        let adjustments = (0..reader.count(2)?).map(|_| reader.i16()).collect::<Result<Vec<_>, _>>()?;
        let sorted = covered.is_sorted_by(|before, after| before < after);
        if !sorted {
            return Err(MetricsMalformed::Kerning);
        }

        Ok(Self { covered, left, right, row, adjustments })
    }
}

/// The class `classes` gives `glyph`: 0 when it lists none.
fn class_of(classes: &[Class], glyph: u16) -> u16 {
    classes
        .binary_search_by_key(&glyph, |class| class.glyph)
        .ok()
        .and_then(|at| classes.get(at))
        .map_or(0, |class| class.class)
}

/// Reads a list of glyphs' classes, refusing glyphs out of order or listed twice.
fn read_classes(reader: &mut Reader<'_>) -> Result<Vec<Class>, MetricsMalformed> {
    let classes = (0..reader.count(4)?)
        .map(|_| Ok(Class { glyph: reader.u16()?, class: reader.u16()? }))
        .collect::<Result<Vec<_>, MetricsMalformed>>()?;
    let sorted = classes.is_sorted_by(|before, after| before.glyph < after.glyph);
    if !sorted {
        return Err(MetricsMalformed::Kerning);
    }

    Ok(classes)
}
