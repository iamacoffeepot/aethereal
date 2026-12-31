//! The tools a holder holds, and what it checks of each as it is offered (ADR-0037, ADR-0038).

#[cfg(test)]
mod tests;

use super::input::describes_an_object;
use crate::{CommandLine, Offered, Output, ToolFlag, ToolInput, ToolSheet, Tooling};
use aethereal_actor::{ErasedActorRef, ProtocolRef};
use aethereal_data::{Bound, Budget, SchemaNodes, Str, is_object, json_schema};
use std::collections::{BTreeMap, BTreeSet};

/// The most bytes of JSON Schema one schema may write.
const SCHEMA_BYTES: usize = 16 * 1024 * 1024;
/// The longest name MCP asks of a tool.
const MOST_NAME: usize = 128;

/// A tool held.
#[derive(Bound)]
pub struct HeldTool {
    pub worker: ProtocolRef<Tooling>,
    pub description: Str,
    pub input: ToolInput,
    /// The flags its command line is typed with, checked against `input` when it was offered (ADR-0053).
    pub flags: Vec<ToolFlag>,
    pub output: HeldOutput,
    /// `input` as JSON Schema, written when it was offered, or the one it was given.
    pub input_schema: String,
}

/// What a held tool answers with, as its sheet says, with what is listed of it (ADR-0043).
#[derive(Bound)]
pub enum HeldOutput {
    /// A value of `schema`, which is listed as `json_schema`, written when it was offered.
    Value { schema: SchemaNodes, json_schema: String },
    /// An image, which has no schema to list.
    Image,
    /// A value of the schema or an image: no schema is listed, as an image has none.
    ValueOrImage(SchemaNodes),
    /// JSON text, of no schema, so none is listed.
    Json,
    /// JSON text or an image, of no schema, so none is listed.
    JsonOrImage,
}

impl HeldOutput {
    /// What the tool's sheet says it answers with.
    #[must_use]
    pub fn sheet(&self) -> Output {
        match self {
            Self::Value { schema, .. } => Output::Value(schema.clone()),
            Self::Image => Output::Image,
            Self::ValueOrImage(schema) => Output::ValueOrImage(schema.clone()),
            Self::Json => Output::Json,
            Self::JsonOrImage => Output::JsonOrImage,
        }
    }
}

/// The tools held, by name, in the order of their names.
#[derive(Bound, Default)]
pub struct Table {
    tools: BTreeMap<Str, HeldTool>,
}

impl Table {
    /// No tools.
    #[must_use]
    pub const fn new() -> Self {
        Self { tools: BTreeMap::new() }
    }

    /// The tool named `name`: none when it is not held.
    #[must_use]
    pub fn tool(&self, name: &str) -> Option<&HeldTool> {
        self.tools.get(name)
    }

    /// Each tool held, with its name, in order.
    pub fn tools(&self) -> impl Iterator<Item = (&str, &HeldTool)> {
        self.tools.iter().map(|(name, held)| (name.as_str(), held))
    }

    /// Each tool held as its worker offered it, in the order of their names.
    #[must_use]
    pub fn sheets(&self) -> Vec<ToolSheet> {
        self.tools
            .iter()
            .map(|(name, held)| ToolSheet {
                name: name.clone(),
                description: held.description.clone(),
                input: held.input.clone(),
                flags: held.flags.clone(),
                output: held.output.sheet(),
            })
            .collect()
    }

    /// How many tools are held.
    #[must_use]
    pub fn len(&self) -> usize {
        self.tools.len()
    }

