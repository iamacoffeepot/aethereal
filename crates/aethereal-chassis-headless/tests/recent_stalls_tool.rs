//! `recent_stalls` over a bare engine whose turns take as long as the test says: verifies multi-hop causal chain
//! capture, exact actor paths and mail kind names, `order: Slowest` ranking, `detail: Summary` vs `Full`, and `most` /
//! `min_millis` filtering via `Call`.

use aethereal_actor::{Answered, Fault, ProtocolRef, Turn, actor, path};
use aethereal_data::{Budget, Plain, Str, from_bytes, text, to_bytes};
use aethereal_substrate::Engine;
use aethereal_substrate::harness::{Bench, Harness, Steps, Unheard};
use aethereal_tools::{
    Call, Called, Caller, ReadRecentStalls, RecentStallsReport, RecentStallsTool, RecentStallsToolConfig, StallDetail,
    StallOrder, Tool, Tooling,
};
use std::num::NonZeroUsize;
use std::time::Duration;

/// The most bytes reading an answer takes.
const WALK_BYTES: usize = 1 << 20;

/// How long `Relay`'s turn is measured to take: a stall, and not the slowest.
const RELAY_TURN: Duration = Duration::from_millis(1);

/// How long `Worker`'s turn is measured to take: the slowest.
const WORKER_TURN: Duration = Duration::from_millis(3);

/// A `min_millis` that `Worker`'s turn reaches and `Relay`'s does not.
const BETWEEN_MILLIS: u32 = 2;

/// Kickoff message sent to `Relay` to start a two-hop causal chain.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.stalls.kick")]
struct Kick {
    note: Str,
}

/// Forwarded work message sent from `Relay` to `Worker`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.stalls.work")]
struct Work {
    payload: Str,
}

/// Worker actor at the end of the causal chain.
#[derive(Debug, Default, Plain)]
#[kind(name = "aether.test.stalls.worker")]
struct Worker {
    handled: u32,
}

#[actor]
impl Worker {
    fn begin(worker: Self) -> Result<Self, Fault> {
        Ok(worker)
    }

    #[tell]
    fn work(&mut self, Work { payload }: Work) -> Result<(), Fault> {
        self.handled += u32::try_from(payload.len()).unwrap_or(0);

        Ok(())
    }
}

/// Relay actor that forwards `Kick` as `Work` to `Worker`, extending the ADR-0012 causal chain.
#[derive(Debug, Default, Plain)]
#[kind(name = "aether.test.stalls.relay")]
struct Relay;

#[actor(depends(Worker))]
impl Relay {
    fn begin(relay: Self) -> Result<Self, Fault> {
        Ok(relay)
    }

    #[tell]
    fn kick(&mut self, Kick { note }: Kick, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path::<Worker>(())).send(&Work { payload: note })?;

        Ok(())
    }
}

fn call_recent_stalls(
    harness: &mut Harness<Bench>,
    worker: ProtocolRef<Tooling>,
    read: &ReadRecentStalls,
) -> Result<RecentStallsReport, Unheard> {
    let Ok(bytes) = to_bytes(read) else {
        panic!("ReadRecentStalls encodes");
    };
    let input = harness.put(bytes)?;
    let asked = harness.ask(worker, &Call { tool: text!("recent_stalls"), input, caller: Caller::Owner })?;
    let Answered::Yes(Called::Output(output)) = harness.answer(asked)? else {
        panic!("recent_stalls answers an output");
    };
    let Some(bytes) = harness.read(&output) else {
        panic!("output blob is held");
    };
    let Ok(report) = from_bytes(bytes, &mut Budget::new(WALK_BYTES)) else {
        panic!("output decodes as RecentStallsReport");
    };

    Ok(report)
}

