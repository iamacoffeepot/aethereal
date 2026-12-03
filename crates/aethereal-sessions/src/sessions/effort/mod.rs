//! How hard Claude Code works at each turn of a session (ADR-0057): the levels its `--effort` takes.

#[cfg(test)]
mod tests;

use aethereal_data::Plain;
use core::error::Error;
use core::fmt;
use core::str::FromStr;

/// The effort Claude Code spends on each turn, given to it as `--effort`: one of the levels it takes, so nothing else is
/// ever passed. A flag's value spells it as Claude Code does, `xhigh`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.sessions.effort")]
pub enum Effort {
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl Effort {
    /// Every level, least first.
    pub const ALL: [Self; 5] = [Self::Low, Self::Medium, Self::High, Self::Xhigh, Self::Max];

    /// The level as Claude Code's `--effort` takes it: `low`, `medium`, `high`, `xhigh`, or `max`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Xhigh => "xhigh",
            Self::Max => "max",
        }
    }
}

impl fmt::Display for Effort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Effort {
    type Err = Uneffortful;

    /// The level `text` names, as Claude Code spells it.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL.into_iter().find(|effort| effort.as_str() == text).ok_or_else(|| Uneffortful { text: text.into() })
    }
}

/// Why a level of effort was refused: `text` names none Claude Code takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Uneffortful {
    /// The text as it was written.
    pub text: String,
}

impl fmt::Display for Uneffortful {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "`{}` names no effort: `low`, `medium`, `high`, `xhigh`, or `max`", self.text)
    }
}

impl Error for Uneffortful {}
