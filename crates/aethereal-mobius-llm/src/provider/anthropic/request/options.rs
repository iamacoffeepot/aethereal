//! The provider's own options (`LlmTurnInput::provider_options`), as the Messages API takes them: an object whose
//! `anthropic_version` and `anthropic_beta` set the request's headers, and whose other members are written into the
//! request's body as they are.

use super::super::error::Unsendable;
use super::super::wire::budget_for;
use crate::provider::anthropic::DEFAULT_VERSION;
use aethereal_data::{Json, JsonValue, Str, read_json, text};
use alloc::vec::Vec;
use core::fmt;

/// The members of the body the turn itself writes, which the options may not set: those it may leave out on a turn
/// (`system`, `tools`, sampling under reasoning) among them, and `stream`, since the program reads one response whole.
pub const TURN_FIELDS: &[&str] = &[
    "max_tokens",
    "messages",
    "model",
    "output_config",
    "stop_sequences",
    "stream",
    "system",
    "temperature",
    "thinking",
    "tool_choice",
    "tools",
    "top_p",
];

/// The option naming the `anthropic-version` header's value.
const VERSION_OPTION: &str = "anthropic_version";

/// The option naming the `anthropic-beta` header's value: a string, or an array of strings joined by commas.
const BETA_OPTION: &str = "anthropic_beta";

/// The provider's options, read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// The `anthropic-version` header's value.
    pub version: Str,
    /// The `anthropic-beta` header's value, when the options set one.
    pub beta: Option<Str>,
    /// The members written into the body as they are, in the order of their names.
    pub passed: Vec<(Str, Json)>,
}

impl Options {
    /// The options `json` states, or the defaults when there are none.
    ///
    /// # Errors
    ///
    /// [`Unsendable::Options`] when `json` is not an object, sets a member [`TURN_FIELDS`] names, or sets a header to
    /// what is not a string, or an array of strings.
    pub fn read(json: Option<&Json>) -> Result<Self, Unsendable> {
        let mut options = Self { version: Str::from_static(DEFAULT_VERSION), beta: None, passed: Vec::new() };
        let Some(json) = json else {
            return Ok(options);
        };

        let refused = |detail: Str| Unsendable::Options(detail);
        let tree =
            read_json(json.as_str(), &mut budget_for(json.as_str())).map_err(|error| refused(text!("{error}")))?;
        let JsonValue::Object(root) = tree.root() else {
            return Err(refused(text!("they are not a JSON object")));
        };
        for member in tree.members(*root) {
            let name = member.name.as_str();
            match (name, &member.value) {
                (VERSION_OPTION, JsonValue::String(version)) => options.version = Str::copy_str(version),
                (BETA_OPTION, JsonValue::String(beta)) => options.beta = Some(Str::copy_str(beta)),
                (BETA_OPTION, JsonValue::Array(span)) => {
                    let betas: Option<Vec<&str>> = tree
                        .elements(*span)
                        .iter()
                        .map(|element| match element {
                            JsonValue::String(beta) => Some(beta.as_str()),
                            _ => None,
                        })
                        .collect();
                    let betas = betas.ok_or_else(|| refused(text!("`{BETA_OPTION}` holds what is not a string")))?;
                    options.beta = Some(Str::from_args(format_args!("{}", Joined(&betas))));
                }
                (VERSION_OPTION | BETA_OPTION, _) => return Err(refused(text!("`{name}` is not a string"))),
                _ if TURN_FIELDS.contains(&name) => return Err(refused(text!("`{name}` is the turn's own"))),
                _ => options.passed.push((Str::copy_str(name), Json::of_value(&tree, &member.value))),
            }
        }

        Ok(options)
    }
}

/// Betas written as the `anthropic-beta` header lists them: joined by commas.
struct Joined<'betas>(&'betas [&'betas str]);

impl fmt::Display for Joined<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (at, beta) in self.0.iter().enumerate() {
            if at > 0 {
                f.write_str(",")?;
            }
            f.write_str(beta)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_data::Budget;

    /// The options `text` states.
    fn options(text: &str) -> Result<Options, Unsendable> {
        let Ok(json) = Json::parse(text, &mut Budget::new(1 << 12)) else {
            panic!("{text} is JSON");
        };
        Options::read(Some(&json))
    }

    #[test]
    fn headers_are_read_and_other_members_passed_on() {
        // Catches the version or betas written into the body as members the API refuses, betas joined with spaces,
        // and a passed member rewritten or lost.
        let Ok(read) = options(
            r#"{"anthropic_beta":["a-1","b-2"],"top_k":5,"anthropic_version":"2099-01-01","metadata":{"user_id":"u"}}"#,
        ) else {
            panic!("the options read");
        };
        assert_eq!(read.version, "2099-01-01");
        assert_eq!(read.beta.as_deref(), Some("a-1,b-2"));
        let passed: Vec<(&str, &str)> = read.passed.iter().map(|(name, json)| (name.as_str(), json.as_str())).collect();
        assert_eq!(passed, [("metadata", r#"{"user_id":"u"}"#), ("top_k", "5")]);
        assert_eq!(Options::read(None).map(|read| read.version), Ok(Str::from_static(DEFAULT_VERSION)));
    }

    #[test]
    fn options_that_would_rewrite_the_turn_are_refused() {
        // Catches options that replace the turn's model or messages, turn on streaming the program cannot read, or
        // set a header to a number, each sent on rather than refused.
        for text in [
            r#"{"model":"other"}"#,
            r#"{"messages":[]}"#,
            r#"{"stream":true}"#,
            r#"{"temperature":0.2}"#,
            r#"{"anthropic_version":1}"#,
            r#"{"anthropic_beta":["a",2]}"#,
            "[1]",
        ] {
            assert!(matches!(options(text), Err(Unsendable::Options(_))), "{text}");
        }
    }
}
