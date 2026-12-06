//! A settings kind: what a root reads its section of the configuration as (ADR-0028, ADR-0029).

use crate::{Bare, Decode, Encode, Kind};

/// A config kind a section of a program's configuration is read as (ADR-0028).
///
/// `#[settings]` on a struct that derives `Plain` or `Bound` writes this, and a handle for each named field. Its
/// defaults are its `Default` when it has one, or the value a program gives for its section; a kind with no honest
/// default leaves `Default` off, and each program gives its own. It is plain data, crossing `Bare`: only what a person could type, never a value the
/// host makes. It carries no name: the section's name is given where the section is added, by the root that reads
/// it (ADR-0029).
///
/// ```
/// use aethereal_data::Plain;
/// use aethereal_data::config::Settings;
///
/// #[derive(Plain, Default)]
/// #[kind(name = "example.engine.settings")]
/// #[settings]
/// struct EngineSettings {
///     /// The threads that run a step.
///     #[flag(long = "workers")]
///     workers: u32,
/// }
///
/// assert_eq!(EngineSettings::WORKERS.name(), "workers");
/// assert_eq!(EngineSettings::FIELDS[0].doc, "The threads that run a step.");
/// ```
///
/// Settings are a kind, so `#[settings]` without `#[kind]` stops the build.
///
/// ```compile_fail
/// use aethereal_data::Plain;
///
/// #[derive(Plain, Default)]
/// #[settings]
/// struct EngineSettings {
///     workers: u32,
/// }
/// ```
///
/// The mark carries no name.
///
/// ```compile_fail
/// use aethereal_data::Plain;
///
/// #[derive(Plain, Default)]
/// #[kind(name = "example.engine.settings")]
/// #[settings(name = "engine")]
/// struct EngineSettings {
///     workers: u32,
/// }
/// ```
///
/// A setting is never filled by position: a program's sections come from several roots, and no order among them is
/// one a person could type (ADR-0053).
///
/// ```compile_fail
/// use aethereal_data::Plain;
///
/// #[derive(Plain, Default)]
/// #[kind(name = "example.engine.settings")]
/// #[settings]
/// struct EngineSettings {
///     #[flag(position)]
///     workers: u32,
/// }
/// ```
///
/// A setting suggests no short letter: its flag is named within its section, `--engine.workers`, so no two sections'
/// flags collide, and a short letter is a top-level name only the program gives (ADR-0028).
///
/// ```compile_fail
/// use aethereal_data::Plain;
///
/// #[derive(Plain, Default)]
/// #[kind(name = "example.engine.settings")]
/// #[settings]
/// struct EngineSettings {
///     #[flag(short = 'w')]
///     workers: u32,
/// }
/// ```
pub trait Settings: Kind + Encode<Bare> + Decode<Bare> + 'static {
    /// Each named field, in declared order, with its doc comment and the flag it suggests.
    const FIELDS: &'static [Declared];
}

/// Settings of named fields, each with the handle `#[settings]` emits for it: what a handle into an element of a
/// sequence names a field of (ADR-0028).
pub trait Members: Settings {}

/// Settings of one positional field, written as that field alone: `WindowsSettings(Vec<WindowSettings>)` is its
/// sequence, so its section reads `windows[0].size`, not `windows.windows[0].size` (ADR-0028).
///
/// `#[settings]` writes it, with `Value` the field's type.
pub trait Sole: Settings {
    /// The type of the one field.
    type Value;
}

/// One named field of a settings kind, or of a tool's input, as it declares it (ADR-0028, ADR-0053).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Declared {
    /// The field's name.
    pub name: &'static str,
    /// The field's doc comment, its lines joined by newlines.
    pub doc: &'static str,
    /// The flag it suggests for the field.
    pub flag: Suggested,
}

/// The flag a settings kind or a tool's input suggests for a field, written `#[flag(long = "…", short = '…')]` or
/// `#[flag(position)]` beside it (ADR-0028, ADR-0053).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Suggested {
    /// No flag is suggested.
    NoFlag,
    /// A long flag, `--workers`.
    Long {
        /// The flag's name, without the dashes.
        long: &'static str,
    },
    /// A long flag and a short one, `--full` and `-f`. Only a tool's input declares it; the derive refuses a short
    /// letter on a settings kind.
    LongAndShort {
        /// The long flag's name, without the dashes.
        long: &'static str,
        /// The short flag's letter.
        short: char,
    },
    /// No name: the field is filled by the next bare word, in declared order. Only a tool's input declares it; the
    /// derive refuses it on a settings kind.
    Position,
}
