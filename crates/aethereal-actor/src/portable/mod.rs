//! A state's portable form: what a version of an actor's code reads, by field name, out of the state another version
//! left (ADR-0054).

#[cfg(all(test, feature = "std"))]
mod tests;

use crate::{Within, Written};
use aethereal_data::{
    Budget, Decode, DecodeError, FieldBytes, Json, NamedFields, NamedSchema, NamedValue, Schema, SchemaNodes,
};
use core::cell::Cell;
use core::error::Error;
use core::fmt;

/// A state, or a struct or an enum inside one, that is read, by field name, into a form of its own out of the value
/// another version of its code left (ADR-0054).
///
/// `#[derive(Portability)]` writes it: a type beside it, named `Portable` and the type's name, with its fields under the
/// same names and in the same positions, and this trait linking the two. Each field of the form is `Ok(Some(value))`
/// when the old value holds it with the same layout, `Ok(None)` when the old value lacks it, so the new code gives it a
/// value or works it out from the others, and `Err(TakeOverError::Mismatch)` when the old value holds it with another
/// layout, which a `take_over` that does not handle it fails the move with through `?`. A field marked `#[portable]` is
/// read the same way in turn, into its own type's form: a field added to it is absent, and the rest of it is carried.
/// The form is handed over in a [`Portable`], beside the old value's fields, which read any field of the old value, one
/// the new type dropped or one whose type changed, as JSON typed by the old schema.
///
/// ```
/// use aethereal_actor::{OldState, Portability, Portable, TakeOverError, Written};
/// use aethereal_data::{Plain, Schema, SchemaNodes};
///
/// #[derive(Plain)]
/// struct OldHud {
///     health: f32,
///     banner: String,
/// }
///
/// #[derive(Plain, Portability)]
/// struct Hud {
///     health: f32,
///     show_cooldowns: bool,
///     title: String,
/// }
///
/// impl Hud {
///     fn take_over(old: Portable<Self>) -> Result<Self, TakeOverError> {
///         let title = old.values.json("banner")?.map(|banner| banner.as_str().to_owned()).unwrap_or_default();
///         let PortableHud { health, show_cooldowns, .. } = old.form;
///
///         Ok(Self { health: health?.unwrap_or(100.0), show_cooldowns: show_cooldowns?.unwrap_or(false), title })
///     }
/// }
///
/// let old = OldHud { health: 40.0, banner: String::from("north") };
/// let written = Written::of(&old)?;
/// let schema = SchemaNodes::of(&OldHud::SHAPE);
/// let hud = Hud::take_over(Hud::read(&OldState::new(&written, &schema, 1024))?)?;
///
/// assert_eq!((hud.health, hud.show_cooldowns, hud.title.as_str()), (40.0, false, "\"north\""));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub trait Portability {
    /// This version's portable form: its fields, each read by its name, which borrow the old value they were read out
    /// of.
    type Form<'old>;

    /// The portable form of the state `old`: each field read by its name, with the schema `old` was written with,
    /// within the one read limit of the whole state.
    ///
    /// # Errors
    ///
    /// [`TakeOverError::Unreadable`] when `old` is not a value of the shape this type is (a struct, or an enum holding a
    /// variant this type has by name) of its schema, its schema nests past the depth a walk follows, or a field does
    /// not read as its type within the read limit.
    fn read<'old>(old: &'old OldState<'_>) -> Result<Portable<'old, Self>, TakeOverError> {
        let value = NamedValue::of(&old.schema, old.written.bytes())?;

        Self::read_value(OldValue { value, state: old, place: Place::Root })
    }

    /// The portable form of `old`, a value found by name inside an old state, or the state itself.
    ///
    /// # Errors
    ///
    /// [`TakeOverError::Mismatch`] naming the field that holds `old` when it is not of this type's shape, through
    /// [`OldValue::fields`], [`OldValue::variant`], and [`OldVariant::unknown`]: only that, as a field inside it with
    /// another layout is one of the form's values. [`TakeOverError::Unreadable`] as [`Self::read`] says.
    fn read_value(old: OldValue<'_>) -> Result<Portable<'_, Self>, TakeOverError>;
}

