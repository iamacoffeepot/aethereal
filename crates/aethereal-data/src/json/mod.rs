//! Plain data as JSON text, from a schema and bytes (ADR-0007).
//!
//! The text is a view of the bytes of ADR-0002 for people and tools;
//! mail between actors stays bytes. Each shape has one JSON form,
//! 64-bit integers are written as strings, and both walks follow the schema.

mod build;
mod compact;
mod error;
pub mod escape;
mod float;
mod from_json;
mod hex;
mod integer;
mod key;
pub mod layout;
mod pretty;
pub mod reader;
#[cfg(test)]
pub mod rows;
mod schema;
mod text;
mod to_json;
pub mod tree;
mod view;

pub use build::{JsonArray, JsonObject};
pub use error::{JsonError, JsonFault, JsonForm, JsonPath, JsonStep, TextFault};
pub use float::{validate_text as validate_json_float, write_text as write_json_float};
pub use from_json::{from_json, from_value, from_value_at};
pub use hex::{read as read_hex, write as write_hex};
pub use integer::{parse_text as parse_json_integer, write_text as write_json_integer};
pub use key::{KeyShape as JsonKeyShape, shape as json_key_shape, validate_name as validate_json_key};
pub use layout::{At as JsonAt, Layout as JsonLayout};
pub use pretty::to_json_pretty;
pub use schema::{is_object, json_schema, json_schema_at};
pub use text::Json;
pub use to_json::{to_json, to_json_at};
pub use view::JsonView;
