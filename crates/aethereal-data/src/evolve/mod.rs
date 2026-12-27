//! Named-field layout evolution for plain values written under a prior schema (ADR-0054, ADR-0063).

#[cfg(test)]
mod tests;

use crate::{Boundary, Budget, Decode, DecodeError, FieldBytes, NamedFields, NamedSchema, NamedValue, Reader, Schema};
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;

/// A plain value that can be read out of bytes written under another layout of its kind, matching fields and enum
/// variants by name through the stored [`NamedSchema`] (ADR-0054, ADR-0063).
///
/// `#[derive(Evolve)]` writes this for structs and enums:
/// - Matching fields are decoded directly as their current Rust type.
/// - Fields present in the prior layout that this version removed are skipped.
/// - Fields absent from the prior layout fail with [`EvolveError::Missing`] unless marked `#[evolve(default)]` or
///   `#[evolve(default = expr)]`, so no missing value is quietly turned into an unchosen default.
/// - Fields whose own type evolved are marked `#[evolve(nested)]` to recurse through [`Self::evolve_value`].
#[diagnostic::on_unimplemented(
    message = "`{Self}` does not implement `Evolve<{B}>`",
    label = "add `#[derive(Evolve)]` (or write a custom `impl Evolve` for layout migrations)",
    note = "journaled events declare how prior layouts project onto the current type (ADR-0063)"
)]
pub trait Evolve<B: Boundary>: Sized
where
    for<'a> B::ReaderOffers<'a>: Default,
{
    /// Evolves a value of `Self` from `bytes` written under `schema`, charging allocations to `budget`.
    ///
    /// # Errors
    ///
    /// Returns [`EvolveError`] when `bytes` do not conform to `schema`, a required field is absent, a field has an
    /// incompatible layout, or an enum holds a variant name `Self` does not declare.
    fn evolve(schema: &NamedSchema<'_>, bytes: &[u8], budget: &mut Budget) -> Result<Self, EvolveError> {
        let value = NamedValue::of(schema, bytes)?;
        Self::evolve_value(value, budget)
    }

    /// Evolves a value of `Self` from an already-located [`NamedValue`], charging allocations to `budget`.
    ///
    /// # Errors
    ///
    /// Returns [`EvolveError`] when `value` does not match `Self`'s shape, a required field is missing, a field has
    /// an incompatible layout, or decoding fails.
    fn evolve_value(value: NamedValue<'_>, budget: &mut Budget) -> Result<Self, EvolveError>;
}

/// Why a value written under another layout could not evolve into the current type (ADR-0063).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvolveError {
    /// A required field without `#[evolve(default)]` is absent from the prior layout.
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

impl From<DecodeError> for EvolveError {
    fn from(error: DecodeError) -> Self {
        Self::Decode(error)
    }
}

impl fmt::Display for EvolveError {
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

impl Error for EvolveError {}

/// Reads one field `name` out of `fields` when its layout matches `T`, returning `Ok(None)` if absent.
///
/// # Errors
///
/// Returns [`EvolveError::Mismatch`] when `name` has another layout, or [`EvolveError::Decode`] when `T::decode` fails
/// or leaves trailing bytes.
#[doc(hidden)]
pub fn evolve_field<T, B>(
    fields: &NamedFields<'_>,
    name: &'static str,
    budget: &mut Budget,
) -> Result<Option<T>, EvolveError>
where
    B: Boundary,
    for<'a> B::ReaderOffers<'a>: Default,
    T: Decode<B> + Schema,
{
    match fields.field(name, &T::SHAPE) {
        FieldBytes::Absent => Ok(None),
        FieldBytes::OtherLayout => Err(EvolveError::Mismatch { field: name }),
        FieldBytes::Same(bytes) => {
            let mut reader = Reader::<B>::new(bytes, budget, Default::default());
            let value = T::decode(&mut reader)?;
            if !reader.input().is_empty() {
                return Err(EvolveError::Decode(DecodeError::TrailingBytes { count: reader.input().len() }));
            }
            Ok(Some(value))
        }
    }
}

/// Evolves one nested field `name` out of `fields` through `T::evolve_value`, returning `Ok(None)` if absent.
///
/// # Errors
///
/// Returns [`EvolveError::Mismatch`] when the nested value is not of `T`'s shape, or any error from `T::evolve_value`.
#[doc(hidden)]
pub fn evolve_nested<T, B>(
    fields: &NamedFields<'_>,
    name: &'static str,
    budget: &mut Budget,
) -> Result<Option<T>, EvolveError>
where
    B: Boundary,
    for<'a> B::ReaderOffers<'a>: Default,
    T: Evolve<B>,
{
    let Some(nested) = fields.nested(name)? else {
        return Ok(None);
    };
    match T::evolve_value(nested, budget) {
        Ok(value) => Ok(Some(value)),
        Err(EvolveError::Decode(DecodeError::NotAStruct | DecodeError::NotAnEnum)) => {
            Err(EvolveError::Mismatch { field: name })
        }
        Err(error) => Err(error),
    }
}

impl<B: Boundary, T: Evolve<B>> Evolve<B> for Vec<T>
where
    for<'a> B::ReaderOffers<'a>: Default,
{
    fn evolve_value(value: NamedValue<'_>, budget: &mut Budget) -> Result<Self, EvolveError> {
        let NamedValue::Sequence(elements) = value else {
            return Err(EvolveError::Decode(DecodeError::NotAStruct));
        };
        let mut out = Self::with_capacity(elements.len());
        for item in elements.iter() {
            out.push(T::evolve_value(item?, budget)?);
        }
        Ok(out)
    }
}