    /// Whether no tool is held.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
    }

    /// Holds all of `sheets` for `worker`, or none, with `room` the most tools to hold, and says which.
    pub fn take(&mut self, sheets: Vec<ToolSheet>, worker: ProtocolRef<Tooling>, room: usize) -> Offered {
        let written = match self.prepare(sheets, worker, self.tools.len(), room, |_| true) {
            Ok(written) => written,
            Err(refused) => return refused,
        };
        self.tools.extend(written);

        Offered::Yes
    }

    /// Replaces every tool `worker` holds with `sheets`, all or none, with `room` the most tools to hold, and says
    /// which. When a sheet is refused or the replacement would exceed `room`, every tool `worker` held before stays.
    /// An empty `sheets` withdraws every tool `worker` holds.
    pub fn replace(&mut self, sheets: Vec<ToolSheet>, worker: ProtocolRef<Tooling>, room: usize) -> Offered {
        let replacing = worker.id();
        let kept = self.tools.values().filter(|held| held.worker.id() != replacing).count();
        let written = match self.prepare(sheets, worker, kept, room, |held| held.worker.id() != replacing) {
            Ok(written) => written,
            Err(refused) => return refused,
        };
        self.tools.retain(|_, held| held.worker.id() != replacing);
        self.tools.extend(written);

        Offered::Yes
    }

    /// Validates `sheets` and builds their held entries without mutating the table: fails with `Taken` on duplicate
    /// names in `sheets` or on any existing tool matching `conflicts`, `Full` when adding `sheets` to `base_count`
    /// exceeds `room`, and `BadName`, `NotAnObject`, `BadFlags`, or `Unwritable` on an invalid sheet.
    fn prepare(
        &self,
        sheets: Vec<ToolSheet>,
        worker: ProtocolRef<Tooling>,
        base_count: usize,
        room: usize,
        conflicts: impl Fn(&HeldTool) -> bool,
    ) -> Result<Vec<(Str, HeldTool)>, Offered> {
        let mut names = BTreeSet::new();
        for sheet in &sheets {
            let is_fresh = names.insert(sheet.name.as_str());
            let is_held = self.tools.get(sheet.name.as_str()).is_some_and(&conflicts);
            if !is_fresh || is_held {
                return Err(Offered::Taken);
            }
            if !is_well_named(&sheet.name) {
                return Err(Offered::BadName);
            }
            takes_an_object(&sheet.input)?;
            let fits = CommandLine::of(sheet).is_ok();
            if !fits {
                return Err(Offered::BadFlags);
            }
        }
        let is_full = !sheets.is_empty() && base_count.saturating_add(sheets.len()) > room;
        if is_full {
            return Err(Offered::Full);
        }
        let mut written = Vec::with_capacity(sheets.len());
        for sheet in sheets {
            let Some(tool) = written_tool(sheet, worker) else {
                return Err(Offered::Unwritable);
            };
            written.push(tool);
        }

        Ok(written)
    }

    /// Stops holding the tool named `name`, when `worker` holds it.
    pub fn withdraw(&mut self, name: &str, worker: ProtocolRef<Tooling>) {
        let held = self.tools.get(name).is_some_and(|tool| tool.worker.id() == worker.id());
        if held {
            self.tools.remove(name);
        }
    }

    /// Stops holding every tool of a worker that has ended.
    pub fn ended(&mut self, worker: ErasedActorRef) {
        let gone = worker.id();
        self.tools.retain(|_, tool| tool.worker.id() != gone);
    }
}

/// Whether `name` is what MCP asks of a tool's name.
fn is_well_named(name: &str) -> bool {
    let is_sized = !name.is_empty() && name.len() <= MOST_NAME;
    let is_plain = name.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'));

    is_sized && is_plain
}

/// Refuses `input` unless a call's arguments, which are an object, can be it: a schema whose JSON form is an object,
/// or a JSON Schema of one. A JSON Schema that takes more than its budget to read is unwritable.
fn takes_an_object(input: &ToolInput) -> Result<(), Offered> {
    let takes = match input {
        ToolInput::Schema(schema) => is_object(schema),
        ToolInput::JsonSchema(schema) => describes_an_object(schema).map_err(|_| Offered::Unwritable)?,
    };
    if !takes {
        return Err(Offered::NotAnObject);
    }

    Ok(())
}

/// The tool `sheet` offers: none when a schema it lists has no JSON Schema.
fn written_tool(sheet: ToolSheet, worker: ProtocolRef<Tooling>) -> Option<(Str, HeldTool)> {
    let input_schema = match &sheet.input {
        ToolInput::Schema(schema) => json_schema(schema, &mut Budget::new(SCHEMA_BYTES)).ok()?,
        ToolInput::JsonSchema(schema) => String::from(schema.as_str()),
    };
    let ToolSheet { name, description, input, flags, output } = sheet;
    let output = match output {
        Output::Value(schema) => {
            let json_schema = json_schema(&schema, &mut Budget::new(SCHEMA_BYTES)).ok()?;
            HeldOutput::Value { schema, json_schema }
        }
        Output::Image => HeldOutput::Image,
        Output::ValueOrImage(schema) => HeldOutput::ValueOrImage(schema),
        Output::Json => HeldOutput::Json,
        Output::JsonOrImage => HeldOutput::JsonOrImage,
    };

    Some((name, HeldTool { worker, description, input, flags, output, input_schema }))
}
