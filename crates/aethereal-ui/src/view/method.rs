//! The call of a screen's method an event names (ADR-0056: Events call the screen's methods): optionally with the turn,
//! the arguments the view copied, and, when the method takes one, what the widget handed with the event. Handlers that
//! do not send mail may omit `&mut Turn<'_, Self>` and return `()` directly.
//!
//! ```text
//! Raised::Event(Select(item))         ──> select(turn, item)               or select(item)
//! Raised::Text(Rename(item), text)    ──> rename(turn, item, text: String) or rename(item, text: String)
//! Raised::Flag(Show(item), on)        ──> show(turn, item, on: bool)       or show(item, on: bool)
//! Raised::Number(Volume, value)       ──> volume(turn, value: f32)         or volume(value: f32)
//! Raised::Index(Open, tab)            ──> open(turn, tab: u32)             or open(tab: u32)
//! ```
//!
//! A screen's markup names a widget's event and the method it calls, but not what the widget hands, which only the
//! widget's type knows. The method's signature says it: rustc picks the call by the parameters the method has, as a
//! drop's [`DropMethod`](crate::DropMethod) is read, so a method that takes a hand gets it, by its type, and a method
//! that takes none is called whatever its widget handed, the hand dropped: a submit that only acts needs no parameter for
//! the text it is raised with. An event raised with another hand than its method takes, which only a tree built by hand
//! can raise, is logged as [`unmatched`](super::unmatched), as is a drop's payload, which a drop's own method reads.
//!
//! An inline closure in markup, `click => || self.wide = !self.wide` or `change => |v| self.body = v`, runs through
//! [`plain`], or [`handed`] when it takes a parameter, which is the hand by its type, checked as a method's last
//! parameter is; at a drag's end through [`ended`].

use super::{Controls, unmatched};
use crate::input::{Event, Raised};
use aethereal_actor::{Fault, Turn};
use aethereal_data::{Kind, Plain};
use aethereal_math::{Vec2, Vec3};
use aethereal_render::text::Colour;
use core::marker::PhantomData;

/// What an event handler returns: either `()` (infallible) or `Result<(), Fault>`.
pub trait EventResult {
    /// Turns the handler's return value into the `Result` `View::on` answers.
    ///
    /// # Errors
    ///
    /// The handler's fault, when fallible.
    fn into_result(self) -> Result<(), Fault>;
}

impl EventResult for () {
    fn into_result(self) -> Result<(), Fault> {
        Ok(())
    }
}

impl EventResult for Result<(), Fault> {
    fn into_result(self) -> Result<(), Fault> {
        self
    }
}

/// Marker distinguishing a handler taking `&mut Turn<'_, A>` from one omitting it.
#[doc(hidden)]
pub struct WithTurn<M>(PhantomData<M>);

/// Marker distinguishing an infallible/pure handler omitting `&mut Turn<'_, A>`.
#[doc(hidden)]
pub struct WithoutTurn<M>(PhantomData<M>);

/// Argument type at `INDEX` (after `&mut self` and optional `&mut Turn`) of an event handler method on `Self`,
/// keyed by the 128-bit FNV-1a hash of the method name. Implemented by `#[events]` so any `view!`, `subview!`, or
/// `part!` in any module resolves copied argument types without importing a generated trait.
#[doc(hidden)]
#[diagnostic::on_unimplemented(
    message = "event handler argument type is not declared on `{Self}`",
    label = "add `#[aethereal_ui::events]` to the `impl {Self}` block containing this method"
)]
pub trait EventArg<const METHOD: u128, const INDEX: usize> {
    type Type;
}

/// Static assertion helper emitted by `widget!` for parameterized `raises name(Type);` declarations.
#[doc(hidden)]
pub const fn assert_handed<T: Handed>() {}

/// What a widget hands with its event, read from and written into what it raises.
pub trait Handed: Sized {
    /// The value `raised` hands, or `raised` as it was when it hands none of this type.
    ///
    /// # Errors
    ///
    /// `raised`, when it hands something else or nothing.
    fn handed<E>(raised: Raised<E>) -> Result<Self, Raised<E>>;

    /// Packages `self` as the hand carried with `event`.
    fn raise<E>(self, event: E) -> Raised<E>;
}

/// A text input's text.
impl Handed for String {
    fn handed<E>(raised: Raised<E>) -> Result<Self, Raised<E>> {
        match raised {
            Raised::Text(_, text) => Ok(text),
            other => Err(other),
        }
    }

    fn raise<E>(self, event: E) -> Raised<E> {
        Raised::Text(event, self)
    }
}

/// A toggle's flag.
impl Handed for bool {
    fn handed<E>(raised: Raised<E>) -> Result<Self, Raised<E>> {
        match raised {
            Raised::Flag(_, on) => Ok(on),
            other => Err(other),
        }
    }

    fn raise<E>(self, event: E) -> Raised<E> {
        Raised::Flag(event, self)
    }
}

