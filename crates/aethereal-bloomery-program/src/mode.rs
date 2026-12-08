//! A program's mode as a type: what its [`Env`](crate::Env) offers it, checked as it builds (ADR-0064, §2, §4, §7).
//!
//! A program names its mode as [`Pure`] or [`Sampled<Effects>`](Sampled), each written into its bundle's manifest as
//! the [`Mode`] and effect keys it stands for. Only a sampled program's environment calls on effects, and only those
//! effects listed in its `Effects` tuple, so a pure program or a sampled one calling an undeclared effect does not
//! build; a driver refuses undeclared effects all the same, for a module not built from this crate.

use crate::{Effect, Mode};
use aethereal_data::{Kind, KindKey};
use core::fmt;
use core::marker::PhantomData;

/// A place in an [`EffectSet`] tuple, inferred by the compiler where a [`ListsEffect`] bound finds an effect.
pub struct At<const PLACE: usize>;

/// A tuple of [`Effect`]s a [`Sampled`] program declares it may call (ADR-0064, §4, §7).
///
/// Implemented for `()` and tuples of up to 16 effects.
pub trait EffectSet: sealed::EffectSetSealed + 'static {
    /// The request [`KindKey`] of every effect in this set, in declaration order.
    const KEYS: &'static [KindKey];
}

/// This [`EffectSet`] lists effect `E` at `I`, its place in the tuple, which the compiler infers.
#[diagnostic::on_unimplemented(
    message = "`{Self}` does not declare effect `{E}`",
    label = "`{E}` is not listed in this program's `Sampled<Effects>` tuple",
    note = "add `{E}` to the program's `type Mode = Sampled<(...)>;` declaration"
)]
pub trait ListsEffect<E: Effect, I>: EffectSet {}

impl EffectSet for () {
    const KEYS: &'static [KindKey] = &[];
}

macro_rules! effect_tuples {
    ($( [$($name:ident $place:literal)*] )*) => {$(
        impl<$($name: Effect + 'static),*> sealed::EffectSetSealed for ($($name,)*) {}

        impl<$($name: Effect + 'static),*> EffectSet for ($($name,)*) {
            const KEYS: &'static [KindKey] = &[$(<$name::Request as Kind>::KEY),*];
        }

        effect_tuples!(@lists [$($name)*] $($name $place)*);
    )*};
    (@lists $all:tt $($name:ident $place:literal)*) => {$(
        effect_tuples!(@list $all $name $place);
    )*};
    (@list [$($all:ident)*] $name:ident $place:literal) => {
        impl<$($all: Effect + 'static),*> ListsEffect<$name, At<$place>> for ($($all,)*) {}
    };
}

effect_tuples! {
    [E0 0]
    [E0 0 E1 1]
    [E0 0 E1 1 E2 2]
    [E0 0 E1 1 E2 2 E3 3]
    [E0 0 E1 1 E2 2 E3 3 E4 4]
    [E0 0 E1 1 E2 2 E3 3 E4 4 E5 5]
    [E0 0 E1 1 E2 2 E3 3 E4 4 E5 5 E6 6]
    [E0 0 E1 1 E2 2 E3 3 E4 4 E5 5 E6 6 E7 7]
    [E0 0 E1 1 E2 2 E3 3 E4 4 E5 5 E6 6 E7 7 E8 8]
    [E0 0 E1 1 E2 2 E3 3 E4 4 E5 5 E6 6 E7 7 E8 8 E9 9]
    [E0 0 E1 1 E2 2 E3 3 E4 4 E5 5 E6 6 E7 7 E8 8 E9 9 E10 10]
    [E0 0 E1 1 E2 2 E3 3 E4 4 E5 5 E6 6 E7 7 E8 8 E9 9 E10 10 E11 11]
    [E0 0 E1 1 E2 2 E3 3 E4 4 E5 5 E6 6 E7 7 E8 8 E9 9 E10 10 E11 11 E12 12]
    [E0 0 E1 1 E2 2 E3 3 E4 4 E5 5 E6 6 E7 7 E8 8 E9 9 E10 10 E11 11 E12 12 E13 13]
    [E0 0 E1 1 E2 2 E3 3 E4 4 E5 5 E6 6 E7 7 E8 8 E9 9 E10 10 E11 11 E12 12 E13 13 E14 14]
    [E0 0 E1 1 E2 2 E3 3 E4 4 E5 5 E6 6 E7 7 E8 8 E9 9 E10 10 E11 11 E12 12 E13 13 E14 14 E15 15]
}

/// The mode of a program that is deterministic over its program, its input, and the immutable artifacts it reads: its
/// environment reads and stages, and nothing else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Pure;

/// The mode of a program that calls on effects its host mediates, the clock among them: it runs each time it is asked.
///
/// `E` lists the [`Effect`]s the program is allowed to call as a plain Rust tuple — for example,
/// `Sampled<(ClockNow, ClockUntil)>`. An effectless sampled program writes `Sampled` (defaulting to `Sampled<()>`).
pub struct Sampled<E: EffectSet = ()>(PhantomData<fn() -> E>);

impl<E: EffectSet> fmt::Debug for Sampled<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Sampled")
    }
}

impl<E: EffectSet> Clone for Sampled<E> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<E: EffectSet> Copy for Sampled<E> {}

impl<E: EffectSet> PartialEq for Sampled<E> {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl<E: EffectSet> Eq for Sampled<E> {}

impl<E: EffectSet> Default for Sampled<E> {
    fn default() -> Self {
        Self(PhantomData)
    }
}

/// A program's mode as a type, [`Pure`] or [`Sampled<E>`](Sampled), and the [`Mode`] and effect keys its manifest
/// declares. Sealed: there are only these two.
pub trait ProgramMode: sealed::Sealed + 'static {
    /// The mode its manifest declares.
    const MODE: Mode;

    /// The request [`KindKey`]s of the effects a program in this mode declares it may call.
    const EFFECTS: &'static [KindKey];
}

impl ProgramMode for Pure {
    const MODE: Mode = Mode::Pure;
    const EFFECTS: &'static [KindKey] = &[];
}

impl<E: EffectSet> ProgramMode for Sampled<E> {
    const MODE: Mode = Mode::Sampled;
    const EFFECTS: &'static [KindKey] = E::KEYS;
}

mod sealed {
    /// What only this crate's modes are.
    pub trait Sealed {}

    /// What only this crate's effect tuples are.
    pub trait EffectSetSealed {}

    impl EffectSetSealed for () {}
    impl Sealed for super::Pure {}
    impl<E: super::EffectSet> Sealed for super::Sampled<E> {}
}
