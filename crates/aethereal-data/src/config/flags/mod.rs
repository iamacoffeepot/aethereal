//! A program's flags: what each section's settings kind suggests, named within its section, as the program changes
//! it (ADR-0028).

mod table;

pub use table::{Flag, FlagTable, Named};

use table::FieldPath;

use super::form::Form;
use super::place::Place;
use super::{Field, FlagError, FlagName, Parts, Settings, Suggested};
use crate::field::Within;
use crate::{JsonPath, KindName};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// The field a change names, in each section read as its handle's settings kind.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    /// The handle's settings kind.
    kind: KindName,
    /// The names of the sections of `parts` read as that kind, in the order they were added.
    sections: Vec<&'static str>,
    /// Where in each section the field is.
    within: Within,
    /// The field's name.
    field: &'static str,
    /// The field's doc comment.
    doc: &'static str,
}

impl Target {
    /// The field `field` names, in each section of `parts` read as its kind.
    fn of<S: Settings, V>(parts: &Parts, field: Field<S, V>) -> Self {
        Self {
            kind: S::NAME,
            sections: parts.read_as::<S>(),
            within: field.within(),
            field: field.name(),
            doc: field.doc(),
        }
    }

    /// Whether `flag` sets the field, in one of the sections.
    fn sets(&self, flag: &Flag) -> bool {
        self.sections.iter().any(|section| flag.sets(section, self.within, self.field))
    }

    /// The field's path from the configuration's root, in the section `section`.
    fn path(&self, section: &str) -> JsonPath {
        FieldPath::new(section, self.within, self.field).path()
    }
}

/// One change the program makes to the flags its sections suggest.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Change {
    /// The field's flag takes another long name.
    Rename { target: Target, long: String },
    /// The field has no flag.
    Hide { target: Target },
    /// The field has a flag of the program's own.
    Add { target: Target, long: String, short: char },
}

/// The flags each section's settings kind suggests for its fields, as the program renames, hides, and adds to them
/// (ADR-0028).
///
/// A suggested flag is named within its section, `--<section>.<name>`: `--engine.workers` for the `workers` the
/// section `engine` suggests. Sections' names are one of each in a program, so no two sections' suggestions collide,
/// and a section suggests no short letter. A name the program gives, by a rename or a flag of its own, is taken as it
/// is written, bare (`--workers`, `-w`) or dotted, and is refused only when it collides or is no flag's name.
///
/// A handle names its field in each section read as its kind, so a change made through it applies to each.
///
/// ```
/// use aethereal_data::Plain;
/// use aethereal_data::config::{Flags, Parts};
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
/// let parts = Parts::new().with::<EngineSettings>("engine")?;
/// let suggested = Flags::of(&parts).finish()?;
/// let table = Flags::of(&parts).rename(EngineSettings::WORKERS, "threads").finish()?;
/// assert!(suggested.long("engine.workers").is_some());
/// assert!(table.long("threads").is_some());
/// assert!(table.long("engine.workers").is_none());
/// # Ok::<(), Box<dyn core::error::Error>>(())
/// ```
pub struct Flags<'parts> {
    parts: &'parts Parts,
    changes: Vec<Change>,
}

impl<'parts> Flags<'parts> {
    /// The flags the settings kinds of the sections of `parts` suggest, changed by nothing yet.
    #[must_use]
    pub const fn of(parts: &'parts Parts) -> Self {
        Self { parts, changes: Vec::new() }
    }

    /// The flag of `field` renamed `long`, as it is written: `--workers` for `workers`, in place of the
    /// `--engine.workers` its section suggests.
    #[must_use]
    pub fn rename<S: Settings, V>(mut self, field: Field<S, V>, long: &str) -> Self {
        let target = Target::of(self.parts, field);
        self.changes.push(Change::Rename { target, long: String::from(long) });
        self
    }

    /// `field` left with no flag.
    #[must_use]
    pub fn hide<S: Settings, V>(mut self, field: Field<S, V>) -> Self {
        let target = Target::of(self.parts, field);
        self.changes.push(Change::Hide { target });
        self
    }

    /// A flag of the program's own, `--long` and `-short`, for `field` of any section.
    #[must_use]
    pub fn flag<S: Settings, V>(mut self, long: &str, short: char, field: Field<S, V>) -> Self {
        let target = Target::of(self.parts, field);
        self.changes.push(Change::Add { target, long: String::from(long), short });
        self
    }