#[test]
fn recent_stalls_tool_captures_causal_chain_with_actor_paths_and_mail_kind_names() -> Result<(), Unheard> {
    // Catches `RecentStallsTool` failing to read `turn.recent_stalls()`, missing ADR-0012 causal linkage across
    // multi-hop turns, missing `Declared::kind_name` resolution, wrong `Slowest` ordering, or ignoring `detail` /
    // `most` / `min_millis` flags.

    // The engine fuses no hops, so `Relay`'s turn and `Worker`'s run in a step each, whose turn length the test states.
    let mut harness = Harness::bare(Engine::new(NonZeroUsize::MIN, 1 << 16, 1 << 20, 1 << 20, 0).ready())?;
    harness.add_root::<Worker>(&(), Worker::default())?;
    harness.add_root::<Relay>(&(), Relay)?;
    harness.add_root::<RecentStallsTool>(&(), RecentStallsToolConfig)?;
    Steps::engine(harness.host()).set_stall_threshold_nanos(0);
    Steps::engine(harness.host()).set_stall_cooldown_nanos(0);

    let tool = RecentStallsTool::worker(harness.root::<RecentStallsTool>());
    let relay = harness.root::<Relay>();
    harness.tell(relay, &Kick { note: text!("heavy-license-payload") })?;

    harness.set_turn_length(RELAY_TURN);
    harness.step();
    harness.set_turn_length(WORKER_TURN);
    harness.step();
    harness.set_turn_length(Duration::ZERO);
    harness.settle();

    let summary = call_recent_stalls(
        &mut harness,
        tool,
        &ReadRecentStalls { order: None, detail: None, most: None, min_millis: None },
    )?;
    assert!(!summary.stalls.is_empty());
    assert!(summary.stalls[0].causal_chain.is_empty(), "summary detail omits causal_chain");
    assert!(summary.stalls[0].chain_omitted >= 1, "summary detail reports hidden hop count");

    let worst = call_recent_stalls(
        &mut harness,
        tool,
        &ReadRecentStalls {
            order: Some(StallOrder::Slowest),
            detail: Some(StallDetail::Full),
            most: Some(1),
            min_millis: None,
        },
    )?;
    assert!(worst.recorded_turns >= 2, "expected at least 2 turns recorded: {worst:?}");
    assert!(worst.total_stalls >= 2, "expected frozen stalls: {worst:?}");
    assert!(worst.frozen_stalls >= 2);
    assert_eq!(worst.stalls.len(), 1);
    assert!(worst.omitted >= 1);

    let worker_path = Str::copy_str(path::<Worker>(()).names().as_str());
    let relay_path = Str::copy_str(path::<Relay>(()).names().as_str());
    let work_stall = &worst.stalls[0];
    assert_eq!(work_stall.hot_turn.actor, worker_path);
    assert_eq!(work_stall.hot_turn.mail_kind, "aether.test.stalls.work");
    assert_eq!(work_stall.hot_turn.from, relay_path);
    assert!(work_stall.hot_turn.payload_bytes > 0);
    assert_eq!(Duration::from_nanos(work_stall.hot_turn.duration_nanos), WORKER_TURN);
    assert!(work_stall.root_count >= 1);

    let chain_kinds: Vec<&str> = work_stall.causal_chain.iter().map(|hop| hop.mail_kind.as_str()).collect();
    assert_eq!(chain_kinds, vec!["aether.test.stalls.kick", "aether.test.stalls.work"]);
    assert_eq!(work_stall.causal_chain[0].actor, relay_path);
    assert_eq!(work_stall.causal_chain[0].count, 1);
    assert_eq!(work_stall.causal_chain[0].sent_count, 1);
    assert_eq!(work_stall.causal_chain[1].actor, worker_path);
    assert_eq!(work_stall.causal_chain[1].count, 1);
    assert!(work_stall.causal_chain[1].depth > work_stall.causal_chain[0].depth);

    let filtered = call_recent_stalls(
        &mut harness,
        tool,
        &ReadRecentStalls {
            order: Some(StallOrder::Slowest),
            detail: None,
            most: None,
            min_millis: Some(BETWEEN_MILLIS),
        },
    )?;
    assert_eq!(filtered.stalls.len(), 1);
    assert_eq!(filtered.stalls[0].hot_turn.actor, worker_path);
    assert_eq!(filtered.omitted, 0);

    Ok(())
}
