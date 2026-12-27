//! A screen's marks: one mark for each SVG document however many widgets show it, the layout drawn once it is made with
//! the mark program, its texture released once no widget shows it after the list that named it is replaced, and a
//! refusal logged, naming why, with nothing drawn.

use super::super::input::tests::laid;
use super::super::orders::Order;
use super::super::tests::{id, screen};
use super::super::{Outcome, Screen};
use crate::style::Style;
use crate::svg::SvgSource;
use crate::tree::{Node, Segment, Tree};
use crate::widgets::{Column, Svg};
use aethereal_actor::{Answered, Level};
use aethereal_data::text;
use aethereal_math::Vec2;
use aethereal_render::Release;
use aethereal_render::mark::{MarkMade, MarkRefused, Marked};
use aethereal_render::placement::Resource;
use aethereal_render::program::ProgramId;
use aethereal_render::texture::TextureId;

/// A document: a square in a `viewBox` 24 across.
fn square() -> SvgSource {
    SvgSource::new(r#"<svg viewBox="0 0 24 24"><path d="M4 4h16v16H4z"/></svg>"#)
}

/// A column of `count` widgets showing `source`.
fn shown(source: &SvgSource, count: u32) -> Tree {
    let marks = (0..count)
        .map(|at| Node::new(Segment::Place(at), Svg::new(source.clone()), Style::default(), Vec::new()))
        .collect();

    Tree::new(Node::new(Segment::Place(0), Column, Style::default(), marks))
}

/// The mark of a square document, its texture `texture`.
fn made(texture: TextureId) -> MarkMade {
    MarkMade {
        texture,
        view_box: Vec2::new(24.0, 24.0),
        size: Vec2::new(24.0, 24.0),
        width: 72,
        height: 72,
        field_size: 64,
        range: 4.0,
    }
}

/// Lays `tree` out twice, answering each mark asked for as `answer` says of the number 500 on: each layout's outcome,
/// and every order sent.
fn marked(screen: &mut Screen, tree: impl Fn() -> Tree, answer: impl Fn(u64) -> Marked) -> (Vec<Outcome>, Vec<Order>) {
    let mut outcomes = Vec::new();
    let mut every = Vec::new();
    let mut asked = 500;
    for _ in 0..2 {
        let (outcome, orders) = laid(screen, tree(), &[]);
        for order in &orders {
            if let Order::Mark(context, _) = order {
                asked += 1;
                every.extend(screen.marked(Answered::Yes(answer(asked)), *context).orders().to_vec());
            }
        }
        outcomes.push(outcome);
        every.extend(orders);
    }

    (outcomes, every)
}

/// The programs and textures the placements among `orders` bind.
fn bound(orders: &[Order]) -> Vec<(ProgramId, TextureId)> {
    orders
        .iter()
        .filter_map(|order| match order {
            Order::Place(place, _) => Some(place),
            _ => None,
        })
        .flat_map(|place| &place.joins)
        .filter_map(|join| {
            let texture = join.bindings.iter().find_map(|bind| match bind.to {
                Resource::Texture(texture) => Some(texture),
                _ => None,
            });
            texture.map(|texture| (join.program, texture))
        })
        .collect()
}

#[test]
fn a_document_shown_twice_is_made_once_and_drawn_by_the_mark_program_once_it_is_made() {
    // Catches a mark asked for by each widget showing one icon, a layout drawn before its mark is made, which binds a
    // texture that does not exist, and a mark drawn by the library's program, which reads its field as a picture.
    let mut screen = screen();
    let source = square();

    let (outcomes, orders) = marked(&mut screen, || shown(&source, 2), |texture| Marked::Made(made(id(texture))));

    let asked = orders.iter().filter(|order| matches!(order, Order::Mark(..))).count();
    assert_eq!(asked, 1);
    assert_eq!(outcomes, vec![Outcome::Waiting, Outcome::Laid]);
    // Each widget draws its own placement, both from the one field, by the screen's mark program, id 6.
    let field: TextureId = id(501);
    assert_eq!(bound(&orders), vec![(id(6), field), (id(6), field)]);
}

#[test]
fn a_document_that_leaves_has_its_mark_released_after_the_list_that_named_it_is_replaced() {
    // Catches a mark kept after every widget showing it left, which leaks a texture for each icon a list scrolls past,
    // and one released before the list drawing it is replaced, which the renderer would draw from.
    let mut screen = screen();
    let source = square();
    let _ = marked(&mut screen, || shown(&source, 1), |texture| Marked::Made(made(id(texture))));

    let (_, orders) = laid(&mut screen, shown(&source, 0), &[]);

    let listed = orders.iter().position(|order| matches!(order, Order::List(_)));
    let released = orders.iter().position(|order| *order == Order::Release(Release::Texture(id(501))));
    let (Some(listed), Some(released)) = (listed, released) else {
        panic!("the list is sent and the mark's texture released: {orders:?}");
    };
    assert!(listed < released, "{orders:?}");
}

#[test]
fn a_document_refused_is_logged_naming_why_draws_nothing_and_is_not_asked_for_again() {
    // Catches a refusal dropped unsaid, which leaves an icon missing with no word of the stroke or filter it asked for,
    // a refused mark asked for again at every layout, and a layout that waits on it for good.
    let mut screen = screen();
    let source = square();
    let refused = MarkRefused::UnsupportedAttribute(text!("stroke=#000"));

    let (outcomes, orders) = marked(&mut screen, || shown(&source, 1), |_| Marked::Refused(refused.clone()));

    let asked = orders.iter().filter(|order| matches!(order, Order::Mark(..))).count();
    let logged = orders.iter().any(|order| match order {
        Order::Log(Level::Error, line) => line.contains("stroke=#000"),
        _ => false,
    });
    assert_eq!(asked, 1);
    assert!(logged, "{orders:?}");
    assert_eq!(outcomes, vec![Outcome::Waiting, Outcome::Laid]);
    assert_eq!(bound(&orders), Vec::new());
}

#[test]
fn closed_popup_skips_picture_and_svg_uploads_and_releases_on_close() {
    // Catches closed `Popup` subtrees eagerly uploading and pinning `Picture` and `Svg` GPU textures while hidden.
    use crate::pixels::Pixels;
    use crate::screen::input::tests::{hit, over, press, release};
    use crate::style::Length;
    use crate::tree::KeyPath;
    use crate::widgets::{Picture, Popup};
    use aethereal_render::texture::Textured;

    let mut screen = screen();
    let source = square();
    let pixels = Pixels::new(4, 4, vec![255; 4 * 4 * 4]).expect("valid 4x4 rgba pixels");
    let anchor_style = Style { width: Length::Pixels(40.0), height: Length::Pixels(24.0), ..Style::default() };
    let build = || {
        let anchor = Node::new(Segment::Place(0), Column, anchor_style.clone(), Vec::new());
        let content = Node::new(
            Segment::Place(1),
            Column,
            Style::default(),
            vec![
                Node::new(Segment::Place(0), Picture::new(pixels.clone()), Style::default(), Vec::new()),
                Node::new(Segment::Place(1), Svg::new(source.clone()), Style::default(), Vec::new()),
            ],
        );
        Tree::new(Node::new(
            Segment::Place(0),
            Column,
            Style::default(),
            vec![Node::new(Segment::Place(0), Popup::new(), Style::default(), vec![anchor, content])],
        ))
    };

    // While the popup is closed, neither Picture nor Svg may ask for GPU texture uploads.
    let (outcome, closed_orders) = laid(&mut screen, build(), &[]);
    assert_eq!(outcome, Outcome::Laid);
    assert!(
        !closed_orders.iter().any(|order| matches!(order, Order::Picture(..) | Order::Mark(..))),
        "closed popup must not upload hidden Picture or Svg textures: {closed_orders:?}",
    );

    // Click the popup anchor to open it: both Picture and Svg must now ask for textures.
    let popup_path = KeyPath::of(&[Segment::Place(0), Segment::Place(0)]);
    let entry = hit(&screen, &popup_path);
    press(&mut screen, entry, 2.0, 2.0);
    let _ = release(&mut screen, entry, 2.0, 2.0, over(entry, 2.0, 2.0));

    let (open_outcome, open_orders) = laid(&mut screen, build(), &[]);
    assert_eq!(open_outcome, Outcome::Waiting);
    let mut pic_asked = 0_usize;
    let mut mark_asked = 0_usize;
    for order in &open_orders {
        match order {
            Order::Picture(context, _) => {
                pic_asked += 1;
                let _ = screen.pictured(Answered::Yes(Textured::Made(id(601))), *context);
            }
            Order::Mark(context, _) => {
                mark_asked += 1;
                let _ = screen.marked(Answered::Yes(Marked::Made(made(id(602)))), *context);
            }
            _ => {}
        }
    }
    assert_eq!((pic_asked, mark_asked), (1, 1), "opening popup must upload both Picture and Svg once");
    let (ready_outcome, _) = laid(&mut screen, build(), &[]);
    assert_eq!(ready_outcome, Outcome::Laid);

    // Click the popup anchor again to close it: both hidden textures must be released.
    let entry = hit(&screen, &popup_path);
    press(&mut screen, entry, 2.0, 2.0);
    let _ = release(&mut screen, entry, 2.0, 2.0, over(entry, 2.0, 2.0));
    let (reclosed_outcome, reclosed_orders) = laid(&mut screen, build(), &[]);
    assert_eq!(reclosed_outcome, Outcome::Laid);
    assert!(
        reclosed_orders.contains(&Order::Release(Release::Texture(id(601)))),
        "closing popup must release hidden Picture texture: {reclosed_orders:?}",
    );
    assert!(
        reclosed_orders.contains(&Order::Release(Release::Texture(id(602)))),
        "closing popup must release hidden Svg mark texture: {reclosed_orders:?}",
    );
}
