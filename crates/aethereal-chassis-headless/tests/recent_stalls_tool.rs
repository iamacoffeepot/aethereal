//! `recent_stalls` on the native host: verifies multi-hop causal chain capture, exact actor paths and mail kind
//! names, and `RecentStallsTool` filtering/bounding via `Call`.

use aethereal_actor::{Answered, Fault, ProtocolRef, Turn, actor, path};
use aethereal_chassis_headless::Headless;
use aethereal_data::{Budget, Plain, Str, from_bytes, text, to_bytes};
use aethereal_substrate::Host;
use aethereal_substrate::harness::{Harness, Steps, Unheard};
use aethereal_tools::{
    Call, Called, Caller, ReadRecentStalls, RecentStallsReport, RecentStallsTool, RecentStallsToolConfig, Tool, Tooling,
};

/// The most bytes reading an answer takes.
const WALK_BYTES: usize = 1 << 20;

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
    harness: &mut Harness<Headless>,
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
    // multi-hop turns, missing `Declared::kind_name` resolution, or ignoring `most` / `min_millis` bounds.
    let mut harness = Harness::of(Headless::program())?;
    harness.add_root::<Worker>(&(), Worker::default())?;
    harness.add_root::<Relay>(&(), Relay)?;
    harness.add_root::<RecentStallsTool>(&(), RecentStallsToolConfig)?;
    // Zero threshold freezes every active step even under the harness's stopped clock.
    Steps::engine(harness.host()).set_stall_threshold_nanos(0);

    let tool = RecentStallsTool::worker(harness.root::<RecentStallsTool>());
    let relay = harness.root::<Relay>();
    harness.tell(relay, &Kick { note: text!("heavy-license-payload") })?;
    harness.settle();

    let report = call_recent_stalls(&mut harness, tool, &ReadRecentStalls { most: None, min_millis: None })?;
    assert!(report.recorded_turns >= 2, "expected at least 2 turns recorded: {report:?}");
    assert!(report.total_stalls >= 2, "expected frozen stalls: {report:?}");

    let worker_path = Str::copy_str(path::<Worker>(()).names().as_str());
    let relay_path = Str::copy_str(path::<Relay>(()).names().as_str());

    let work_stall = report
        .stalls
        .iter()
        .find(|stall| stall.hot_turn.actor == worker_path && stall.hot_turn.mail_kind == "aether.test.stalls.work")
        .unwrap_or_else(|| panic!("expected Worker stall with resolved mail kind: {report:?}"));

    assert_eq!(work_stall.hot_turn.from, relay_path);
    assert!(work_stall.hot_turn.payload_bytes > 0);
    assert!(work_stall.root_count >= 1);

    let chain_kinds: Vec<&str> = work_stall.causal_chain.iter().map(|hop| hop.mail_kind.as_str()).collect();
    assert_eq!(chain_kinds, vec!["aether.test.stalls.kick", "aether.test.stalls.work"]);
    assert_eq!(work_stall.causal_chain[0].actor, relay_path);
    assert_eq!(work_stall.causal_chain[0].count, 1);
    assert_eq!(work_stall.causal_chain[0].sent_count, 1);
    assert_eq!(work_stall.causal_chain[1].actor, worker_path);
    assert_eq!(work_stall.causal_chain[1].count, 1);
    assert!(work_stall.causal_chain[1].depth > work_stall.causal_chain[0].depth);

    let bounded = call_recent_stalls(&mut harness, tool, &ReadRecentStalls { most: Some(1), min_millis: None })?;
    assert_eq!(bounded.stalls.len(), 1);
    assert!(bounded.omitted >= 1);

    let filtered = call_recent_stalls(&mut harness, tool, &ReadRecentStalls { most: None, min_millis: Some(1) })?;
    assert!(filtered.stalls.is_empty());
    assert_eq!(filtered.omitted, 0);

    Ok(())
}
