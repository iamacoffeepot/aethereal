use super::AcpSessions;
use aethereal_data::KindId;

#[test]
fn the_root_s_kind_is_the_same_with_and_without_host() {
    // Catches a field of the root's state gated on a feature, or a second struct named for it in a build without
    // `host`: a guest that lists `AcpSessions` in its `depends` would name a kind its host has none of, and be refused.
    // Tripwire: the id of the root's name and its state's layout, the same with and without `host`.
    assert_eq!(u64::from_le_bytes(KindId::of::<AcpSessions>().plain_bytes()), 0xab92_9659_3a0a_202a);
}

#[test]
fn tracker_prefers_single_call_context_tokens_over_cumulative_usage_and_unbinds_on_compaction() {
    // Catches `Tracker::fold` over-counting multi-tool turns from cumulative `AcpUsage` cache reads instead of the
    // final model call's `context_tokens`, and verifies `SessionCompacted` unbinds the external provider session.
    use crate::tracker::{Folded, Tracker};
    use crate::{AcpTurnTelemetry, ConfiguredThoughtLevel};
    use aethereal_acp::protocol::AcpUsage;
    use aethereal_bloomery_journal::{Cause, Entry, Seq};
    use aethereal_bloomery_llm::{
        AcpDriver, AcpSessionBound, AgentProfileName, ExternalSessionId, SessionCompacted, SessionDriver, SessionId,
        SessionOpened,
    };
    use aethereal_data::{Kind, Plain, Str, text, to_bytes};
    use std::collections::BTreeMap;

    fn make_entry<E: Kind + Plain>(seq: u64, ev: &E) -> Entry {
        Entry {
            seq: Seq::new(seq),
            cause: Cause::Seed,
            recorded_at_millis: 0,
            kind_id: KindId::of::<E>(),
            kind_key: E::KEY,
            payload: to_bytes(ev).expect("encode event"),
            citations: Vec::new(),
        }
    }

    let session = SessionId::parse("agent-1-g1").expect("session id");
    let mut tracker = Tracker::default();
    let opened = SessionOpened {
        session: session.clone(),
        driver: SessionDriver::Acp(AcpDriver {
            agent: AgentProfileName::parse("claude").expect("profile"),
            model: None,
            mode: None,
            external_session_id: None,
        }),
        system: Str::empty(),
        slots: BTreeMap::new(),
        tools: Vec::new(),
        max_tool_result_bytes: 0,
    };
    assert_eq!(tracker.fold(&make_entry(1, &opened)), Folded::Opened { session: session.clone() });

    let bound = AcpSessionBound {
        session: session.clone(),
        external_session_id: ExternalSessionId::parse("claude-ext-1").expect("ext"),
    };
    assert_eq!(tracker.fold(&make_entry(2, &bound)), Folded::Nothing);
    assert!(tracker.session(&session).and_then(|t| t.external_session_id()).is_some());

    // Multi-tool turn: cumulative `usage` exceeds 150k cache reads, while final call `context_tokens` is 32_940.
    let multi_tool = AcpTurnTelemetry {
        session: session.clone(),
        agent: text!("claude"),
        model: None,
        mode: None,
        thought_level: ConfiguredThoughtLevel::ProviderDefault,
        setup_millis: 10,
        prompt_millis: 200,
        first_event_millis: None,
        first_thought_millis: None,
        first_message_millis: None,
        thought_chunks: 0,
        thought_bytes: 0,
        message_chunks: 1,
        message_bytes: 12,
        permission_requests: 0,
        permission_denials: 0,
        observed_tools: Vec::new(),
        usage: Some(AcpUsage {
            input_tokens: 295,
            output_tokens: 1_500,
            cached_read_tokens: 149_700,
            cached_write_tokens: 6_650,
            thought_tokens: 0,
            total_tokens: 158_145,
        }),
        context_tokens: 32_940,
        context_limit_tokens: 1_000_000,
    };
    assert_eq!(
        tracker.fold(&make_entry(3, &multi_tool)),
        Folded::TurnTelemetry { session: session.clone(), context_tokens: 32_940, context_limit_tokens: 1_000_000 }
    );

    // Fallback provider reporting only per-turn `usage` (`context_tokens == 0`) computes context from `usage`.
    let fallback = AcpTurnTelemetry {
        context_tokens: 0,
        usage: Some(AcpUsage {
            input_tokens: 1_000,
            output_tokens: 500,
            cached_read_tokens: 4_000,
            cached_write_tokens: 200,
            thought_tokens: 0,
            total_tokens: 5_700,
        }),
        ..multi_tool
    };
    assert_eq!(
        tracker.fold(&make_entry(4, &fallback)),
        Folded::TurnTelemetry { session: session.clone(), context_tokens: 5_700, context_limit_tokens: 1_000_000 }
    );

    // SessionCompacted emits Folded::SessionCompacted without cold-wiping an in-place compacted external session.
    let compacted =
        SessionCompacted { session: session.clone(), summary_messages: Vec::new(), through_seq: Seq::new(4) };
    assert_eq!(tracker.fold(&make_entry(5, &compacted)), Folded::SessionCompacted { session: session.clone() });
    assert!(tracker.session(&session).and_then(|t| t.external_session_id()).is_some());
}