    /// The table, refusing a field a settings kind declares filled by position or with a short letter, a change to
    /// a field of a settings kind no section is read as, a rename or a hide of a field that has no flag, a name no
    /// one could type as a flag's, and two flags left of one name, naming both fields.
    ///
    /// # Errors
    ///
    /// The first refusal, as [`FlagError`] says.
    pub fn finish(self) -> Result<FlagTable, FlagError> {
        let schema = self.parts.schema();
        let form_of = |path: &FieldPath| match path.steps().iter().fold(Place::root(&schema), Place::step) {
            Place::Schema(at) => Form::of(at),
            Place::Opaque | Place::Unknown => Form::Json,
        };

        let mut flags = Vec::new();
        for (section, fields) in self.parts.declared() {
            for declared in fields {
                let path = FieldPath::new(section, Within::Section, declared.name);
                let long = match declared.flag {
                    Suggested::NoFlag => continue,
                    Suggested::Long { long } => long,
                    Suggested::LongAndShort { .. } => return Err(FlagError::Short { field: path.path() }),
                    Suggested::Position => return Err(FlagError::Positional { field: path.path() }),
                };
                let form = form_of(&path);
                let long = format!("{section}.{long}");
                flags.push(Flag { long, short: None, path, doc: declared.doc, form });
            }
        }

        for change in self.changes {
            match change {
                Change::Rename { target, long } => {
                    let named = Self::named(&mut flags, &target)?;
                    for flag in named {
                        flag.long.clone_from(&long);
                    }
                }
                Change::Hide { target } => {
                    Self::named(&mut flags, &target)?;
                    flags.retain(|flag| !target.sets(flag));
                }
                Change::Add { target, long, short } => {
                    let uncomposed = target.sections.is_empty();
                    if uncomposed {
                        return Err(FlagError::NoSection { kind: target.kind });
                    }
                    for section in target.sections {
                        let path = FieldPath::new(section, target.within, target.field);
                        let form = form_of(&path);
                        let long = long.clone();
                        flags.push(Flag { long, short: Some(short), path, doc: target.doc, form });
                    }
                }
            }
        }

        refuse_malformed(&flags)?;
        refuse_collisions(&flags)?;
        Ok(FlagTable { flags })
    }

    /// The flags of `target`'s field, refusing a kind no section is read as and a field with no flag.
    fn named<'flags>(flags: &'flags mut [Flag], target: &Target) -> Result<Vec<&'flags mut Flag>, FlagError> {
        let Some(first) = target.sections.first() else {
            return Err(FlagError::NoSection { kind: target.kind.clone() });
        };
        let named: Vec<&mut Flag> = flags.iter_mut().filter(|flag| target.sets(flag)).collect();
        let none = named.is_empty();
        if none {
            return Err(FlagError::NoFlag { field: target.path(first) });
        }

        Ok(named)
    }
}

/// Refuses the first flag whose long name is not segments joined by `.`, each ASCII letters, digits, `-` and `_`
/// beginning with a letter or digit, or whose short letter is not an ASCII letter or digit.
fn refuse_malformed(flags: &[Flag]) -> Result<(), FlagError> {
    for flag in flags {
        let long = flag.long.split('.').all(is_segment);
        if !long {
            return Err(FlagError::Malformed { name: FlagName::Long(flag.long.clone()), field: flag.path() });
        }
        let Some(letter) = flag.short else {
            continue;
        };
        if !letter.is_ascii_alphanumeric() {
            return Err(FlagError::Malformed { name: FlagName::Short(letter), field: flag.path() });
        }
    }

    Ok(())
}

/// Whether `segment` is one segment of a long name: ASCII letters, digits, `-` and `_`, a letter or digit first.
fn is_segment(segment: &str) -> bool {
    let begun = segment.starts_with(|first: char| first.is_ascii_alphanumeric());
    let worded = segment.chars().all(|character| character.is_ascii_alphanumeric() || "-_".contains(character));
    begun && worded
}

