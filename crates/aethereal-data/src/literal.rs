//! `text!`, `fixed!`, and `bounded!` (ADR-0062): a [`Str`](crate::Str), a [`FixedStr`](crate::FixedStr), or a
//! [`BoundedStr`](crate::BoundedStr) written from a string literal, the sugar over `Str::from_static`,
//! `Str::from_args`, `FixedStr::from_static`, and `BoundedStr::from_static`. None takes a runtime `&str` or `String`:
//! text made at runtime is made a `Str` by a constructor that names how.

/// A [`Str`](crate::Str) of a string literal: borrowed when it formats nothing, else formatted as `format!` would.
///
/// A literal with no braces and no arguments is `Str::from_static`, a `const` call, so it is also a constant's value.
/// One with holes or arguments is `Str::from_args`: written inline, without allocating, up to
/// [`Str::INLINE_MAX`](crate::Str::INLINE_MAX) bytes.
///
/// ```
/// use aethereal_data::{Str, text};
///
/// const EQUIP: Str = text!("Equip");
/// static UNEQUIP: Str = text!("Unequip");
/// assert_eq!(EQUIP, "Equip");
/// assert_eq!(UNEQUIP, "Unequip");
/// assert_eq!(text!("Equip"), "Equip");
///
/// let millis = 16;
/// assert_eq!(text!("{millis}ms"), "16ms");
/// assert_eq!(text!("{}ms", millis + 1), "17ms");
/// assert_eq!(text!("{{braced}}"), "{braced}");
/// ```
///
/// A runtime string is refused, owned or borrowed:
///
/// ```compile_fail
/// use aethereal_data::text;
///
/// let name = String::from("Gold");
/// let _ = text!(name);
/// ```
///
/// ```compile_fail
/// use aethereal_data::text;
///
/// let name: &str = "Gold";
/// let _ = text!(name);
/// ```
///
/// A literal with holes formats, so it is no constant:
///
/// ```compile_fail
/// use aethereal_data::{Str, text};
///
/// const MILLIS: u32 = 16;
/// const TOOK: Str = text!("{MILLIS}ms");
/// ```
#[macro_export]
macro_rules! text {
    ($($input:tt)*) => {
        $crate::__derive::text!($crate; $($input)*)
    };
}

/// A [`FixedStr`](crate::FixedStr) of a string literal, built as a constant: its capacity is the one its place asks
/// for, and a literal longer than that stops the build.
///
/// ```
/// use aethereal_data::{FixedStr, fixed};
///
/// type HeaderName = FixedStr<32>;
///
/// const LENGTH: HeaderName = fixed!("content-length");
/// fn named(name: HeaderName) -> usize {
///     name.len()
/// }
///
/// assert_eq!(LENGTH, "content-length");
/// assert_eq!(named(fixed!("content-type")), 12);
/// ```
///
/// A literal longer than the capacity is refused:
///
/// ```compile_fail
/// use aethereal_data::{FixedStr, fixed};
///
/// let _: FixedStr<4> = fixed!("hello");
/// ```
///
/// And so is a runtime string:
///
/// ```compile_fail
/// use aethereal_data::{FixedStr, fixed};
///
/// let s = "hi";
/// let _: FixedStr<4> = fixed!(s);
/// ```
#[macro_export]
macro_rules! fixed {
    ($($input:tt)*) => {
        $crate::__derive::fixed!($crate; $($input)*)
    };
}

/// A [`BoundedStr`](crate::BoundedStr) of a string literal, built as a constant: its bound is the one its place asks
/// for, and a literal longer than that stops the build. Nothing is allocated: the literal is borrowed.
///
/// ```
/// use aethereal_data::{BoundedStr, bounded};
///
/// type HeaderName = BoundedStr<64>;
///
/// const LENGTH: HeaderName = bounded!("content-length");
/// fn named(name: HeaderName) -> usize {
///     name.len()
/// }
///
/// assert_eq!(LENGTH, "content-length");
/// assert_eq!(named(bounded!("content-type")), 12);
/// ```
///
/// A literal longer than the bound is refused:
///
/// ```compile_fail
/// use aethereal_data::{BoundedStr, bounded};
///
/// let _: BoundedStr<4> = bounded!("hello");
/// ```
///
/// And so is a runtime string:
///
/// ```compile_fail
/// use aethereal_data::{BoundedStr, bounded};
///
/// let s = "hi";
/// let _: BoundedStr<4> = bounded!(s);
/// ```
#[macro_export]
macro_rules! bounded {
    ($text:literal) => {
        const { $crate::BoundedStr::from_static($text) }
    };
}
