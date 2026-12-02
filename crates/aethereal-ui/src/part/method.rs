//! The call of a part's method an event names (ADR-0056: Parts): as a screen's is (`Method`), with the arguments the
//! view copied and, when the method takes one, what the widget handed, but with no turn, since a part sends no mail;
//! and what it returns read as what the part hands up to its holder.
//!
//! ```text
//! Raised::Event(Bump)                 ──> bump()                  -> (), Out, or Option<Out>
//! Raised::Text(Rename(tag), text)     ──> rename(tag, text: String)
//! ```
//!
//! A method of a part that hands up an output, `-> Out`, may return nothing, `()`, which hands up nothing; the output,
//! `Out`; or either, `Option<Out>`: [`PartResult`] reads each. A part that hands up nothing returns nothing.

use crate::input::Raised;
use crate::view::Handed;
use core::marker::PhantomData;

/// What a part's method or closure returns, read as what the part hands up to its holder, `Output`: nothing, `()`;
/// the output itself; or either, `Option<Output>`. `Marker` tells the three apart, which the compiler infers.
pub trait PartResult<Output, Marker> {
    /// What the part hands up.
    fn into_output(self) -> Option<Output>;
}

/// A part's method that returns nothing, so hands up nothing.
#[doc(hidden)]
pub struct Nothing;

/// A part's method that returns its output.
#[doc(hidden)]
pub struct Given;

/// A part's method that returns its output or nothing.
#[doc(hidden)]
pub struct Maybe;

impl<O> PartResult<O, Nothing> for () {
    fn into_output(self) -> Option<O> {
        None
    }
}

impl<O> PartResult<O, Given> for O {
    fn into_output(self) -> Option<O> {
        Some(self)
    }
}

impl<O> PartResult<O, Maybe> for Option<O> {
    fn into_output(self) -> Self {
        self
    }
}

/// Marker of a part's method by its signature, which the compiler infers.
#[doc(hidden)]
pub struct Signature<M>(PhantomData<M>);

/// Runs `action`, an inline closure of a part's markup that takes no hand, `click => || self.count = 0`, whatever its
/// widget handed, the hand dropped: what it returns. A drop's payload, which no part's markup takes, runs nothing.
pub fn part_plain<E, R>(raised: &Raised<E>, action: impl FnOnce() -> R) -> Option<R> {
    match raised {
        Raised::Dropped(..) => None,
        _ => Some(action()),
    }
}

/// Runs `action`, an inline closure of a part's markup that takes what its widget hands, `change => |v| self.name =
/// v`, with that hand, by the type of the closure's parameter: what it returns. An event raised with another hand runs
/// nothing.
pub fn part_handed<E, T: Handed, R>(raised: Raised<E>, action: impl FnOnce(T) -> R) -> Option<R> {
    T::handed(raised).ok().map(action)
}

/// A part's method an event calls: a function of the part, the arguments `Args` the view copied, and what the widget
/// hands when it takes it. `Marker` is the method's signature, which the compiler infers.
pub trait PartMethod<P, Args, Marker> {
    /// What the method returns, which [`PartResult`] reads as what the part hands up.
    type Returns;

    /// Calls it with `args`, and with what `raised` hands when it takes a hand: what it returns, or nothing when
    /// `raised` hands another value than it takes, or a drop's payload.
    fn call<E>(self, part: &mut P, args: Args, raised: Raised<E>) -> Option<Self::Returns>;
}

/// A method of each count of copied arguments, taking a hand after them or none: one that takes none is called with
/// any hand but a drop's payload, the hand dropped.
macro_rules! methods {
    ($( [$($argument:ident $value:ident)*] )*) => {$(
        impl<P, F, R, $($argument,)*> PartMethod<P, ($($argument,)*), Signature<fn($($argument,)*) -> R>> for F
        where
            F: FnOnce(&mut P, $($argument,)*) -> R,
        {
            type Returns = R;

            fn call<E>(self, part: &mut P, ($($value,)*): ($($argument,)*), raised: Raised<E>) -> Option<R> {
                match raised {
                    Raised::Dropped(..) => None,
                    _ => Some(self(part, $($value,)*)),
                }
            }
        }

        impl<P, F, R, $($argument,)* H: Handed> PartMethod<P, ($($argument,)*), Signature<fn($($argument,)* H) -> R>>
            for F
        where
            F: FnOnce(&mut P, $($argument,)* H) -> R,
        {
            type Returns = R;

            fn call<E>(self, part: &mut P, ($($value,)*): ($($argument,)*), raised: Raised<E>) -> Option<R> {
                H::handed(raised).ok().map(|hand| self(part, $($value,)* hand))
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
