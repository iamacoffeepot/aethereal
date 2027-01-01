//! Named-field layout migration for plain values written under a prior schema (ADR-0054, ADR-0063).

#[cfg(test)]
mod tests;

use crate::{Boundary, Budget, Decode, DecodeError, FieldBytes, NamedFields, NamedSchema, NamedValue, Reader, Schema};
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;

/// A plain value that can be read out of bytes written under another layout of its kind, matching fields and enum
/// variants by name through the stored [`NamedSchema`] (ADR-0054, ADR-0063).
///
/// `#[derive(Migrate)]` writes this for structs and enums:
/// - Matching fields are decoded directly as their current Rust type.
/// - Fields present in the prior layout that this version removed are skipped.
/// - Fields absent from the prior layout fail with [`MigrateError::Missing`] unless marked `#[migrate(default)]` or
///   `#[migrate(default = expr)]`, so no missing value is quietly turned into an unchosen default.
/// - Fields whose own type evolved are marked `#[migrate(nested)]` to recurse through [`Self::migrate_value`].
#[diagnostic::on_unimplemented(
    message = "`{Self}` does not implement `Migrate<{B}>`",
    label = "add `#[derive(Migrate)]` (or write a custom `impl Migrate` for layout migrations)",
    note = "journaled events declare how prior layouts project onto the current type (ADR-0063)"
)]
pub trait Migrate<B: Boundary>: Sized
where
    for<'a> B::ReaderOffers<'a>: Default,
{
    /// Migrates a value of `Self` from `bytes` written under `schema`, charging allocations to `budget`.
    ///
    /// # Errors
    ///
    /// Returns [`MigrateError`] when `bytes` do not conform to `schema`, a required field is absent, a field has an
    /// incompatible layout, or an enum holds a variant name `Self` does not declare.
    fn migrate(schema: &NamedSchema<'_>, bytes: &[u8], budget: &mut Budget) -> Result<Self, MigrateError> {
        let value = NamedValue::of(schema, bytes)?;
        Self::migrate_value(value, budget)
    }

    /// Migrates a value of `Self` from an already-located [`NamedValue`], charging allocations to `budget`.
    ///
    /// # Errors
    ///
    /// Returns [`MigrateError`] when `value` does not match `Self`'s shape, a required field is missing, a field has
    /// an incompatible layout, or decoding fails.
    fn migrate_value(value: NamedValue<'_>, budget: &mut Budget) -> Result<Self, MigrateError>;
}

/// Why a value written under another layout could not migrate into the current type (ADR-0063).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MigrateError {
    /// A required field without `#[migrate(default)]` is absent from the prior layout.
    Missing {
        /// The field's name (or positional index for a tuple field).
        field: &'static str,
    },
    /// A field exists in the prior layout with an incompatible layout.
    Mismatch {
        /// The field's name (or positional index for a tuple field).
        field: &'static str,
    },
    /// An enum value holds a variant name that the current type does not declare.
    UnknownVariant {
        /// The enum's Rust type name.
        of: &'static str,
        /// The variant's selector in the prior schema.
        selector: u32,
    },
    /// The prior bytes or schema could not be decoded within the budget.
    Decode(DecodeError),
}

impl From<DecodeError> for MigrateError {
    fn from(error: DecodeError) -> Self {
        Self::Decode(error)
    }
}

impl fmt::Display for MigrateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing { field } => write!(f, "prior layout is missing required field `{field}`"),
            Self::Mismatch { field } => write!(f, "prior layout holds `{field}` with an incompatible layout"),
            Self::UnknownVariant { of, selector } => {
                write!(f, "prior layout holds unknown variant selector {selector} for `{of}`")
            }
            Self::Decode(error) => write!(f, "prior layout does not decode: {error}"),
        }
    }
}

impl Error for MigrateError {}

/// Reads one field `name` out of `fields` when its layout matches `T`, returning `Ok(None)` if absent.
///
/// # Errors
///
/// Returns [`MigrateError::Mismatch`] when `name` has another layout, or [`MigrateError::Decode`] when `T::decode` fails
/// or leaves trailing bytes.
#[doc(hidden)]
pub fn migrate_field<T, B>(
    fields: &NamedFields<'_>,
    name: &'static str,
    budget: &mut Budget,
) -> Result<Option<T>, MigrateError>
where
    B: Boundary,
    for<'a> B::ReaderOffers<'a>: Default,
    T: Decode<B> + Schema,
{
    match fields.field(name, &T::SHAPE) {
        FieldBytes::Absent => Ok(None),
        FieldBytes::OtherLayout => Err(MigrateError::Mismatch { field: name }),
        FieldBytes::Same(bytes) => {
            let mut reader = Reader::<B>::new(bytes, budget, Default::default());
            let value = T::decode(&mut reader)?;
            if !reader.input().is_empty() {
                return Err(MigrateError::Decode(DecodeError::TrailingBytes { count: reader.input().len() }));
            }
            Ok(Some(value))
        }
    }
}

/// Migrates one nested field `name` out of `fields` through `T::migrate_value`, returning `Ok(None)` if absent.
///
/// # Errors
///
/// Returns [`MigrateError::Mismatch`] when the nested value is not of `T`'s shape, or any error from `T::migrate_value`.
#[doc(hidden)]
pub fn migrate_nested<T, B>(
    fields: &NamedFields<'_>,
    name: &'static str,
    budget: &mut Budget,
) -> Result<Option<T>, MigrateError>
where
    B: Boundary,
    for<'a> B::ReaderOffers<'a>: Default,
    T: Migrate<B>,
{
    let Some(nested) = fields.nested(name)? else {
        return Ok(None);
    };
    match T::migrate_value(nested, budget) {
        Ok(value) => Ok(Some(value)),
        Err(MigrateError::Decode(DecodeError::NotAStruct | DecodeError::NotAnEnum)) => {
            Err(MigrateError::Mismatch { field: name })
        }
        Err(error) => Err(error),
    }
}

impl<B: Boundary, T: Migrate<B>> Migrate<B> for Vec<T>
where
    for<'a> B::ReaderOffers<'a>: Default,
{
    fn migrate_value(value: NamedValue<'_>, budget: &mut Budget) -> Result<Self, MigrateError> {
        let NamedValue::Sequence(elements) = value else {
            return Err(MigrateError::Decode(DecodeError::NotAStruct));
        };
        let mut out = Self::with_capacity(elements.len());
        for item in elements.iter() {
            out.push(T::migrate_value(item?, budget)?);
        }
        Ok(out)
    }
}
