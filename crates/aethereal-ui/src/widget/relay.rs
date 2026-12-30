//! Event-rewriting [`Built`] adapter used by `widget!` composites with parameterized `raises` events.
//!
//! Wraps a child widget's [`Built`] object so every method delegates identically (layout, measurement, drawing, focus,
//! state kind, and pointer cursor are unchanged) while any [`CarryTag`] event raised during input is rewritten into
//! the enclosing composite's typed [`Raised`] event.

use super::{Arrange, Built, Draws, Keeps, Laid, Lines, Offer, Reads, Selects, Stand, Tip};
use crate::fonts::Measuring;
use crate::input::{CarryTag, Erased, Hears, Input, Key, Pointing, Raised, Used, is_carry_tag};
use crate::pixels::Pixels;
use crate::style::{Edges, Style};
use crate::svg::SvgSource;
use aethereal_data::KindId;
use aethereal_math::Vec2;
use aethereal_render::draw_list::Pointer;
use aethereal_render::text::Colour;
use core::any::Any;
use core::fmt;
use core::marker::PhantomData;

/// Wraps `inner` with an event-rewriting relay that translates [`CarryTag`] events into outer `Out` events using
/// `events`, `values`, and `map`.
pub fn wrap_built<Out, E, V, F>(inner: Box<dyn Built>, events: E, values: V, map: F) -> Box<dyn Built>
where
    Out: 'static,
    E: fmt::Debug + PartialEq + Clone + Send + 'static,
    V: fmt::Debug + PartialEq + Clone + Send + 'static,
    F: Fn(&E, &V, Raised<CarryTag>) -> Raised<Erased> + Copy + Send + 'static,
{
    Box::new(Relay { inner, events, values, map, output: PhantomData::<fn() -> Out> })
}

/// Transparent [`Built`] wrapper that rewrites [`CarryTag`] events raised by `inner` while forwarding every other
/// operation unchanged.
struct Relay<Out, E, V, F> {
    inner: Box<dyn Built>,
    events: E,
    values: V,
    map: F,
    output: PhantomData<fn() -> Out>,
}

impl<Out, E, V, F> fmt::Debug for Relay<Out, E, V, F>
where
    E: fmt::Debug,
    V: fmt::Debug,
{
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Relay")
            .field("inner", &self.inner)
            .field("events", &self.events)
            .field("values", &self.values)
            .finish_non_exhaustive()
    }
}

impl<Out, E, V, F> Relay<Out, E, V, F>
where
    F: Fn(&E, &V, Raised<CarryTag>) -> Raised<Erased> + Copy + Send + 'static,
{
    fn rewrite(&self, input: &mut Input<'_, '_>, start: usize) {
        let events = &self.events;
        let values = &self.values;
        let map = self.map;
        input.rewrite_raised_from(start, |raised| match raised.typed::<CarryTag>() {
            Ok(tagged) => map(events, values, tagged),
            Err(other) => other,
        });
    }
}

