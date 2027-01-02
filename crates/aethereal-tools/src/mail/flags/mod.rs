//! A sheet's flags, each with its field's form, checked against the input (ADR-0053).

mod fault;

pub use fault::FlagsFault;

use crate::{ToolFlag, ToolSheet, Typed};
use aethereal_data::config::Form;
use aethereal_data::{FieldNode, SchemaNode, SchemaNodes};

/// One flag of a sheet, with the form its field is read in and whether the field must be given.
struct Entry<'sheet> {
    flag: &'sheet ToolFlag,
    form: Form,
    required: bool,
}

impl Entry<'_> {
    /// Whether the field is filled by position.
    fn positional(&self) -> bool {
        self.flag.typed == Typed::Position
    }

    /// Whether the field is a switch: typed by its name alone, `--name` on and `--no-name` off.
    fn switch(&self) -> bool {
        self.form == Form::Switch
    }

    /// The flag's long name: none for a field filled by position.
    fn long(&self) -> Option<&str> {
        match &self.flag.typed {
            Typed::Position => None,
            Typed::Long { long } | Typed::LongAndShort { long, .. } => Some(long),
        }
    }

    /// The flag's short letter, when it has one.
    const fn short(&self) -> Option<char> {
        match &self.flag.typed {
            Typed::LongAndShort { short, .. } => Some(*short),
            Typed::Position | Typed::Long { .. } => None,
        }
    }
}

impl ToolSheet {
    /// Checks that the sheet's flags fit its input, refusing those that do not: a flag naming a field it lacks, two
    /// flags of one field or one name, a name that cannot be typed, a field filled by position that is a switch or
    /// must be given after one that may be left out, and a field that must be given with no flag.
    ///
    /// # Errors
    ///
    /// The first misfit found, as [`FlagsFault`] says.
    pub fn check_flags(&self) -> Result<(), FlagsFault> {
        let flagless = self.flags.is_empty();
        if flagless {
            return Ok(());
        }
        // A JSON Schema given as the input has no fields a flag could fill.
        let Some(schema) = self.input.schema() else {
            return Err(FlagsFault::NotAStruct);
        };
        let SchemaNode::Struct { fields, .. } = schema.root() else {
            return Err(FlagsFault::NotAStruct);
        };

        let mut entries: Vec<Entry<'_>> = Vec::new();
        for flag in &self.flags {
            let Some(field) = fields.iter().find(|field| field.name == flag.field) else {
                return Err(FlagsFault::NoField { field: flag.field.to_string() });
            };
            let twice = entries.iter().any(|entry| entry.flag.field == flag.field);
            if twice {
                return Err(FlagsFault::TwoFlags { field: flag.field.to_string() });
            }
            let optional = matches!(schema.node(field.shape), Some(SchemaNode::Option(_)));
            let form = Form::of_node(schema, field.shape);
            entries.push(Entry { flag, form, required: !optional });
        }

        refuse_names(&entries)?;
        refuse_positions(&entries)?;
        refuse_unflagged(fields, &entries, schema)?;

        Ok(())
    }
}

/// Refuses a name that cannot be typed, and two flags typed alike.
fn refuse_names(entries: &[Entry<'_>]) -> Result<(), FlagsFault> {
    let mut names: Vec<String> = Vec::new();
    for entry in entries {
        if let Some(long) = entry.long() {
            let typable = !long.is_empty() && !long.starts_with('-') && !long.contains(['=', ' ', '\t', '\n']);
            if !typable {
                return Err(FlagsFault::BadName { name: format!("--{long}") });
            }
            names.push(format!("--{long}"));
            if entry.switch() {
                names.push(format!("--no-{long}"));
            }
        }
        if let Some(short) = entry.short() {
            let letter = short.is_ascii_alphabetic();
            if !letter {
                return Err(FlagsFault::BadName { name: format!("-{short}") });
            }
            names.push(format!("-{short}"));
        }
    }

    for (position, name) in names.iter().enumerate() {
        let repeated = names.iter().skip(position + 1).any(|other| other == name);
        if repeated {
            return Err(FlagsFault::SameName { name: name.clone() });
        }
    }

    Ok(())
}

/// Refuses a switch filled by position, and a field filled by position that must be given after one that may be left
/// out.
fn refuse_positions(entries: &[Entry<'_>]) -> Result<(), FlagsFault> {
    let mut left_out = false;
    for entry in entries.iter().filter(|entry| entry.positional()) {
        if entry.switch() {
            return Err(FlagsFault::PositionalSwitch { field: entry.flag.field.to_string() });
        }
        let after = left_out && entry.required;
        if after {
            return Err(FlagsFault::RequiredAfterOptional { field: entry.flag.field.to_string() });
        }
        left_out = !entry.required;
    }

    Ok(())
}

/// Refuses a field of the input that must be given and has no flag.
fn refuse_unflagged(fields: &[FieldNode], entries: &[Entry<'_>], schema: &SchemaNodes) -> Result<(), FlagsFault> {
    for field in fields {
        let optional = matches!(schema.node(field.shape), Some(SchemaNode::Option(_)));
        let flagged = entries.iter().any(|entry| entry.flag.field == field.name);
        let given = optional || flagged;
        if !given {
            return Err(FlagsFault::Unflagged { field: String::from(&*field.name) });
        }
    }

    Ok(())
}
