//! Declarative `swarm.toml` manifest parser and validator (behind the `manifest` feature, Bloomery ADR-0006).

use crate::blueprints::{SwarmBlueprint, atelier, council, crystallize, foundry};
use crate::graph::{GraphValidationError, OracleRef, PausePolicy, SwarmGraph, SwarmLimits};
use aethereal_data::{Str, text};
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;

/// Default filename for a project's declarative swarm specification beside `bloom.toml`.
pub const SWARM_TOML_NAME: &str = "swarm.toml";

/// Parsed `swarm.toml` project swarm declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwarmManifest {
    /// Starter blueprint (`foundry`, `atelier`, `crystallize`, `council`).
    pub blueprint: SwarmBlueprint,
    /// Target crate, asset lane, or subsystem inside this isolated project.
    pub target: Str,
    /// Locked oracle labels attached before turn 1.
    pub oracles: Vec<OracleRef>,
    /// Human interruption policy (`never`, `taste_fork`, `every_round`).
    pub pause_policy: PausePolicy,
    /// Hard stability limits.
    pub limits: SwarmLimits,
}

/// Why parsing or converting a `swarm.toml` manifest failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwarmManifestError {
    /// TOML syntax failure.
    Toml(Str),
    /// Missing required field.
    MissingField(&'static str),
    /// Field had an unexpected type or invalid enum slug.
    InvalidField {
        /// Field name.
        field: &'static str,
        /// Explanation.
        detail: Str,
    },
    /// Resulting graph failed structural validation.
    InvalidGraph(GraphValidationError),
}

impl fmt::Display for SwarmManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Toml(why) => write!(f, "invalid {SWARM_TOML_NAME}: {}", why.as_str()),
            Self::MissingField(field) => write!(f, "{SWARM_TOML_NAME} missing required field `{field}`"),
            Self::InvalidField { field, detail } => {
                write!(f, "{SWARM_TOML_NAME} invalid `{field}`: {}", detail.as_str())
            }
            Self::InvalidGraph(why) => write!(f, "{SWARM_TOML_NAME} graph invalid: {why}"),
        }
    }
}

impl Error for SwarmManifestError {}

impl SwarmManifest {
    /// Builds and validates a starter [`SwarmGraph`] from this manifest.
    pub fn into_graph(self) -> Result<SwarmGraph, SwarmManifestError> {
        let mut graph = match self.blueprint {
            SwarmBlueprint::Foundry | SwarmBlueprint::Custom => foundry(self.target, self.oracles),
            SwarmBlueprint::Atelier => atelier(self.target, self.oracles),
            SwarmBlueprint::Crystallize => crystallize(self.target, self.oracles),
            SwarmBlueprint::Council => council(self.oracles),
        };
        graph.limits = self.limits;
        graph.pause_policy = self.pause_policy;
        graph.validate().map_err(SwarmManifestError::InvalidGraph)?;
        Ok(graph)
    }
}

/// Parses a `swarm.toml` document into a validated [`SwarmManifest`].
pub fn parse_swarm_toml(input: &str) -> Result<SwarmManifest, SwarmManifestError> {
    let table: toml::Table = input.parse().map_err(|error| SwarmManifestError::Toml(text!("{error}")))?;

    let blueprint_raw =
        table.get("blueprint").and_then(toml::Value::as_str).ok_or(SwarmManifestError::MissingField("blueprint"))?;
    let blueprint = SwarmBlueprint::parse(blueprint_raw).ok_or_else(|| SwarmManifestError::InvalidField {
        field: "blueprint",
        detail: text!("expected foundry, atelier, crystallize, council, or custom"),
    })?;

    let target = table.get("target").and_then(toml::Value::as_str).map_or(Str::from_static(""), Str::copy_str);
    if blueprint != SwarmBlueprint::Council && target.trim().is_empty() {
        return Err(SwarmManifestError::MissingField("target"));
    }

    let mut oracles = Vec::new();
    if let Some(value) = table.get("oracle") {
        let Some(items) = value.as_array() else {
            return Err(SwarmManifestError::InvalidField {
                field: "oracle",
                detail: text!("expected array of strings"),
            });
        };
        for item in items {
            let Some(label) = item.as_str() else {
                return Err(SwarmManifestError::InvalidField {
                    field: "oracle",
                    detail: text!("every oracle entry must be a string"),
                });
            };
            if !label.trim().is_empty() {
                oracles.push(OracleRef::labeled(Str::copy_str(label.trim())));
            }
        }
    }

    let pause_policy = match table.get("pause_on").and_then(toml::Value::as_str) {
        None | Some("taste_fork") => PausePolicy::TasteForkOnly,
        Some("never") => PausePolicy::Never,
        Some("every_round") => PausePolicy::EveryRound,
        Some(_) => {
            return Err(SwarmManifestError::InvalidField {
                field: "pause_on",
                detail: text!("expected never, taste_fork, or every_round"),
            });
        }
    };

    let mut limits = SwarmLimits::default();
    if let Some(value) = table.get("limits") {
        let Some(limits_table) = value.as_table() else {
            return Err(SwarmManifestError::InvalidField { field: "limits", detail: text!("expected [limits] table") });
        };
        parse_limits(limits_table, &mut limits)?;
    }

    Ok(SwarmManifest { blueprint, target, oracles, pause_policy, limits })
}