/// Refuses the first two flags of one name, a switch's negated name among the names, in the table's order.
fn refuse_collisions(flags: &[Flag]) -> Result<(), FlagError> {
    let mut names: Vec<(FlagName, &Flag)> = Vec::new();
    for flag in flags {
        names.push((FlagName::Long(flag.long.clone()), flag));
        if let Some(letter) = flag.short {
            names.push((FlagName::Short(letter), flag));
        }
        if let Some(negated) = flag.negated() {
            names.push((FlagName::Long(negated), flag));
        }
    }

    for (position, (name, first)) in names.iter().enumerate() {
        let later = names.iter().skip(position + 1);
        let found = later.map(|(other, second)| (other, *second)).find(|(other, _)| *other == name);
        if let Some((_, second)) = found {
            return Err(FlagError::Collision { name: name.clone(), first: first.path(), second: second.path() });
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::samples::{EngineSettings, PoolSettings, RendererSettings, Window, WindowsSettings};
    use crate::config::{Overlay, RepeatedSection};
    use crate::{Budget, JsonStep};
    use alloc::boxed::Box;
    use core::error::Error;

    type Outcome = Result<(), Box<dyn Error>>;

    /// The engine's and the pool's sections, whose settings both suggest `--workers`.
    fn parts() -> Result<Parts, RepeatedSection> {
        Parts::new().with::<EngineSettings>("engine")?.with::<PoolSettings>("pool")
    }

    /// The path of the field `field` of the section `section`.
    fn path(section: &str, field: &str) -> JsonPath {
        JsonPath::of(Vec::from([JsonStep::Field(String::from(section)), JsonStep::Field(String::from(field))]))
    }

    #[test]
    fn a_suggested_flag_is_named_within_its_section_so_two_sections_do_not_collide() -> Outcome {
        // Catches a suggestion left bare, which two sections suggesting one name, as the engine's and the pool's
        // `workers` are, would collide on, and a suggestion given a short letter only the program gives.
        let parts = parts()?;

        let table = Flags::of(&parts).finish()?;

        let set = |name: &str| match table.long(name) {
            Some(Named::Flag(flag)) => Some((flag.path(), flag.section(), flag.short())),
            _ => None,
        };
        assert_eq!(set("engine.workers"), Some((path("engine", "workers"), "engine", None)));
        assert_eq!(set("pool.workers"), Some((path("pool", "workers"), "pool", None)));
        assert_eq!(table.long("workers"), None);
        assert_eq!(table.flags().len(), 3);
        Ok(())
    }

    #[test]
    fn a_name_the_program_gives_is_taken_as_written_and_refused_when_two_share_it() -> Outcome {
        // Catches a renamed flag qualified by its section as a suggestion is, so a program could not give a bare
        // `--workers`, and a table where one of two flags the program left of one name silently wins.
        let parts = parts()?;

        let renamed = Flags::of(&parts).rename(EngineSettings::WORKERS, "workers").finish()?;
        let both = Flags::of(&parts)
            .rename(EngineSettings::WORKERS, "workers")
            .rename(PoolSettings::WORKERS, "workers")
            .finish()
            .err();

        let engine =
            renamed.long("workers").map(|named| matches!(named, Named::Flag(flag) if flag.section() == "engine"));
        assert_eq!(engine, Some(true));
        assert_eq!(renamed.long("engine.workers"), None);
        let name = FlagName::Long(String::from("workers"));
        let collision =
            FlagError::Collision { name, first: path("engine", "workers"), second: path("pool", "workers") };
        assert_eq!(both, Some(collision));
        Ok(())
    }

    #[test]
    fn a_switch_negation_and_a_short_letter_collide_too() -> Outcome {
        // Catches a collision check that compares only long names, missing `-w` twice and `--engine.no-fused` beside
        // a flag of that name.
        let parts = parts()?;

        let short =
            Flags::of(&parts).flag("threads", 'w', EngineSettings::WORKERS).flag("pool", 'w', PoolSettings::WORKERS);
        let negated = Flags::of(&parts).flag("engine.no-fused", 'n', PoolSettings::WORKERS);

        let letter = FlagError::Collision {
            name: FlagName::Short('w'),
            first: path("engine", "workers"),
            second: path("pool", "workers"),
        };
        let no_fused = FlagName::Long(String::from("engine.no-fused"));
        let switch =
            FlagError::Collision { name: no_fused, first: path("engine", "fused"), second: path("pool", "workers") };
        assert_eq!(short.finish().err(), Some(letter));
        assert_eq!(negated.finish().err(), Some(switch));
        Ok(())
    }

    #[test]
    fn a_name_no_one_could_type_as_a_flag_is_refused() -> Outcome {
        // Catches an empty segment, a dot at either end, a segment `clap` would read as another flag, or a short
        // letter that is no letter, taken into the table, where the command line could never set its field.
        let parts = parts()?;
        let renamed = |long: &str| Flags::of(&parts).rename(PoolSettings::WORKERS, long).finish().err();

        let lettered = Flags::of(&parts).flag("threads", '-', PoolSettings::WORKERS).finish().err();

        for long in ["", ".workers", "pool.", "pool..workers", "-workers", "pool.-workers", "pool workers"] {
            let malformed =
                FlagError::Malformed { name: FlagName::Long(String::from(long)), field: path("pool", "workers") };
            assert_eq!(renamed(long), Some(malformed), "{long:?}");
        }
        assert_eq!(renamed("pool.max_threads-2"), None);
        let letter = FlagError::Malformed { name: FlagName::Short('-'), field: path("pool", "workers") };
        assert_eq!(lettered, Some(letter));
        Ok(())
    }

    #[test]
    fn a_change_names_a_flag_that_exists() -> Outcome {
        // Catches a rename or hide of a field with no flag, or of a section not composed, that is quietly ignored.
        let parts = parts()?;

        let no_flag = Flags::of(&parts).hide(EngineSettings::MAIL_BYTES).finish().err();
        let no_section = Flags::of(&parts).rename(RendererSettings::PRESENTATION, "present").finish().err();

        assert_eq!(no_flag, Some(FlagError::NoFlag { field: path("engine", "mail_bytes") }));
        let renderer = <RendererSettings as crate::Kind>::NAME;
        assert_eq!(no_section, Some(FlagError::NoSection { kind: renderer }));
        Ok(())
    }

    #[test]
    fn no_before_a_switch_s_last_segment_turns_it_off() -> Outcome {
        // Catches a negation that names nothing, sets the switch on, is put before the section instead of within it,
        // or is offered for a flag that is no switch; and a renamed switch whose negation keeps the old name.
        let parts = Parts::new().with::<EngineSettings>("engine")?.with::<WindowsSettings>("windows")?;
        let table = Flags::of(&parts).finish()?;
        let renamed = Flags::of(&parts).rename(EngineSettings::FUSED, "fused").finish()?;
        let Some(Named::Negated(fused)) = table.long("engine.no-fused") else {
            return Err("engine.no-fused names the switch, negated".into());
        };
        let mut command_line = Overlay::new("command line");
        command_line.switch(fused, false)?;
        let mut budget = Budget::new(1 << 20);

        let mut configuration = parts.configure(&[command_line], &mut budget)?;

        let fused = configuration.take::<EngineSettings>("engine")?.fused;
        assert!(!fused);
        assert_eq!(table.long("no-engine.fused"), None);
        assert_eq!(table.long("engine.no-workers"), None);
        assert!(matches!(renamed.long("no-fused"), Some(Named::Negated(flag)) if flag.section() == "engine"));
        assert_eq!(renamed.long("engine.no-fused"), None);
        Ok(())
    }

    #[test]
    fn a_handle_names_its_field_in_each_section_of_its_kind() -> Outcome {
        // Catches a change through a handle that reaches only the first section read as its kind, leaving the other
        // section's flag in place.
        let parts = parts()?.with::<PoolSettings>("spare")?;

        let renamed = Flags::of(&parts).rename(PoolSettings::WORKERS, "threads").finish().err();
        let hidden = Flags::of(&parts).hide(PoolSettings::WORKERS).finish()?;

        let name = FlagName::Long(String::from("threads"));
        let collision = FlagError::Collision { name, first: path("pool", "workers"), second: path("spare", "workers") };
        assert_eq!(renamed, Some(collision));
        let left: Vec<&str> = hidden.flags().iter().map(Flag::long).collect();
        assert_eq!(left, ["engine.workers", "engine.fused"]);
        Ok(())
    }

    #[test]
    fn an_element_handle_sets_its_field_of_that_element_alone() -> Outcome {
        // Catches a handle into an element whose index is dropped, setting the section's field or the first element,
        // a flag of it read by the wrong form, and its value replacing the element's other fields.
        let first = Window { title: String::from("first"), size: [640, 480] };
        let second = Window { title: String::from("second"), size: [320, 240] };
        let windows = WindowsSettings(Vec::from([first.clone(), second]));
        let parts = Parts::new().with_defaults("windows", &windows)?;
        let table = Flags::of(&parts).flag("size", 's', Window::SIZE.in_element::<WindowsSettings>(1)).finish()?;
        let sized = table.long("size").map(|named| matches!(named, Named::Flag(flag) if flag.section() == "windows"));
        let Some(size) = table.short('s') else {
            return Err("the program's flag is in the table".into());
        };
        let mut command_line = Overlay::new("command line");
        command_line.read(size, "1280x720")?;
        let mut budget = Budget::new(1 << 20);

        let mut configuration = parts.configure(&[command_line], &mut budget)?;

        let path = JsonPath::of(Vec::from([
            JsonStep::Field(String::from("windows")),
            JsonStep::Index(1),
            JsonStep::Field(String::from("size")),
        ]));
        assert_eq!(size.path(), path);
        assert_eq!(sized, Some(true));
        assert_eq!(size.doc(), "The window's inner size.");
        let resized = Window { title: String::from("second"), size: [1280, 720] };
        let windows = configuration.take::<WindowsSettings>("windows")?;
        assert_eq!(windows, WindowsSettings(Vec::from([first, resized])));
        Ok(())
    }
}
