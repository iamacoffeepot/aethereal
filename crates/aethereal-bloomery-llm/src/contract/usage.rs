//! What a turn reports beside its message: why it stopped, and the tokens it spent (ADR-0069, §3, §7).

use aethereal_data::Plain;

/// Why the model stopped writing its message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.stop_reason")]
pub enum StopReason {
    /// It finished its answer.
    EndTurn,
    /// It called tools, and waits for their results.
    ToolUse,
    /// It reached the most tokens the turn allows.
    MaxTokens,
    /// It refused.
    Refusal,
}

/// One turn's tokens, normalized across providers.
///
/// The prompt's tokens are always `uncached_input_tokens + cache_read_input_tokens + cache_creation_input_tokens`,
/// whether a vendor's API reports the uncached or the total input on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "bloomery.llm.token_usage")]
pub struct TokenUsage {
    /// Prompt tokens neither read from nor written to the cache.
    pub uncached_input_tokens: u64,
    /// Prompt tokens read from the cache.
    pub cache_read_input_tokens: u64,
    /// Prompt tokens written to the cache.
    pub cache_creation_input_tokens: u64,
    /// Tokens the model wrote, its reasoning included.
    pub output_tokens: u64,
    /// Of the tokens written, those of reasoning, where the provider reports them apart.
    pub thinking_tokens: u64,
}

impl TokenUsage {
    /// The prompt's tokens, cached and not, saturating at `u64::MAX`.
    #[must_use]
    pub const fn total_input_tokens(&self) -> u64 {
        self.uncached_input_tokens
            .saturating_add(self.cache_read_input_tokens)
            .saturating_add(self.cache_creation_input_tokens)
    }

    /// The tokens of this and `other` together, each count saturating: a session's running total.
    #[must_use]
    pub const fn saturating_add(self, other: Self) -> Self {
        Self {
            uncached_input_tokens: self.uncached_input_tokens.saturating_add(other.uncached_input_tokens),
            cache_read_input_tokens: self.cache_read_input_tokens.saturating_add(other.cache_read_input_tokens),
            cache_creation_input_tokens: self
                .cache_creation_input_tokens
                .saturating_add(other.cache_creation_input_tokens),
            output_tokens: self.output_tokens.saturating_add(other.output_tokens),
            thinking_tokens: self.thinking_tokens.saturating_add(other.thinking_tokens),
        }
    }

    /// The share of the prompt's tokens read from the cache, in thousandths, rounded down: none for a prompt of no
    /// tokens, which has no share.
    #[must_use]
    pub fn cache_hit_ratio_millis(&self) -> Option<u16> {
        let total = u128::from(self.total_input_tokens());
        if total == 0 {
            return None;
        }

        // The read tokens are at most the total, so the share is at most a thousand.
        let read = u128::from(self.cache_read_input_tokens).min(total);

        u16::try_from(read * 1000 / total).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prompt_is_every_input_count_and_saturates() {
        // Catches a total that leaves out cache writes or reads, and one that wraps on a session's running sum.
        let usage = TokenUsage {
            uncached_input_tokens: 10,
            cache_read_input_tokens: 70,
            cache_creation_input_tokens: 20,
            output_tokens: 5,
            thinking_tokens: 2,
        };
        assert_eq!(usage.total_input_tokens(), 100);
        let huge = TokenUsage { uncached_input_tokens: u64::MAX, cache_read_input_tokens: 1, ..usage };
        assert_eq!(huge.total_input_tokens(), u64::MAX);
        assert_eq!(huge.saturating_add(huge).cache_read_input_tokens, 2);
        assert_eq!(huge.saturating_add(huge).uncached_input_tokens, u64::MAX);
    }

    #[test]
    fn the_cache_hit_ratio_is_reads_over_the_whole_prompt() {
        // Catches a ratio over the uncached tokens alone, one that overflows on large counts, and a division by zero
        // on an empty prompt.
        let usage = TokenUsage {
            uncached_input_tokens: 10,
            cache_read_input_tokens: 70,
            cache_creation_input_tokens: 20,
            ..TokenUsage::default()
        };
        assert_eq!(usage.cache_hit_ratio_millis(), Some(700));
        let all = TokenUsage { cache_read_input_tokens: u64::MAX, ..TokenUsage::default() };
        assert_eq!(all.cache_hit_ratio_millis(), Some(1000));
        assert_eq!(TokenUsage::default().cache_hit_ratio_millis(), None);
    }
}
