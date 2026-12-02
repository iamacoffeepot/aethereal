//! A part of a screen (ADR-0056: Parts): a plain struct with state of its own, its markup written in
//! [`part!`](crate::part!) beside it, that a screen, or another part, holds as a field and places in its own markup.
//! Its events are its own enum, which its holder's event enum wraps in one variant, and its methods take them without a
//! turn, so a part sends no mail: what its holder should hear of it, it hands up as its output.
//!
//! ```text
//! paint.rs: part! { Paint, (palette: Palette), Row { … } }
//!     ──> pub struct PaintProps { pub palette: Palette }          what its holder's markup hands it
//!     ──> pub enum PaintEvent { Pick(…), Action0 }                its own events
//!     ──> impl Part for Paint { fn build(…) -> Node; fn on(&mut self, raised) -> Option<Output> }
//!
//! bar.rs: view! { Bar, ui, Column { self.paint: Paint { palette: self.palette, out => self.painted() } } }
//!     ──> pub enum BarEvent { Paint(<Paint as Part>::Event) }
//!     ──> view: Part::build(&self.paint, PaintProps { … }, segment, &[…path], &self.ui, |event| BarEvent::Paint(event))
//!     ──> on:   BarEvent::Paint(inner) => self.paint.on(raised.with_event(inner)), its output to `painted`
//! ```

mod method;

pub use method::{Given, Maybe, Nothing, PartMethod, PartResult, part_handed, part_plain};

use crate::input::{Event, Raised};
use crate::screen::Screen;
use crate::tree::{Node, Segment};

/// A part of a screen: state of its own, the subtree it builds from it, and the events of that subtree, which its
/// methods take. [`part!`](crate::part!) writes it from markup.
pub trait Part {
    /// What its holder's markup hands it each build, `{Part}Props`, a field for each of its props.
    type Props;

    /// One variant for each event of its markup, as a screen's.
    type Event: Event;

    /// What it hands up to its holder from an event, `()` for a part that hands up nothing.
    type Output;

    /// Builds its subtree at `segment` within the node at `prefix`, from itself as it is and `props`, asking `screen`
    /// which rows a list that windows them shows and keeping a composite marked `memo` there, by the key path it
    /// stands at, so two parts of one type in one screen never share a widget's state. Each event of its subtree is
    /// its own, wrapped by `wrap` into the event type of its holder, `E`, the screen's.
    fn build<E: Event>(
        &self,
        props: Self::Props,
        segment: Segment,
        prefix: &[Segment],
        screen: &Screen,
        wrap: impl Fn(Self::Event) -> E + Copy,
    ) -> Node;

    /// Calls the method or runs the closure `raised` names, with its arguments, then the value its widget handed with
    /// it: what it hands up, if anything. An event raised with another hand than its method takes, which only a tree
    /// built by hand can raise, runs nothing and hands up nothing.
    fn on(&mut self, raised: Raised<Self::Event>) -> Option<Self::Output>;
}
