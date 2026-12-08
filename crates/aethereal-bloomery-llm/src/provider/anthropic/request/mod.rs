//! A turn written as a Messages API request: a `POST` of its body as JSON, deterministic for a turn and its media, so
//! the same turn is the same bytes and a prompt's prefix stays the same from turn to turn (ADR-0069, §7).

mod messages;
mod options;
#[cfg(test)]
mod tests;

use super::error::Unsendable;
use super::media::Media;
use super::wire::Millis;
use super::{DEFAULT_HOST, DEFAULT_PATH, DEFAULT_PORT};
use crate::{CachePolicy, LlmTurnInput, ReasoningEffort, ThinkingConfig, ToolChoice};
use aethereal_bloomery_effects::https::{HttpsHeader, HttpsMethod, HttpsRequest};
use aethereal_data::{JsonObject, Str, text};
use alloc::vec::Vec;
use options::Options;

pub use options::TURN_FIELDS;

/// The longest a retention the API's `5m` tier keeps, in seconds: a longer one asks for `1h`.
const FIVE_MINUTES_SECONDS: u32 = 300;

/// The request `input` is sent as, its attachments' bytes from `media`.
///
/// # Errors
///
/// What makes the turn unsendable: an attachment of a type the API does not take or not in `media`, and provider
/// options that do not fit.
pub fn encode(input: &LlmTurnInput, media: &Media) -> Result<HttpsRequest, Unsendable> {
    let options = Options::read(input.provider_options.as_ref())?;
    let body = body(input, media, &options)?;
    let endpoint = input.endpoint.as_ref();
    let host = endpoint.map_or_else(|| Str::from_static(DEFAULT_HOST), |endpoint| endpoint.host.clone());
    let port = endpoint.map_or(DEFAULT_PORT, |endpoint| endpoint.port);
    let path = endpoint.and_then(|endpoint| endpoint.path.clone()).unwrap_or_else(|| Str::from_static(DEFAULT_PATH));
    let mut request = HttpsRequest::new(HttpsMethod::Post, host, path)
        .at_port(port)
        .with_header(HttpsHeader::new(text!("content-type"), text!("application/json")))
        .with_header(HttpsHeader::new(text!("anthropic-version"), options.version))
        .with_body(body);
    if let Some(beta) = options.beta {
        request = request.with_header(HttpsHeader::new(text!("anthropic-beta"), beta));
    }
    if let Some(auth) = &input.auth {
        request = request.with_auth(auth.clone());
    }

    Ok(request)
}

/// The `cache_control` a breakpoint holds under `policy`: none when it asks for no caching.
const fn cache_control(policy: CachePolicy) -> Option<&'static str> {
    match policy {
        CachePolicy::Off => None,
        CachePolicy::ProviderDefault => Some(r#"{"type":"ephemeral"}"#),
        CachePolicy::Retain { ttl_seconds } if ttl_seconds <= FIVE_MINUTES_SECONDS => {
            Some(r#"{"type":"ephemeral","ttl":"5m"}"#)
        }
        CachePolicy::Retain { .. } => Some(r#"{"type":"ephemeral","ttl":"1h"}"#),
    }
}

/// The API's effort level for `effort`: a tier it does not have is its nearest.
const fn effort_level(effort: ReasoningEffort) -> &'static str {
    match effort {
        ReasoningEffort::Minimal | ReasoningEffort::Low => "low",
        ReasoningEffort::Medium => "medium",
        ReasoningEffort::High => "high",
        ReasoningEffort::Max => "max",
    }
}

/// The request's body: the turn as JSON, its members in a fixed order, then the options passed on.
fn body(input: &LlmTurnInput, media: &Media, options: &Options) -> Result<Vec<u8>, Unsendable> {
    let cache = cache_control(input.cache_policy);

    JsonObject::try_build_bytes(|body| {
        body.text("model", &input.model).number("max_tokens", input.max_tokens);

        // The system prompt and the tools hold the prefix every turn shares, so each ends at a breakpoint.
        if !input.system.is_empty() {
            body.array("system", |system| {
                system.object(|text| {
                    text.text("type", "text").text("text", &input.system);
                    if let Some(control) = cache {
                        text.raw("cache_control", control);
                    }
                });
            });
        }

        if !input.tools.is_empty() {
            let last = input.tools.len() - 1;
            body.array("tools", |tools| {
                for (at, tool) in input.tools.iter().enumerate() {
                    tools.object(|declared| {
                        declared
                            .text("name", &tool.name)
                            .text("description", &tool.description)
                            .json("input_schema", &tool.input_schema);
                        if let Some(control) = cache.filter(|_| at == last) {
                            declared.raw("cache_control", control);
                        }
                    });
                }
            });
            let (choice, named) = match &input.tool_choice {
                ToolChoice::Auto => ("auto", None),
                ToolChoice::Any => ("any", None),
                ToolChoice::None => ("none", None),
                ToolChoice::Required(name) => ("tool", Some(name)),
            };
            body.object("tool_choice", |object| {
                object.text("type", choice);
                if let Some(name) = named {
                    object.text("name", name);
                }
            });
        }

        let breakpoint = cache.and_then(|control| Some((messages::breakpoint(&input.messages)?, control)));
        body.try_array("messages", |array| messages::write(&input.messages, breakpoint, media, array))?;

        match input.thinking {
            ThinkingConfig::Off => {}
            ThinkingConfig::Budget { budget_tokens } => {
                body.object("thinking", |thinking| {
                    thinking.text("type", "enabled").number("budget_tokens", budget_tokens);
                });
            }
            ThinkingConfig::Effort(_) => {
                body.raw("thinking", r#"{"type":"adaptive"}"#);
            }
        }

        // Effort and a structured answer's format share one `output_config`.
        let effort = match input.thinking {
            ThinkingConfig::Effort(effort) => Some(effort_level(effort)),
            ThinkingConfig::Off | ThinkingConfig::Budget { .. } => None,
        };
        let has_effort = effort.is_some();
        let has_schema = input.output_schema.is_some();
        if has_effort || has_schema {
            body.object("output_config", |config| {
                if let Some(effort) = effort {
                    config.text("effort", effort);
                }
                if let Some(schema) = &input.output_schema {
                    config.object("format", |format| {
                        format.text("type", "json_schema").json("schema", schema);
                    });
                }
            });
        }

        // The API refuses sampling parameters beside reasoning, so they are sent only with none.
        if input.thinking == ThinkingConfig::Off {
            if let Some(temperature) = input.sampling.temperature_millis {
                body.number("temperature", Millis(temperature));
            }
            if let Some(top_p) = input.sampling.top_p_millis {
                body.number("top_p", Millis(top_p));
            }
        }

        if !input.sampling.stop_sequences.is_empty() {
            body.array("stop_sequences", |stops| {
                for stop in &input.sampling.stop_sequences {
                    stops.text(stop);
                }
            });
        }

        for (name, json) in &options.passed {
            body.json(name, json);
        }

        Ok(())
    })
}
