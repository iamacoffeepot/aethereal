//! Typed keys: the value an actor's code holds where a path holds a key's name (ADR-0008).

use crate::path::KeyName;
use alloc::string::ToString;

/// A key that has a name: what tells the actors of an instanced type apart (ADR-0008).
///
/// Each value gives a different name, and a name reads back as the value that
/// wrote it, so a path keeps one spelling.
///
/// ```rust
/// use aethereal_data::{KeyName, TypedKey};
///
/// #[derive(Debug, PartialEq)]
/// enum Side {
///     Left,
///     Right,
/// }
///
/// const LEFT: KeyName = KeyName::new("left");
/// const RIGHT: KeyName = KeyName::new("right");
///
/// impl TypedKey for Side {
///     fn to_name(&self) -> KeyName {
///         match self {
///             Self::Left => LEFT,
///             Self::Right => RIGHT,
///         }
///     }
///
///     fn from_name(name: &KeyName) -> Option<Self> {
///         match name {
///             name if *name == LEFT => Some(Self::Left),
///             name if *name == RIGHT => Some(Self::Right),
///             _ => None,
///         }
///     }
/// }
///
/// assert_eq!(Side::from_name(&Side::Right.to_name()), Some(Side::Right));
/// assert_eq!(Side::from_name(&KeyName::new("middle")), None);
/// ```
pub trait TypedKey: Sized {
    /// The name this key is written as in a path.
    fn to_name(&self) -> KeyName;

    /// The key `name` was written from, or none when `name` is not a key of this type.
    fn from_name(name: &KeyName) -> Option<Self>;
}

/// A `u64` is a key, written in decimal with no sign and no leading zero (ADR-0008).
impl TypedKey for u64 {
    fn to_name(&self) -> KeyName {
        KeyName::from_conforming(&self.to_string())
    }

    fn from_name(name: &KeyName) -> Option<Self> {
        let text = name.as_str();
        let is_number = text.bytes().all(|byte| byte.is_ascii_digit());
        let is_padded = text.len() > 1 && text.starts_with('0');
        let is_canonical = is_number && !is_padded;

        if is_canonical {
            text.parse().ok()
        } else {
            None
        }
    }
}

/// The key an actor's type names: `()` for a singleton, a [`TypedKey`] for an instanced type (ADR-0008).
///
/// It holds for `()` and for every `TypedKey`, and for nothing else: an
/// author implements `TypedKey`, never this.
///
/// ```compile_fail
/// use aethereal_data::{ActorKey, KeyName};
///
/// struct Mine;
///
/// impl ActorKey for Mine {
///     fn name(&self) -> Option<KeyName> {
///         None
///     }
/// }
/// ```
pub trait ActorKey: sealed::Sealed {
    /// Whether an actor of a type keyed by it is the type's one, or one of many each under its own key.
    const KEYED: Keyed;

    /// [`KEYED`](Self::KEYED) as a type, [`Singleton`] or [`Instanced`], for a check the compiler makes: what an
    /// engine's setup reads of the roots it is made with (ADR-0022).
    type Keying;

    /// The key's name, or none for a singleton, which has no key.
    fn name(&self) -> Option<KeyName>;

    /// Reads back the key from an optional name: `None` for a singleton, `Some(name)` for a typed key (ADR-0076).
    fn from_optional_name(name: Option<&KeyName>) -> Option<Self>
    where
        Self: Sized;
}

/// Whether an actor type has one actor, at its name alone, or many, each at its name and a key (ADR-0008).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keyed {
    Singleton,
    Instanced,
}

/// A type whose actors are keyed by `()`: one, at its name alone, as a type says it.
pub struct Singleton;

/// A type whose actors are keyed by a [`TypedKey`]: many, each under its own key, as a type says it.
pub struct Instanced;

impl ActorKey for () {
    const KEYED: Keyed = Keyed::Singleton;
    type Keying = Singleton;

    fn name(&self) -> Option<KeyName> {
        None
    }

    fn from_optional_name(name: Option<&KeyName>) -> Option<Self> {
        name.is_none().then_some(())
    }
}

impl<K: TypedKey> ActorKey for K {
    const KEYED: Keyed = Keyed::Instanced;
    type Keying = Instanced;

    fn name(&self) -> Option<KeyName> {
        Some(self.to_name())
    }

    fn from_optional_name(name: Option<&KeyName>) -> Option<Self> {
        name.and_then(Self::from_name)
    }
}

/// The keys of a path, with the key of one more segment after them: what a typed path takes, its keyed segments'
/// keys from the root, and nothing for a singleton (ADR-0022).
///
/// No keys are `()`, one key is the key alone, and several are a tuple, so a path whose one keyed segment is a `u64`
/// takes `7`, not `(7,)`. A path takes at most eight keys.
pub trait Then<K: ActorKey>: Sized {
    /// The keys with `K`'s after them.
    type Keys;

    /// The keys before, and the last segment's key.
    fn split(keys: Self::Keys) -> (Self, K);
}

/// A singleton's segment adds no key.
impl<A> Then<()> for A {
    type Keys = A;

    fn split(keys: A) -> (A, ()) {
        (keys, ())
    }
}

/// The first key is the key alone.
impl<K: TypedKey> Then<K> for () {
    type Keys = K;

    fn split(key: K) -> ((), K) {
        ((), key)
    }
}

/// A second key makes a pair.
impl<A: TypedKey, K: TypedKey> Then<K> for A {
    type Keys = (A, K);

    fn split((a, key): (A, K)) -> (A, K) {
        (a, key)
    }
}

/// Each later key goes after the tuple of those before it.
macro_rules! then {
    ($( [$($name:ident)*] )*) => {$(
        #[allow(non_snake_case, reason = "each key is bound under its type's name")]
        impl<$($name: TypedKey,)* K: TypedKey> Then<K> for ($($name,)*) {
            type Keys = ($($name,)* K,);

            fn split(($($name,)* key,): Self::Keys) -> (Self, K) {
                (($($name,)*), key)
            }
        }
    )*};
}

then! {
    [A B]
    [A B C]
    [A B C D]
    [A B C D E]
    [A B C D E F]
    [A B C D E F G]
}

mod sealed {
    use super::TypedKey;

    /// Held by `()` and every `TypedKey`, so `ActorKey` holds for nothing else.
    pub trait Sealed {}

    impl Sealed for () {}

    impl<K: TypedKey> Sealed for K {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_key_reads_back_at_its_ends() {
        // Catches a number written with padding or a sign, and a reader that loses the widest value.
        for number in [0, 7, 340, u64::MAX] {
            assert_eq!(u64::from_name(&number.to_name()), Some(number));
        }
        assert_eq!(0u64.to_name(), KeyName::new("0"));
        assert_eq!(u64::MAX.to_name(), KeyName::new("18446744073709551615"));
    }

    #[test]
    fn number_key_has_one_spelling() {
        // Catches a reader that takes a second spelling of a number, or a name that is not one.
        for text in ["007", "00", "7a", "left", "18446744073709551616"] {
            assert_eq!(u64::from_name(&KeyName::from_conforming(text)), None, "the key `{text}`");
        }
    }
}