/// A value of `T` as another version of its code left it, read into `T`'s portable form: the state a `take_over` is
/// handed, inside an impl for a state `Portable<Self>`, or a field marked `#[portable]` (ADR-0054).
///
/// Its form is the generated type, whose fields are `T`'s under the same names and in the same positions, so
/// `take_over` reads them by plain field access or a pattern. Every field of the old value, the form's own or not, is
/// read beside them as JSON by name: for an enum, the fields of the variant the old value holds.
pub struct Portable<'old, T: Portability + ?Sized> {
    /// `T`'s fields, each read by its name.
    pub form: T::Form<'old>,
    /// Every field of the old value, to be read as JSON by name.
    pub values: OldValues<'old>,
}

/// An actor's state as its old code left it: the bytes it was taken out as at [`Within`], with a pin on each blob
/// they refer to, and the schema its kind had in that code, names included, read within one read limit, which every
/// value read out of it is charged to (ADR-0054).
pub struct OldState<'a> {
    written: &'a Written,
    schema: NamedSchema<'a>,
    remaining: Cell<usize>,
}

impl<'a> OldState<'a> {
    /// The state `written` holds, written with `schema`, read allocating at most `read_limit` bytes in all: the
    /// engine's read limit, as every read at [`Within`] is.
    #[must_use]
    pub fn new(written: &'a Written, schema: &'a SchemaNodes, read_limit: usize) -> Self {
        Self { written, schema: NamedSchema::of(schema), remaining: Cell::new(read_limit) }
    }

    /// What `read` reads, charged to what the reads before it left of the read limit, which it leaves to the reads
    /// after it, whether it reads or not.
    fn charged<T>(&self, read: impl FnOnce(&mut Budget) -> Result<T, DecodeError>) -> Result<T, DecodeError> {
        let mut budget = Budget::new(self.remaining.get());
        let read = read(&mut budget);
        self.remaining.set(budget.remaining());

        read
    }
}

/// Where an old value read into a portable form stands.
#[derive(Debug, Clone, Copy)]
enum Place {
    /// It is the old state itself, which a move cannot read as anything else.
    Root,
    /// It is held under this field name, which the form holds as a mismatch when the value is of another shape.
    Field(&'static str),
}

impl Place {
    /// Why a value standing here does not read as the shape asked for: `root` at the root.
    const fn mismatch(self, root: DecodeError) -> TakeOverError {
        match self {
            Self::Root => TakeOverError::Unreadable(root),
            Self::Field(field) => TakeOverError::Mismatch { field },
        }
    }
}

/// A value of an old state to be read into a portable form: the state itself, or a value inside it found by name,
/// read with the old state's pins, within its one read limit (ADR-0054).
pub struct OldValue<'old> {
    value: NamedValue<'old>,
    state: &'old OldState<'old>,
    place: Place,
}

impl<'old> OldValue<'old> {
    /// Its fields, when it is a struct.
    ///
    /// # Errors
    ///
    /// [`TakeOverError::Mismatch`] naming the field that holds it when it is not a struct, and
    /// [`TakeOverError::Unreadable`] when it is the state itself.
    pub fn fields(self) -> Result<OldFields<'old>, TakeOverError> {
        let NamedValue::Struct(found) = self.value else {
            return Err(self.place.mismatch(DecodeError::NotAStruct));
        };

        Ok(OldFields { found, state: self.state })
    }

    /// The variant it holds, when it is an enum.
    ///
    /// # Errors
    ///
    /// [`TakeOverError::Mismatch`] naming the field that holds it when it is not an enum, and
    /// [`TakeOverError::Unreadable`] when it is the state itself.
    pub fn variant(self) -> Result<OldVariant<'old>, TakeOverError> {
        let NamedValue::Variant { name, selector, fields } = self.value else {
            return Err(self.place.mismatch(DecodeError::NotAnEnum));
        };

        let fields = OldFields { found: fields, state: self.state };

        Ok(OldVariant { name, selector, fields, place: self.place })
    }
}

