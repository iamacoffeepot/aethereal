//! What a tool takes (ADR-0037): a value of an ADR-0003 schema, or JSON that a JSON Schema the worker wrote describes.

use aethereal_data::{
    Budget, Json, JsonError, JsonFault, JsonForm, JsonTree, JsonValue, JsonView, Plain, SchemaNodes, from_json,
    from_value, json_schema, read_json,
};

/// What a tool takes, as its sheet says.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.tool_input")]
pub enum ToolInput {
    /// A value of the schema: a call's input is its bytes, read from the arguments by `from_json` (ADR-0007).
    Schema(SchemaNodes),
    /// JSON a JSON Schema describes, written by the worker, as a worker whose tools are known only as it runs writes
    /// them: a call's input is the arguments' JSON text, an object, which the worker checks against it itself.
    JsonSchema(Json),
}

impl ToolInput {
    /// The ADR-0003 schema of the input: none for one a JSON Schema describes.
    #[must_use]
    pub const fn schema(&self) -> Option<&SchemaNodes> {
        match self {
            Self::Schema(schema) => Some(schema),
            Self::JsonSchema(_) => None,
        }
    }

    /// The input's JSON Schema: written from its schema, or the one it was given; what writing it holds is charged to
    /// `budget`.
    ///
    /// # Errors
    ///
    /// `json_schema`'s refusal, for a schema too deep or too large.
    pub fn json_schema(&self, budget: &mut Budget) -> Result<Json, JsonError> {
        match self {
            Self::Schema(schema) => Json::parse(json_schema(schema, budget)?, budget),
            Self::JsonSchema(schema) => Ok(schema.clone()),
        }
    }

    /// The bytes of a call whose arguments are the JSON text `json`: a value of the schema, or the text itself when it
    /// is an object; what reading it holds is charged to `budget`.
    ///
    /// # Errors
    ///
    /// Why `json` is no value of the schema, or, for an input a JSON Schema describes, is not JSON or not an object.
    pub fn bytes_of(&self, json: &str, budget: &mut Budget) -> Result<Vec<u8>, JsonError> {
        if let Self::Schema(schema) = self {
            return from_json(schema, json, budget);
        }

        object_bytes(&JsonView::root(&read_json(json, budget)?))
    }

    /// The bytes of a call whose arguments are `value`, a part of `tree`: a value of the schema, or the value's JSON
    /// text, written compact, when it is an object.
    ///
    /// # Errors
    ///
    /// Why `value` is no value of the schema, or, for an input a JSON Schema describes, is not an object.
    pub fn bytes_of_value(&self, tree: &JsonTree<'_>, value: &JsonValue<'_>) -> Result<Vec<u8>, JsonError> {
        if let Self::Schema(schema) = self {
            return from_value(schema, tree, value);
        }

        object_bytes(&JsonView::new(tree, value))
    }
}

/// The text of `arguments`, for an input a JSON Schema describes, which its worker checks them against: refused when
/// it is not an object, as a call's arguments always are.
fn object_bytes(arguments: &JsonView<'_, '_>) -> Result<Vec<u8>, JsonError> {
    if arguments.members().is_none() {
        return Err(JsonError::from(JsonFault::Expected(JsonForm::Object)));
    }

    Ok(arguments.json().as_str().as_bytes().to_vec())
}

/// Whether `schema`, a JSON Schema offered as a tool's input, describes an object, as a call's arguments are: its root
/// is an object whose `type`, when it has one, is `"object"`. What reading it holds is charged to a budget sized for
/// its text.
///
/// # Errors
///
/// The reader's refusal, when the text takes more than its budget to read.
pub fn describes_an_object(schema: &Json) -> Result<bool, JsonError> {
    let text = schema.as_str();
    let tree = read_json(text, &mut Budget::for_json(text))?;
    let root = JsonView::root(&tree);
    let typed = root.field("type").map(|typed| typed.text());

    Ok(root.members().is_some() && matches!(typed, None | Some(Some("object"))))
}

