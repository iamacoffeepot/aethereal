//! A tree's nodes in tree order, and the trees refused before they are laid out.

use super::{Flat, ItemKey, KeyPath, MOST_DEPTH, Node, Segment, Shape, Tree, TreeRefused};
use crate::style::Style;
use crate::widgets::Column;

/// A column at `place` over `children`.
fn column(place: u32, children: Vec<Node>) -> Node {
    Node::new(Segment::Place(place), Column, Style::default(), children)
}

#[test]
fn nodes_come_in_tree_order_each_with_its_path_and_its_children() {
    // Catches a walk that hands children before their parent, or in reverse, which would draw a later sibling under an
    // earlier one; and children counted from the wrong place in the list, which would lay out one node's children
    // under another.
    let tree = Tree::new(column(0, vec![column(0, vec![column(4, Vec::new())]), column(2, Vec::new())]));

    let mut shape = Shape::default();

    let Ok(flattened) = tree.flat(&mut shape) else {
        panic!("the tree is walked");
    };
    let flat = flattened.nodes;

    let paths: Vec<KeyPath> = flat.iter().map(|flat| (*flat.path).clone()).collect();
    let place = |segments: &[u32]| KeyPath::of(&segments.iter().map(|at| Segment::Place(*at)).collect::<Vec<_>>());
    assert_eq!(paths, vec![place(&[0]), place(&[0, 0]), place(&[0, 0, 4]), place(&[0, 2])]);
    let children: Vec<Vec<usize>> = flat.iter().map(|flat| flat.children.to_vec()).collect();
    assert_eq!(children, vec![vec![1, 3], vec![2], vec![], vec![]]);
}

#[test]
fn a_tree_with_two_siblings_of_one_segment_or_too_deep_is_refused() {
    // Catches two siblings given one key, which would share one widget state and overwrite each other's draws; and a
    // tree deeper than the cap, which Taffy, which recurses, would lay out until the stack ran out.
    let twice = Tree::new(column(0, vec![column(1, Vec::new()), column(1, Vec::new())]));
    let mut deep = column(0, Vec::new());
    for _ in 0..MOST_DEPTH {
        deep = column(0, vec![deep]);
    }

    let refused = twice.flat(&mut Shape::default()).err();
    let too_deep = Tree::new(deep).flat(&mut Shape::default()).err();

    let path = KeyPath::of(&[Segment::Place(0), Segment::Place(1)]);
    assert_eq!(refused, Some(TreeRefused::Twice { path }));
    assert!(matches!(too_deep, Some(TreeRefused::Deep { .. })), "{too_deep:?}");
}

#[test]
fn an_item_whose_key_an_earlier_sibling_has_is_left_out_and_named_never_merged() {
    // Catches two items of one key merged into one widget state, so one's hover or caret shows on the other; the whole
    // screen refused for a fault in the game's data, so it blanks; and the later item kept in place of the earlier, so
    // which one shows flips as the list reorders.
    let item = |key: u64, children| Node::new(Segment::Item(ItemKey::new(key)), Column, Style::default(), children);
    let list = column(0, vec![item(1, Vec::new()), item(2, Vec::new()), item(1, vec![column(0, Vec::new())])]);

    let tree = Tree::new(list);
    let mut shape = Shape::default();
    let Ok(flattened) = tree.flat(&mut shape) else {
        panic!("a list with a key twice is still walked");
    };

    let path = |key: u64| KeyPath::of(&[Segment::Place(0), Segment::Item(ItemKey::new(key))]);
    let paths: Vec<KeyPath> = flattened.nodes.iter().map(|flat| (*flat.path).clone()).collect();
    assert_eq!(paths, vec![KeyPath::of(&[Segment::Place(0)]), path(1), path(2)], "the first of the key is kept, alone");
    assert_eq!(flattened.twice, vec![path(1)]);
}

#[test]
fn picking_walks_the_nodes_a_flattening_holds_in_its_order_and_refuses_what_it_refuses() {
    // Catches a pick that strays from the flattening it stands in for: a node visited twice under an item key an
    // earlier sibling has, so a tooltip there would wait twice, or a later sibling met before an earlier one's
    // children, so the topmost of two popups would be taken for the lower.
    let item = |key: u64, children| Node::new(Segment::Item(ItemKey::new(key)), Column, Style::default(), children);
    let first = item(5, vec![column(0, Vec::new())]);
    let again = item(5, vec![column(1, Vec::new())]);
    let list = column(3, vec![first, item(2, Vec::new()), again]);
    let tree = Tree::new(column(0, vec![column(0, vec![column(4, Vec::new())]), list]));
    let twice = Tree::new(column(0, vec![column(1, Vec::new()), column(1, Vec::new())]));

    let Ok(picked) = tree.picked(|_| true) else {
        panic!("the tree is walked");
    };
    let refused = twice.picked(|_| true).err();

    let mut shape = Shape::default();
    let Ok(flattened) = tree.flat(&mut shape) else {
        panic!("the tree is flattened");
    };
    let flat: Vec<KeyPath> = flattened.nodes.iter().map(|flat| (*flat.path).clone()).collect();
    let paths: Vec<KeyPath> = picked.into_iter().map(|(path, _)| path).collect();
    assert_eq!(paths, flat);
    let path = KeyPath::of(&[Segment::Place(0), Segment::Place(1)]);
    assert_eq!(refused, Some(TreeRefused::Twice { path }));
}

#[test]
fn a_kept_shape_is_read_for_the_tree_it_was_flattened_from_and_for_no_other() {
    // Catches paths read from a shape that no longer stands for the tree, so Tab or a selection names a widget at
    // another's path; a list holding an item twice read past the one its flattening left out; and a read that numbers
    // the shape as a flattening, so the next layout takes itself as not following the last and lets go of every layout.
    let item = |key: u64| Node::new(Segment::Item(ItemKey::new(key)), Column, Style::default(), Vec::new());
    let tree = |items: Vec<Node>| Tree::new(column(0, vec![column(0, vec![column(4, Vec::new())]), column(2, items)]));
    let laid = tree(vec![item(1), item(2)]);
    let mut shape = Shape::default();
    let Ok(flattened) = laid.flat(&mut shape) else {
        panic!("the tree is flattened");
    };
    let listed = |nodes: &[Flat<'_>]| -> Vec<(KeyPath, Vec<usize>)> {
        nodes.iter().map(|flat| ((*flat.path).clone(), flat.children.to_vec())).collect()
    };
    let flat = listed(&flattened.nodes);
    let first = flattened.generation;

    let rebuilt = tree(vec![item(1), item(2)]);
    let read = rebuilt.flat_kept(&shape).map(|nodes| listed(&nodes));
    let reordered = tree(vec![item(2), item(1)]).flat_kept(&shape).is_some();
    let grown = tree(vec![item(1), item(2), item(3)]).flat_kept(&shape).is_some();
    let twice = tree(vec![item(1), item(2), item(2)]).flat_kept(&shape).is_some();
    let next = rebuilt.flat(&mut shape).map(|flattened| flattened.generation);

    assert_eq!(read, Some(flat));
    assert!(!reordered, "a list reordered stands otherwise");
    assert!(!grown, "a list grown stands otherwise");
    assert!(!twice, "an item held twice is not read past");
    assert_eq!(next, Ok(first + 1), "reading numbers no flattening");
}