/// A slider's value.
impl Handed for f32 {
    fn handed<E>(raised: Raised<E>) -> Result<Self, Raised<E>> {
        match raised {
            Raised::Number(_, value) => Ok(value),
            other => Err(other),
        }
    }

    fn raise<E>(self, event: E) -> Raised<E> {
        Raised::Number(event, self)
    }
}

/// Tabs' choice, counted from zero.
impl Handed for u32 {
    fn handed<E>(raised: Raised<E>) -> Result<Self, Raised<E>> {
        match raised {
            Raised::Index(_, index) => Ok(index),
            other => Err(other),
        }
    }

    fn raise<E>(self, event: E) -> Raised<E> {
        Raised::Index(event, self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.ui.handed_vec2")]
struct HandedVec2(Vec2);

#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.ui.handed_vec3")]
struct HandedVec3(Vec3);

/// A 2D vector handed by a studio control such as `Vec2Field`.
impl Handed for Vec2 {
    fn handed<E>(raised: Raised<E>) -> Result<Self, Raised<E>> {
        EventData::<HandedVec2>::handed(raised).map(|data| data.0.0)
    }

    fn raise<E>(self, event: E) -> Raised<E> {
        EventData(HandedVec2(self)).raise(event)
    }
}

/// A 3D vector handed by a studio control such as `Vec3Field`.
impl Handed for Vec3 {
    fn handed<E>(raised: Raised<E>) -> Result<Self, Raised<E>> {
        EventData::<HandedVec3>::handed(raised).map(|data| data.0.0)
    }

    fn raise<E>(self, event: E) -> Raised<E> {
        EventData(HandedVec3(self)).raise(event)
    }
}

/// Typed `Kind + Plain` event payload handed by a custom primitive widget via [`Raised::Data`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventData<T>(pub T);

impl<T: Kind + Plain> Handed for EventData<T> {
    fn handed<E>(raised: Raised<E>) -> Result<Self, Raised<E>> {
        match raised {
            Raised::Data(event, payload) => {
                payload.read::<T>().map_or_else(|| Err(Raised::Data(event, payload)), |value| Ok(Self(value)))
            }
            other => Err(other),
        }
    }

    fn raise<E>(self, event: E) -> Raised<E> {
        Raised::data(event, &self.0)
    }
}

/// Wire envelope for a 64-bit identifier handed via [`Raised::Data`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.handed_u64")]
struct HandedU64(u64);

/// A 64-bit identifier handed by a widget (such as a toast notification or item key).
impl Handed for u64 {
    fn handed<E>(raised: Raised<E>) -> Result<Self, Raised<E>> {
        EventData::<HandedU64>::handed(raised).map(|EventData(HandedU64(value))| value)
    }

    fn raise<E>(self, event: E) -> Raised<E> {
        Raised::data(event, &HandedU64(self))
    }
}

/// A linear-light colour handed by a colour picker widget.
impl Handed for Colour {
    fn handed<E>(raised: Raised<E>) -> Result<Self, Raised<E>> {
        EventData::<Self>::handed(raised).map(|EventData(colour)| colour)
    }

    fn raise<E>(self, event: E) -> Raised<E> {
        Raised::data(event, &self)
    }
}

/// Runs `action`, an inline closure of a screen's markup that takes no hand, `click => || self.wide = !self.wide`: what a
/// generated [`super::View::on`] calls for it, whatever its widget handed, the hand dropped. A drop's payload, which only a
/// drop's own method reads, is logged as [`unmatched`](super::unmatched).
///
/// # Errors
///
/// The closure's fault, when it returns a `Result`.
pub fn plain<A: Controls, E: Event, R: EventResult>(
    turn: &mut Turn<'_, A>,
    raised: &Raised<E>,
    action: impl FnOnce() -> R,
) -> Result<(), Fault> {
    match raised {
        Raised::Dropped(..) => unmatched(turn, raised),
        _ => action().into_result(),
    }
}

/// Runs `action`, an inline closure of a screen's markup that takes what its widget hands, `change => |v| self.body = v`,
/// with that hand: a text, a flag, a number, or a choice, by the type of the closure's parameter, which rustc infers
/// from its body as it does a method's. An event raised with another hand, which only a tree built by hand can raise,
/// is logged as [`unmatched`](super::unmatched), and the closure not run.
///
/// # Errors
///
/// The closure's fault, when it returns a `Result`.
pub fn handed<A: Controls, E: Event, T: Handed, R: EventResult>(
    turn: &mut Turn<'_, A>,
    raised: Raised<E>,
    action: impl FnOnce(T) -> R,
) -> Result<(), Fault> {
    match T::handed(raised) {
        Ok(hand) => action(hand).into_result(),
        Err(other) => unmatched(turn, &other),
    }
}

/// Runs `action`, an inline closure of a screen's markup at a drag's end, `drop_outside => || self.dragging = false`,
/// for the payload it was raised with, which the closure does not read. Any other event is logged as
/// [`unmatched`](super::unmatched), as a drag's end's method meets it.
///
/// # Errors
///
/// The closure's fault, when it returns a `Result`.
pub fn ended<A: Controls, E: Event, R: EventResult>(
    turn: &mut Turn<'_, A>,
    raised: &Raised<E>,
    action: impl FnOnce() -> R,
) -> Result<(), Fault> {
    match raised {
        Raised::Dropped(..) => action().into_result(),
        _ => unmatched(turn, raised),
    }
}

/// Runs `action`, an inline closure of a screen's markup a part it places hands its output to, `out => |tag| self.tag =
/// tag`, with that output, when the part hands one up: what a generated [`super::View::on`] calls for it.
///
/// # Errors
///
/// The closure's fault, when it returns a `Result`.
pub fn output<O, R: EventResult>(out: Option<O>, action: impl FnOnce(O) -> R) -> Result<(), Fault> {
    out.map_or(Ok(()), |out| action(out).into_result())
}

/// A screen's method an event calls: a function of the screen, optionally its turn, the arguments `Args` the view copied,
/// and what the widget hands when it takes it. `Marker` is the method's signature, which the compiler infers.
pub trait Method<A: Controls, E: Event, Args, Marker> {
    /// Calls it with `args`, and with what `raised` hands when it takes a hand.
    ///
    /// # Errors
    ///
    /// The method's fault.
    fn call(self, screen: &mut A, turn: &mut Turn<'_, A>, args: Args, raised: Raised<E>) -> Result<(), Fault>;
}

/// A method of each count of copied arguments, taking a turn or not, and taking a hand after them or none: one that takes
/// none is called with any hand but a drop's payload, the hand dropped.
macro_rules! methods {
    ($( [$($argument:ident $value:ident)*] )*) => {$(
        impl<A: Controls, E: Event, F, R: EventResult, $($argument,)*> Method<A, E, ($($argument,)*), WithTurn<fn($($argument,)*) -> R>> for F
        where
            F: FnOnce(&mut A, &mut Turn<'_, A>, $($argument,)*) -> R,
        {
            fn call(
                self,
                screen: &mut A,
                turn: &mut Turn<'_, A>,
                ($($value,)*): ($($argument,)*),
                raised: Raised<E>,
            ) -> Result<(), Fault> {
                match raised {
                    Raised::Dropped(..) => unmatched(turn, &raised),
                    _ => self(screen, turn, $($value,)*).into_result(),
                }
            }
        }

        impl<A: Controls, E: Event, F, R: EventResult, $($argument,)* H: Handed> Method<A, E, ($($argument,)*), WithTurn<fn($($argument,)* H) -> R>> for F
        where
            F: FnOnce(&mut A, &mut Turn<'_, A>, $($argument,)* H) -> R,
        {
            fn call(
                self,
                screen: &mut A,
                turn: &mut Turn<'_, A>,
                ($($value,)*): ($($argument,)*),
                raised: Raised<E>,
            ) -> Result<(), Fault> {
                match H::handed(raised) {
                    Ok(hand) => self(screen, turn, $($value,)* hand).into_result(),
                    Err(other) => unmatched(turn, &other),
                }
            }
        }

        impl<A: Controls, E: Event, F, R: EventResult, $($argument,)*> Method<A, E, ($($argument,)*), WithoutTurn<fn($($argument,)*) -> R>> for F
        where
            F: FnOnce(&mut A, $($argument,)*) -> R,
        {
            fn call(
                self,
                screen: &mut A,
                turn: &mut Turn<'_, A>,
                ($($value,)*): ($($argument,)*),
                raised: Raised<E>,
            ) -> Result<(), Fault> {
                match raised {
                    Raised::Dropped(..) => unmatched(turn, &raised),
                    _ => self(screen, $($value,)*).into_result(),
                }
            }
        }

        impl<A: Controls, E: Event, F, R: EventResult, $($argument,)* H: Handed> Method<A, E, ($($argument,)*), WithoutTurn<fn($($argument,)* H) -> R>> for F
        where
            F: FnOnce(&mut A, $($argument,)* H) -> R,
        {
            fn call(
                self,
                screen: &mut A,
                turn: &mut Turn<'_, A>,
                ($($value,)*): ($($argument,)*),
                raised: Raised<E>,
            ) -> Result<(), Fault> {
                match H::handed(raised) {
                    Ok(hand) => self(screen, $($value,)* hand).into_result(),
                    Err(other) => unmatched(turn, &other),
                }
            }
        }
    )*};
}

methods! {
    []
    [A0 a0]
    [A0 a0 A1 a1]
    [A0 a0 A1 a1 A2 a2]
    [A0 a0 A1 a1 A2 a2 A3 a3]
    [A0 a0 A1 a1 A2 a2 A3 a3 A4 a4]
    [A0 a0 A1 a1 A2 a2 A3 a3 A4 a4 A5 a5]
}