#[cfg(test)]
mod tests {
    use super::{ToolInput, describes_an_object};
    use aethereal_data::{Budget, Json, JsonFault, JsonForm, Plain, Schema, SchemaNodes, from_bytes};

    #[derive(Debug, PartialEq, Eq, Plain)]
    #[kind(name = "test.tools.input.point")]
    struct Point {
        x: u32,
    }

    /// The JSON `text` states.
    fn json(text: &str) -> Json {
        let Ok(json) = Json::parse(text, &mut Budget::new(1 << 16)) else {
            panic!("the text is JSON: {text}");
        };

        json
    }

    /// An input a JSON Schema describes.
    fn raw() -> ToolInput {
        ToolInput::JsonSchema(json(r#"{"type":"object","properties":{"x":{"type":"integer"}}}"#))
    }

    #[test]
    fn a_schema_s_input_reads_its_arguments_into_bytes_of_its_schema() {
        // Catches a schema's input handed on as JSON text, which its worker would decode as garbage.
        let input = ToolInput::Schema(SchemaNodes::of(&Point::SHAPE));
        let Ok(bytes) = input.bytes_of(r#"{"x":7}"#, &mut Budget::new(1 << 16)) else {
            panic!("the arguments are a point");
        };

        assert_eq!(from_bytes::<Point>(&bytes, &mut Budget::new(1 << 16)), Ok(Point { x: 7 }));
        assert!(input.bytes_of(r#"{"y":7}"#, &mut Budget::new(1 << 16)).is_err());
    }

    #[test]
    fn a_json_schema_s_input_hands_on_an_object_as_its_text_and_refuses_anything_else() {
        // Catches an array or a scalar handed to a worker that reads an object, and the text rewritten other than
        // compacted.
        let input = raw();
        let read = input.bytes_of(r#"{ "x": 1, "free": [true] }"#, &mut Budget::new(1 << 16));

        assert_eq!(read.as_deref(), Ok(br#"{"free":[true],"x":1}"#.as_slice()));
        for refused in ["[1]", "1", "\"x\"", "null"] {
            let read = input.bytes_of(refused, &mut Budget::new(1 << 16));
            let fault = read.map_err(|error| error.fault());
            assert_eq!(fault, Err(JsonFault::Expected(JsonForm::Object)), "{refused}");
        }
        assert!(input.bytes_of("{", &mut Budget::new(1 << 16)).is_err());
    }

    #[test]
    fn the_json_schema_of_an_input_is_written_or_kept_as_given() {
        // Catches a JSON Schema given by a worker rewritten, or a schema's input listed without its JSON Schema.
        let given = raw();
        let written = ToolInput::Schema(SchemaNodes::of(&Point::SHAPE)).json_schema(&mut Budget::new(1 << 16));

        assert_eq!(given.json_schema(&mut Budget::new(1 << 16)).ok().as_ref(), given.as_raw());
        assert!(written.is_ok_and(|written| written.as_str().contains("\"x\"")));
    }

    #[test]
    fn only_a_json_schema_of_an_object_describes_one() {
        // Catches a schema of a scalar or an array taken, whose tool could never be called with an object's arguments.
        for (text, expected) in [
            (r#"{"type":"object"}"#, true),
            (r#"{"properties":{}}"#, true),
            ("{}", true),
            (r#"{"type":"string"}"#, false),
            (r#"{"type":["object","null"]}"#, false),
            ("[]", false),
            ("true", false),
        ] {
            assert_eq!(describes_an_object(&json(text)), Ok(expected), "{text}");
        }
    }

    impl ToolInput {
        /// The JSON Schema given, for an input a JSON Schema describes.
        const fn as_raw(&self) -> Option<&Json> {
            match self {
                Self::JsonSchema(schema) => Some(schema),
                Self::Schema(_) => None,
            }
        }
    }
}