/// The variant an old enum value holds: its name, by which it is matched, and its fields (ADR-0054).
pub struct OldVariant<'old> {
    name: &'old str,
    selector: u32,
    fields: OldFields<'old>,
    place: Place,
}

impl<'old> OldVariant<'old> {
    /// The variant's name in the old code.
    #[must_use]
    pub const fn name(&self) -> &'old str {
        self.name
    }

    /// The variant's fields, each read by its name, or by its position for a tuple variant.
    #[must_use]
    pub fn fields(self) -> OldFields<'old> {
        self.fields
    }

    /// Why the variant does not read: the enum `of` has no variant of its name.
    #[must_use]
    pub const fn unknown(&self, of: &'static str) -> TakeOverError {
        self.place.mismatch(DecodeError::InvalidSelector { name: of, selector: self.selector })
    }
}

/// An old value's fields, each read by its name at [`Within`], all of them within the state's one read limit
/// (ADR-0054).
pub struct OldFields<'old> {
    found: NamedFields<'old>,
    state: &'old OldState<'old>,
}

impl<'old> OldFields<'old> {
    /// The field `name` read as a `T`: `Ok(None)` when the old value has no field of that name, and
    /// `Err(TakeOverError::Mismatch)` when it holds it with another layout than in the protocols its references name.
    ///
    /// It is read with the old state's own pins, so a reference in it is a copy of the pin the old state keeps on its
    /// blob, and a handle in it is its ticket: each comes across as the old state held it. A field no one reads is
    /// never read: its references go with the old state's bytes, and its handles stay with their actor, as a dropped
    /// handle does (ADR-0010, ADR-0014).
    ///
    /// A field whose layout differs only in the protocols its references name, at any depth, is read as a `T`: the
    /// protocol a reference names changes with the code that declares its kinds, and its bytes do not. Nothing about
    /// such a reference is checked here; each reference the new state holds is checked against its target's code when
    /// its group moves (ADR-0054).
    ///
    /// # Errors
    ///
    /// [`TakeOverError::Unreadable`] when its bytes do not read as a `T` within what is left of the read limit.
    pub fn read<T: Decode<Within> + Schema>(
        &self,
        name: &'static str,
    ) -> Result<Result<Option<T>, TakeOverError>, TakeOverError> {
        let value = match self.found.field(name, &T::SHAPE) {
            FieldBytes::Absent => None,
            FieldBytes::OtherLayout => return Ok(Err(TakeOverError::Mismatch { field: name })),
            FieldBytes::Same(bytes) => Some(self.state.charged(|budget| self.state.written.read_part(bytes, budget))?),
        };

        Ok(Ok(value))
    }

    /// The field `name` read into `T`'s portable form, field by field by name in turn: `Ok(None)` when the old value
    /// has no field of that name, and `Err(TakeOverError::Mismatch)` when it holds a value of another shape than `T`'s
    /// there, or an enum's variant `T` has none of by name.
    ///
    /// # Errors
    ///
    /// [`TakeOverError::Unreadable`] when a field inside it does not read, as [`Self::read`] says.
    pub fn nested<T: Portability>(
        &self,
        name: &'static str,
    ) -> Result<Result<Option<Portable<'old, T>>, TakeOverError>, TakeOverError> {
        let Some(value) = self.found.nested(name)? else {
            return Ok(Ok(None));
        };

        match T::read_value(OldValue { value, state: self.state, place: Place::Field(name) }) {
            Ok(form) => Ok(Ok(Some(form))),
            Err(mismatch @ TakeOverError::Mismatch { .. }) => Ok(Err(mismatch)),
            Err(unreadable) => Err(unreadable),
        }
    }

    /// Every field of the old value, to be read as JSON by name once each the form has is read.
    #[must_use]
    pub fn finish(self) -> OldValues<'old> {
        OldValues { found: self.found, state: self.state }
    }
}

