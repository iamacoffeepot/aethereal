//! The index by left glyph: it must answer every pair as searching every subtable in turn does.

use super::*;
#[cfg(feature = "host")]
use crate::font::Font;
#[cfg(feature = "host")]
use crate::host::font::tests::NOTO;
#[cfg(feature = "host")]
use crate::host::text::faces::SANS;

/// The plain answer, searching every subtable of every lookup for the pair, as the kerning did before it was indexed:
/// the oracle the index is checked against.
fn searched(lookups: &[Vec<Pairs>], left: u16, right: u16) -> i32 {
    lookups.iter().filter_map(|lookup| lookup.iter().find_map(|pairs| held(pairs, left, right))).map(i32::from).sum()
}

/// The adjustment `pairs` makes between `left` and `right`, if it holds the pair: a listed pair found, or a left glyph
/// covered by class.
fn held(pairs: &Pairs, left: u16, right: u16) -> Option<i16> {
    match pairs {
        Pairs::Listed(listed) => {
            let at = listed.binary_search_by_key(&(left, right), |pair| (pair.left, pair.right)).ok()?;
            listed.get(at).map(|pair| pair.adjustment)
        }
        Pairs::Classes(classes) => {
            classes.covered.binary_search(&left).ok()?;
            Some(classes.at(class_of(&classes.left, left), right))
        }
    }
}

/// Pairs listed, each `(left, right, adjustment)`.
fn listed(pairs: &[(u16, u16, i16)]) -> Pairs {
    Pairs::Listed(pairs.iter().map(|&(left, right, adjustment)| Pair { left, right, adjustment }).collect())
}

#[test]
fn the_first_subtable_that_holds_a_pair_adjusts_it_and_each_lookup_adds() {
    // Catches an index that loses the order of a lookup's subtables, stops a lookup at a listed subtable that covers
    // the left glyph but not the pair, lets a class subtable that covers it with class 0 fall through, or stops at the
    // first lookup rather than summing them.
    let classes = Classes {
        covered: vec![5, 6],
        left: vec![Class { glyph: 5, class: 1 }],
        right: vec![Class { glyph: 8, class: 1 }],
        row: 2,
        adjustments: vec![0, -3, 0, -30],
    };
    let first = vec![listed(&[(5, 7, -10), (5, 9, -20)]), Pairs::Classes(classes)];
    let second = vec![listed(&[(5, 4, 7), (6, 8, 1)])];
    let kerning = Kerning::new(vec![first, second]);

    let pairs = [(5, 7), (5, 9), (5, 8), (6, 8), (5, 4), (6, 4), (9, 9)];
    let between = pairs.map(|(left, right)| kerning.between(left, right));

    assert_eq!(between, [-10, -20, -30, -2, 7, 0, 0]);
}

/// Every pair of the first `glyphs` glyphs of `font` is kerned by the index as by searching every subtable.
#[cfg(feature = "host")]
fn agrees_on(font: &[u8], glyphs: u16) {
    let font = Font::read(font).expect("the font reads");
    let kerning = &font.metrics().kerning;

    let pairs = (0..glyphs).flat_map(|left| (0..glyphs).map(move |right| (left, right)));
    let differ = pairs
        .filter(|&(left, right)| kerning.between(left, right) != searched(&kerning.lookups, left, right))
        .collect::<Vec<_>>();

    assert!(kerning.lookups.iter().map(Vec::len).sum::<usize>() > 1, "the font kerns by more than one subtable");
    assert_eq!(differ, Vec::new());
}

#[cfg(feature = "host")]
#[test]
fn the_index_kerns_every_pair_of_real_fonts_as_searching_every_subtable_does() {
    // Catches an index built wrong from a real font's many subtables, listed and by class: a run of listed pairs cut at
    // the wrong place, a left glyph's class taken from the wrong list, or a glyph's covers out of lookup order.
    agrees_on(NOTO, 600);
    agrees_on(SANS, 600);
}
