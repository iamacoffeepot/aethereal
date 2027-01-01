//! What roots provide the roots bootstrapped after them, found by type (ADR-0029).
//!
//! At compile time, what the roots bootstrapped so far provided is tracked as a type-level list, `()` for nothing and
//! `(T, P)` for a `T` provided after what `P` holds. A root's `Needs` is a tuple of types, each found in that list at
//! a place the compiler infers, as `Ordered` finds a root (ADR-0022), and handed to it as a clone.
//!
//! At runtime, values provided by earlier roots live in a flat [`Provisions`] bag so unit-providing roots allocate
//! nothing and multi-root programs never re-box or copy prior tuple chains.

use aethereal_actor::{Here, There};
use core::any::{Any, type_name};

/// Flat runtime bag of values provided by roots bootstrapped so far.
///
/// Only non-`()` provided values are pushed into the bag, preserving the exact shadowing order of the type-level
/// list (later roots win over earlier roots; earlier elements of a tuple win over later elements of the same tuple).
#[derive(Default)]
pub struct Provisions {
    entries: Vec<Box<dyn Any>>,
}

impl Provisions {
    /// Records `value` as provided by the root that just finished bootstrapping.
    pub fn push<T: 'static>(&mut self, value: T) {
        self.entries.push(Box::new(value));
    }

    /// Clones the most recently provided value of type `T`, proven present at compile time by [`Gathers`].
    #[must_use]
    pub fn get<T: Clone + 'static>(&self) -> T {
        self.entries.iter().rev().find_map(|entry| entry.downcast_ref::<T>()).cloned().unwrap_or_else(|| {
            unreachable!("compile-time `Bootstraps` proves `{}` was provided earlier", type_name::<T>())
        })
    }

    /// Number of non-unit values currently stored in the bag.
    #[cfg(test)]
    #[must_use]
    pub const fn len(&self) -> usize {
        self.entries.len()
    }
}

/// The list of what earlier roots provided holds a `T`, at the place `I`, which the compiler infers.
#[diagnostic::on_unimplemented(
    message = "no root listed before the root that needs `{T}` provides it",
    label = "a root here needs `{T}`",
    note = "list a root whose `Provides` holds `{T}` before the root whose `Needs` does"
)]
pub trait Provided<T, I> {
    /// The `T` it holds.
    fn provided(&self) -> &T;
}

impl<T, P> Provided<T, Here> for (T, P) {
    fn provided(&self) -> &T {
        &self.0
    }
}

impl<T, U, P: Provided<T, I>, I> Provided<T, There<I>> for (U, P) {
    fn provided(&self) -> &T {
        self.1.provided()
    }
}

/// A nested group of [`Gathers`] requirements resolved recursively against earlier roots' provisions.
///
/// Composite roots such as a toolbox gather each child component's `Needs` inside `Nested<(...)>` so nested tuples of
/// arbitrary depth preserve compile-time root-ordering checks.
///
/// A root whose nested needs name a type no earlier root provides does not build:
///
/// ```compile_fail,E0277
/// use aethereal_substrate::{Gathers, Nested};
///
/// #[derive(Clone)]
/// struct Token;
///
/// fn check<P, I>(provided: &P) -> Nested<((), (Token,))>
/// where
///     P: Gathers<Nested<((), (Token,))>, I>,
/// {
///     provided.gather()
/// }
///
/// let _ = check(&());
/// ```
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Nested<T>(pub T);

/// The list of what earlier roots provided holds each type of the tuple `N`, at the places `I`.
pub trait Gathers<N, I> {
    /// A clone of each value `N` names.
    fn gather(&self) -> N;

    /// Clones each value `N` names from the flat runtime `provisions` bag.
    fn gather_from(provisions: &Provisions) -> N;
}

impl<P> Gathers<(), ()> for P {
    fn gather(&self) {}

    fn gather_from(_provisions: &Provisions) {}
}

impl<P> Gathers<Nested<()>, ()> for P {
    fn gather(&self) -> Nested<()> {
        Nested(())
    }

    fn gather_from(_provisions: &Provisions) -> Nested<()> {
        Nested(())
    }
}

/// A tuple a root provides, put before what the roots bootstrapped earlier provided.
pub trait Provision<P> {
    /// The list with this tuple's values before `P`'s.
    type Onto;

    /// The list with these values before `earlier`.
    fn onto(self, earlier: P) -> Self::Onto;

    /// Stores each non-unit value in this tuple into `provisions` (no-op for `()`).
    fn store_into(self, provisions: &mut Provisions);
}

impl<P> Provision<P> for () {
    type Onto = P;

    fn onto(self, earlier: P) -> P {
        earlier
    }

    fn store_into(self, _provisions: &mut Provisions) {}
}

/// The list `$rest` with the types `$name` before it, in order.
macro_rules! listed {
    ($rest:ty;) => { $rest };
    ($rest:ty; $head:ident $($tail:ident)*) => { ($head, listed!($rest; $($tail)*)) };
}

/// The list `$rest` with the values bound as `$name` before it, in order.
macro_rules! listing {
    ($rest:expr;) => { $rest };
    ($rest:expr; $head:ident $($tail:ident)*) => { ($head, listing!($rest; $($tail)*)) };
}

/// Pushes values into `$bag` in reverse order so the leftmost tuple element sits last and shadows later elements,
/// matching the type-level list `(A, (B, P))`.
macro_rules! push_rev {
    ($bag:expr;) => {};
    ($bag:expr; $head:ident $($tail:ident)*) => {
        push_rev!($bag; $($tail)*);
        $bag.push($head);
    };
}

macro_rules! tuples {
    ($( [$($name:ident $index:ident)+] )*) => {$(
        impl<P, $($name: Clone + 'static, $index),+> Gathers<($($name,)+), ($($index,)+)> for P
        where
            $(P: Provided<$name, $index>,)+
        {
            fn gather(&self) -> ($($name,)+) {
                ($(Provided::<$name, $index>::provided(self).clone(),)+)
            }

            fn gather_from(provisions: &Provisions) -> ($($name,)+) {
                ($(provisions.get::<$name>(),)+)
            }
        }

        impl<P, $($name, $index),+> Gathers<Nested<($($name,)+)>, ($($index,)+)> for P
        where
            $(P: Gathers<$name, $index>,)+
        {
            fn gather(&self) -> Nested<($($name,)+)> {
                Nested(($(<P as Gathers<$name, $index>>::gather(self),)+))
            }

            fn gather_from(provisions: &Provisions) -> Nested<($($name,)+)> {
                Nested(($(<P as Gathers<$name, $index>>::gather_from(provisions),)+))
            }
        }

        impl<P, $($name: 'static),+> Provision<P> for ($($name,)+) {
            type Onto = listed!(P; $($name)+);

            #[allow(non_snake_case, reason = "each value is bound under its type's name, which the list is built from")]
            fn onto(self, earlier: P) -> Self::Onto {
                let ($($name,)+) = self;
                listing!(earlier; $($name)+)
            }

            #[allow(non_snake_case, reason = "each value is bound under its type's name, which the list is built from")]
            fn store_into(self, provisions: &mut Provisions) {
                let ($($name,)+) = self;
                push_rev!(provisions; $($name)+);
            }
        }
    )*};
}

tuples! {
    [A IA]
    [A IA B IB]
    [A IA B IB C IC]
    [A IA B IB C IC D ID]
    [A IA B IB C IC D ID E IE]
    [A IA B IB C IC D ID E IE F IF]
    [A IA B IB C IC D ID E IE F IF G IG]
    [A IA B IB C IC D ID E IE F IF G IG H IH]
}