/// Every field of an old value, each read by name as JSON typed by the schema the old value was written with: how the
/// new code reads a field its type dropped, or one whose type changed, whose old type it does not have (ADR-0054).
pub struct OldValues<'old> {
    found: NamedFields<'old>,
    state: &'old OldState<'old>,
}

impl OldValues<'_> {
    /// The field `name` as JSON, written with the old schema by the walk of ADR-0007: none when the old value has no
    /// field of that name. A reference in it is written as its bytes are, and nothing is pinned by it. Its text is
    /// charged to the old state's one read limit, as every value read out of it is.
    ///
    /// # Errors
    ///
    /// [`TakeOverError::Unreadable`] when its bytes do not read as its old shape, or its text would take more than the
    /// reads before it left of the read limit.
    pub fn json(&self, name: &str) -> Result<Option<Json>, TakeOverError> {
        let json = self.state.charged(|budget| self.found.json(name, budget))?;

        Ok(json)
    }
}

/// Why an actor's state does not move onto a version of its code (ADR-0054).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TakeOverError {
    /// The old state holds the field `field` with another layout, and not only in the protocols its references name. A
    /// default would quietly throw its value away, so a `take_over` that does not handle it, reading the old value as
    /// JSON, refuses the move with it.
    Mismatch {
        /// The field's name.
        field: &'static str,
    },
    /// The old state does not read: it is not a value of the shape of the schema it was written with, its schema nests
    /// past the depth a walk follows, a field does not read as its new type, or reading it would take the read past the
    /// engine's limit.
    Unreadable(DecodeError),
    /// The old state has no field `field`, which this version cannot work out: what a hand-written `take_over` refuses
    /// with, through [`Self::missing`].
    Missing {
        /// The field's name.
        field: &'static str,
    },
    /// The layouts differ and this version wrote no `take_over`: what [`Upgrades::take_over`](crate::Upgrades)
    /// answers until it is written.
    Unwritten,
    /// A reference the new state holds where `at` says is to an actor whose code, once the group has moved, does not
    /// keep the reference's protocol: the modules were built against kinds that disagree. What the engine finds as it
    /// checks every reference a guest will hold before its group moves (ADR-0054).
    Unproven { at: HeldAt },
}

/// Where a guest that moves holds a reference: in a field of its new state, or in the context of an ask it still waits
/// on (ADR-0054).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeldAt {
    /// In the top-level field of this name.
    Field(&'static str),
    /// In its new state, whose top level has no named field to name: an enum, say.
    State,
    /// In the context of its ask of this count, which its new code is handed with the ask's answer.
    Ask(u64),
}

impl TakeOverError {
    /// The old state has no field `field`, and this version cannot work it out: for a hand-written `take_over` that
    /// requires one.
    #[must_use]
    pub const fn missing(field: &'static str) -> Self {
        Self::Missing { field }
    }
}

impl From<DecodeError> for TakeOverError {
    fn from(error: DecodeError) -> Self {
        Self::Unreadable(error)
    }
}

impl fmt::Display for TakeOverError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Mismatch { field } => write!(f, "the old state holds `{field}` with another layout"),
            Self::Unreadable(error) => write!(f, "the old state does not read: {error}"),
            Self::Missing { field } => write!(f, "the old state has no `{field}`"),
            Self::Unwritten => f.write_str("the layout changed and no `take_over` is written"),
            Self::Unproven { at } => write!(f, "{at} holds a reference its actor's code, once moved, does not keep"),
        }
    }
}

impl fmt::Display for HeldAt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Field(field) => write!(f, "`{field}`"),
            Self::State => f.write_str("the new state"),
            Self::Ask(count) => write!(f, "the context of ask {count}"),
        }
    }
}

impl Error for TakeOverError {}