impl<Out, E, V, F> Built for Relay<Out, E, V, F>
where
    Out: 'static,
    E: fmt::Debug + PartialEq + Clone + Send + 'static,
    V: fmt::Debug + PartialEq + Clone + Send + 'static,
    F: Fn(&E, &V, Raised<CarryTag>) -> Raised<Erased> + Copy + Send + 'static,
{
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn carries_tag(&self) -> bool {
        is_carry_tag::<Out>()
    }

    fn is_relay(&self) -> bool {
        true
    }

    fn same(&self, other: &dyn Built) -> bool {
        other.as_any().downcast_ref::<Self>().is_some_and(|other| {
            self.events == other.events && self.values == other.values && self.inner.same(&*other.inner)
        })
    }

    fn same_layout(&self, other: &dyn Built) -> bool {
        other.as_any().downcast_ref::<Self>().is_some_and(|other| self.inner.same_layout(&*other.inner))
    }

    fn arrange(&self) -> Arrange {
        self.inner.arrange()
    }

    fn measure(&self, style: &Style, measuring: &mut Measuring<'_>, offer: Offer) -> Vec2 {
        self.inner.measure(style, measuring, offer)
    }

    fn least(&self, style: &Style, measuring: &mut Measuring<'_>) -> Vec2 {
        self.inner.least(style, measuring)
    }

    fn room(&self, style: &Style, measuring: &mut Measuring<'_>) -> Edges<f32> {
        self.inner.room(style, measuring)
    }

    fn lines(&self) -> &Lines {
        self.inner.lines()
    }

    fn keeps(&self) -> Keeps {
        self.inner.keeps()
    }

    fn stand(&self, state: &[u8]) -> Stand {
        self.inner.stand(state)
    }

    fn stand_at(&self, state: &mut Vec<u8>, stand: Stand) {
        self.inner.stand_at(state, stand);
    }

    fn open(&self, state: &[u8]) -> bool {
        self.inner.open(state)
    }

    fn open_at(&self, state: &mut Vec<u8>, at: Option<Vec2>) {
        self.inner.open_at(state, at);
    }

    fn anchor_at(&self, state: &[u8]) -> Option<Vec2> {
        self.inner.anchor_at(state)
    }

    fn shut(&self, state: &mut Vec<u8>) {
        self.inner.shut(state);
    }

    fn scrim(&self) -> Option<Colour> {
        self.inner.scrim()
    }

    fn anchored(&self) -> bool {
        self.inner.anchored()
    }

    fn tip(&self, state: &[u8]) -> Tip {
        self.inner.tip(state)
    }

    fn tip_to(&self, state: &mut Vec<u8>, tip: Tip) {
        self.inner.tip_to(state, tip);
    }

    fn state_kind(&self) -> KindId {
        self.inner.state_kind()
    }

    fn first_state(&self) -> Vec<u8> {
        self.inner.first_state()
    }

    fn draw(&self, state: &[u8], style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        self.inner.draw(state, style, laid, draws);
    }

    fn pointer(&self, state: &[u8]) -> Pointer {
        self.inner.pointer(state)
    }

    fn focusable(&self) -> bool {
        self.inner.focusable()
    }

    fn tabbable(&self) -> bool {
        self.inner.tabbable()
    }

    fn hears(&self) -> Hears {
        self.inner.hears()
    }

    fn modal_hears(&self) -> Hears {
        self.inner.modal_hears()
    }

    fn presses_within(&self) -> bool {
        self.inner.presses_within()
    }

    fn pressed(&self, state: &[u8]) -> bool {
        self.inner.pressed(state)
    }

    fn draws_hover(&self) -> bool {
        self.inner.draws_hover()
    }

    fn disabled(&self) -> bool {
        self.inner.disabled()
    }

    fn svg_source(&self) -> Option<&SvgSource> {
        self.inner.svg_source()
    }

    fn picture(&self) -> Option<&Pixels> {
        self.inner.picture()
    }

    fn pointed(&self, state: &mut Vec<u8>, pointing: Pointing, input: &mut Input<'_, '_>) {
        let start = input.raised_len();
        self.inner.pointed(state, pointing, input);
        self.rewrite(input, start);
    }

    fn wheel(&self, state: &mut Vec<u8>, delta: Vec2, input: &mut Input<'_, '_>) -> Used {
        let start = input.raised_len();
        let used = self.inner.wheel(state, delta, input);
        self.rewrite(input, start);

        used
    }

    fn dismissed(&self, state: &mut Vec<u8>, input: &mut Input<'_, '_>) {
        let start = input.raised_len();
        self.inner.dismissed(state, input);
        self.rewrite(input, start);
    }

    fn key(&self, state: &mut Vec<u8>, key: &Key, input: &mut Input<'_, '_>) -> Used {
        let start = input.raised_len();
        let used = self.inner.key(state, key, input);
        self.rewrite(input, start);

        used
    }

    fn typed(&self, state: &mut Vec<u8>, text: &str, input: &mut Input<'_, '_>) {
        let start = input.raised_len();
        self.inner.typed(state, text, input);
        self.rewrite(input, start);
    }

    fn composing(&self, state: &mut Vec<u8>, text: &str, caret: u32, input: &mut Input<'_, '_>) {
        let start = input.raised_len();
        self.inner.composing(state, text, caret, input);
        self.rewrite(input, start);
    }

    fn blurred(&self, state: &mut Vec<u8>, input: &mut Input<'_, '_>) {
        let start = input.raised_len();
        self.inner.blurred(state, input);
        self.rewrite(input, start);
    }

    fn reads(&self) -> Reads {
        self.inner.reads()
    }

    fn read(&self) -> String {
        self.inner.read()
    }

    fn boundary(&self, at: Vec2, style: &Style, laid: &Laid, measuring: &mut Measuring<'_>) -> u32 {
        self.inner.boundary(at, style, laid, measuring)
    }

    fn selects(&self) -> Selects {
        self.inner.selects()
    }
}
