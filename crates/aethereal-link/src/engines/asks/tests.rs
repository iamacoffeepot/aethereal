use super::{EngineList, EngineListing, ExitedEngine, Origin};
use crate::REVISION;
use crate::Trust;
use aethereal_data::{Digest, Str};
use aethereal_process::ExitStatus;
use aethereal_store::Binary;
use aethereal_tools::Caller;

/// Engine `engine`, linked with `trust` and `granted` sessions.
fn linked(engine: u32, trust: Trust, granted: Vec<u32>) -> EngineListing {
    EngineListing {
        engine,
        name: String::from("engine"),
        tools: 0,
        link_revision: REVISION,
        build: None,
        origin: Origin::External,
        trust,
        granted,
    }
}

/// An engine spawned with `trust` that ended, its stderr saying `said`.
fn ended(trust: Trust, said: &'static str) -> ExitedEngine {
    let binary = Binary::Hash(Digest::from_bytes([7; 32]));

    ExitedEngine { binary, status: ExitStatus::Code(1), stderr: Str::from_static(said), trust }
}

#[test]
fn a_session_is_listed_only_the_engines_it_started_linked_and_ended_and_the_owner_every_one() {
    // Catches the engines that ended left unfiltered, which would show a session the stderr of the owner's spawns and
    // of another session's; a session shown another session's engines, as if being untrusted were enough; and the
    // owner's list cut (ADR-0057).
    let (owner, three, four) = (Trust::Trusted, Trust::Untrusted { session: 3 }, Trust::Untrusted { session: 4 });
    let list = EngineList {
        engines: vec![linked(0, owner, Vec::new()), linked(1, three, Vec::new()), linked(2, four, Vec::new())],
        exited: vec![ended(owner, "the owner's"), ended(three, "three's"), ended(four, "four's")],
    };

    let shown = list.clone().reachable_by(Caller::Session { session: 3 });
    assert_eq!(
        shown,
        EngineList { engines: vec![linked(1, three, Vec::new())], exited: vec![ended(three, "three's")] }
    );
    assert_eq!(list.clone().reachable_by(Caller::Owner), list);
}

#[test]
fn a_granted_session_sees_the_trusted_engine_without_other_sessions_grants() {
    // Catches a granted trusted engine left hidden from the granted session, shown to an ungranted session, or leaking
    // the full `granted` list of other sessions to a granted session (ADR-0057).
    let list = EngineList {
        engines: vec![linked(0, Trust::Trusted, vec![3, 7]), linked(1, Trust::Trusted, Vec::new())],
        exited: vec![ended(Trust::Trusted, "the owner's")],
    };

    let for_three = list.clone().reachable_by(Caller::Session { session: 3 });
    assert_eq!(for_three, EngineList { engines: vec![linked(0, Trust::Trusted, Vec::new())], exited: Vec::new() });

    let for_four = list.clone().reachable_by(Caller::Session { session: 4 });
    assert_eq!(for_four, EngineList { engines: Vec::new(), exited: Vec::new() });

    assert_eq!(list.clone().reachable_by(Caller::Owner), list);
}