fn parse_limits(table: &toml::Table, limits: &mut SwarmLimits) -> Result<(), SwarmManifestError> {
    if let Some(raw) = table.get("max_concurrent_sessions") {
        limits.max_concurrent_sessions = parse_u8(raw, "limits.max_concurrent_sessions")?;
    }
    if let Some(raw) = table.get("max_rework_rounds") {
        limits.max_rework_rounds = parse_u16(raw, "limits.max_rework_rounds")?;
    }
    if let Some(raw) = table.get("max_turns") {
        limits.max_turns = parse_u32(raw, "limits.max_turns")?;
    }
    if let Some(raw) = table.get("turn_timeout_millis") {
        limits.turn_timeout_millis = parse_u64(raw, "limits.turn_timeout_millis")?;
    }
    if let Some(raw) = table.get("watcher_cooldown_millis") {
        limits.watcher_cooldown_millis = parse_u64(raw, "limits.watcher_cooldown_millis")?;
    }
    Ok(())
}

fn parse_u8(value: &toml::Value, field: &'static str) -> Result<u8, SwarmManifestError> {
    let number = value
        .as_integer()
        .ok_or_else(|| SwarmManifestError::InvalidField { field, detail: text!("expected positive integer") })?;
    u8::try_from(number)
        .map_err(|_| SwarmManifestError::InvalidField { field, detail: text!("integer out of u8 range") })
}

fn parse_u16(value: &toml::Value, field: &'static str) -> Result<u16, SwarmManifestError> {
    let number = value
        .as_integer()
        .ok_or_else(|| SwarmManifestError::InvalidField { field, detail: text!("expected non-negative integer") })?;
    u16::try_from(number)
        .map_err(|_| SwarmManifestError::InvalidField { field, detail: text!("integer out of u16 range") })
}

fn parse_u32(value: &toml::Value, field: &'static str) -> Result<u32, SwarmManifestError> {
    let number = value
        .as_integer()
        .ok_or_else(|| SwarmManifestError::InvalidField { field, detail: text!("expected positive integer") })?;
    u32::try_from(number)
        .map_err(|_| SwarmManifestError::InvalidField { field, detail: text!("integer out of u32 range") })
}

fn parse_u64(value: &toml::Value, field: &'static str) -> Result<u64, SwarmManifestError> {
    let number = value
        .as_integer()
        .ok_or_else(|| SwarmManifestError::InvalidField { field, detail: text!("expected non-negative integer") })?;
    u64::try_from(number)
        .map_err(|_| SwarmManifestError::InvalidField { field, detail: text!("integer out of u64 range") })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_atelier_swarm_toml_and_builds_validated_graph() {
        let toml_text = r#"
blueprint = "atelier"
target = "assets/character-a"
oracle = ["canon/character-a.md", "max_triangles = 260000"]
pause_on = "every_round"

[limits]
max_concurrent_sessions = 2
max_rework_rounds = 3
max_turns = 24
turn_timeout_millis = 900000
watcher_cooldown_millis = 300000
"#;
        let manifest = parse_swarm_toml(toml_text).expect("valid swarm.toml must parse");
        assert_eq!(manifest.blueprint, SwarmBlueprint::Atelier);
        assert_eq!(manifest.pause_policy, PausePolicy::EveryRound);
        assert_eq!(manifest.oracles.len(), 2);
        assert_eq!(manifest.limits.max_concurrent_sessions, 2);

        let graph = manifest.into_graph().expect("valid manifest must produce valid graph");
        assert_eq!(graph.limits.max_rework_rounds, 3);
        assert_eq!(graph.pause_policy, PausePolicy::EveryRound);
    }

    #[test]
    fn rejects_zero_concurrency_limit_and_unknown_blueprint() {
        let bad_blueprint = "blueprint = \"wizard\"\ntarget = \"src\"\n";
        assert!(matches!(
            parse_swarm_toml(bad_blueprint),
            Err(SwarmManifestError::InvalidField { field: "blueprint", .. })
        ));

        let zero_limit = "blueprint = \"foundry\"\ntarget = \"crates/foo\"\n[limits]\nmax_concurrent_sessions = 0\n";
        let manifest = parse_swarm_toml(zero_limit).expect("parses before graph validation");
        assert!(matches!(
            manifest.into_graph(),
            Err(SwarmManifestError::InvalidGraph(GraphValidationError::ZeroLimit))
        ));
    }
}
