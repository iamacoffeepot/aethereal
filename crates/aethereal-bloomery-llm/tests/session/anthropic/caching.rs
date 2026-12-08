//! Caching through the API: each retention's breakpoints, and the usage the API reports read into the session's cache
//! metrics.

use super::{body, engine, message, open};
use crate::prompt;
use aethereal_bloomery_llm::{CachePolicy, SessionAnswer, SessionQuery, TokenUsage};
use aethereal_substrate::harness::Unheard;

#[test]
fn each_retention_places_its_breakpoints_and_usage_feeds_the_cache_ratio() -> Result<(), Unheard> {
    // Catches a retention asked at the wrong tier, breakpoints left off the system prompt, the tools, or the prompt,
    // breakpoints sent when caching is off, and the API's cache reads and writes lost on the way to the metrics.
    let mut engine = engine()?;
    let usage =
        r#"{"input_tokens":150,"cache_read_input_tokens":300,"cache_creation_input_tokens":50,"output_tokens":9}"#;
    for (name, policy, control, breakpoints) in [
        ("off", CachePolicy::Off, r#""cache_control""#, 0),
        ("default", CachePolicy::ProviderDefault, r#""cache_control":{"type":"ephemeral"}"#, 3),
        ("five", CachePolicy::Retain { ttl_seconds: 300 }, r#""cache_control":{"type":"ephemeral","ttl":"5m"}"#, 3),
        ("hour", CachePolicy::Retain { ttl_seconds: 3600 }, r#""cache_control":{"type":"ephemeral","ttl":"1h"}"#, 3),
    ] {
        open(&mut engine, name, &[], |builder| {
            builder.cache_policy(policy);
        })?;
        engine.seed(&[prompt(name, "Hello.")])?;
        let (_, request) = engine.serve(&message(r#"{"type":"text","text":"Hi."}"#, "end_turn", usage))?;
        let sent = body(&request);
        assert_eq!(sent.matches(control).count(), breakpoints, "{name}: {sent}");
        assert_eq!(sent.matches("cache_control").count(), breakpoints, "{name}: {sent}");
        if breakpoints > 0 {
            assert!(sent.contains(&format!(r#""text":"You keep a workspace of text files.",{control}"#)), "{sent}");
            assert!(sent.contains(&format!(r#""text":"Hello.",{control}"#)), "{sent}");
        }

        let SessionAnswer::Metrics(metrics) = engine.ask(&SessionQuery::Metrics(crate::session_id(name)))? else {
            panic!("the session {name} answers its metrics");
        };
        let expected = TokenUsage {
            uncached_input_tokens: 150,
            cache_read_input_tokens: 300,
            cache_creation_input_tokens: 50,
            output_tokens: 9,
            thinking_tokens: 0,
        };
        assert_eq!(metrics.last_turn_usage, Some(expected), "{name}");
        assert_eq!(metrics.cache_hit_ratio_millis, Some(600), "{name}");
    }

    Ok(())
}
