//! Why a sheet's flags do not fit its input (ADR-0053).

use core::{error::Error, fmt};

/// Why a sheet's flags do not fit its input: the holder refuses the offer, [`Offered::BadFlags`](crate::Offered).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlagsFault {
    /// The sheet has flags, and its input is not a struct of named fields.
    NotAStruct,
    /// A flag names a field the input lacks.
    NoField { field: String },
    /// Two flags fill one field.
    TwoFlags { field: String },
    /// Two flags are typed alike: `--name`, a switch's `--no-name`, or `-n`.
    SameName { name: String },
    /// A flag's name could not be typed as one: a long name that is empty or holds whitespace or `=`, or a short
    /// letter that is not an ASCII letter.
    BadName { name: String },
    /// A field filled by position is a switch, which is typed by its name alone.
    PositionalSwitch { field: String },
    /// A field filled by position must be given, after one that may be left out, so a word could fill either.
    RequiredAfterOptional { field: String },
    /// A field that must be given has no flag, so no line could give it.
    Unflagged { field: String },
}

impl fmt::Display for FlagsFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAStruct => f.write_str("flags fill named fields, and the input has none"),
            Self::NoField { field } => write!(f, "a flag fills `{field}`, which the input lacks"),
            Self::TwoFlags { field } => write!(f, "two flags fill `{field}`"),
            Self::SameName { name } => write!(f, "two flags are typed `{name}`"),
            Self::BadName { name } => write!(f, "`{name}` cannot be typed as a flag"),
            Self::PositionalSwitch { field } => {
                write!(f, "`{field}` is a switch, and a switch is not filled by position")
            }
            Self::RequiredAfterOptional { field } => {
                write!(f, "`{field}` must be given, and is filled by position after a field that may be left out")
            }
            Self::Unflagged { field } => write!(f, "`{field}` must be given, and has no flag"),
        }
    }
}

impl Error for FlagsFault {}
