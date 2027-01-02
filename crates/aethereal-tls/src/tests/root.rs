//! The root: its limit on connections, and the connections it shuts when the actor that asked for them ends.

use super::{Caller, CallerConfig, Dial, Heard, Leave, Rig, keyed, settings};
use crate::scripted::{ScriptedConnector, WireWriting};
use crate::{Connected, TlsSettings};
use aethereal_actor::{ActorRef, Answered};
use aethereal_substrate::harness::Unheard;
use aethereal_tcp::Framing;

const CHUNKS: Framing = Framing::Chunks { most_bytes: 64 };

/// A caller keyed `key`, standing, which has asked the root to connect.
fn caller(rig: &mut Rig, key: u64) -> Result<ActorRef<Caller>, Unheard> {
    rig.harness.add_root::<Caller>(&key, CallerConfig { tls: rig.tls })?;
    let caller = keyed(&mut rig.harness, key);
    rig.harness.tell(caller, &Dial { connect: Rig::connect_to("example.test", CHUNKS) })?;

    Ok(caller)
}

#[test]
fn a_connect_past_the_most_connections_is_answered_full() -> Result<(), Unheard> {
    // Catches a limit that counts only open connections, so callers stack up handshakes past it.
    let mut rig = Rig::new(TlsSettings { most_connections: 1, ..settings() }, Some(ScriptedConnector::new()))?;
    let _dialing = rig.ask(&Rig::connect_to("example.test", CHUNKS))?;
    rig.harness.settle();

    let second = rig.ask(&Rig::connect_to("example.test", CHUNKS))?;

    assert_eq!(rig.harness.answer(second)?, Answered::Yes(Connected::Full));

    Ok(())
}

#[test]
fn a_caller_that_ends_mid_handshake_has_its_connection_shut() -> Result<(), Unheard> {
    // Catches a handshake left running for an asker that is gone, holding a connection no one will read.
    let mut rig = Rig::scripted()?;
    let caller = caller(&mut rig, 0)?;
    let served = rig.carry()?;

    rig.harness.tell(caller, &Leave)?;
    rig.harness.settle();

    assert_eq!(rig.harness.state(served.wire)?.writing(), WireWriting::Shut);

    Ok(())
}

#[test]
fn a_caller_that_ends_has_its_open_connection_shut() -> Result<(), Unheard> {
    // Catches an open connection left standing once its holder is gone.
    let mut rig = Rig::scripted()?;
    let caller = caller(&mut rig, 0)?;
    let served = rig.carry()?;
    served.shake(&mut rig.harness)?;
    rig.harness.settle();
    let Heard::Open(connection) = rig.harness.state(caller)?.heard else {
        panic!("the caller heard its connection open");
    };

    rig.harness.tell(caller, &Leave)?;
    rig.harness.settle();

    assert!(rig.harness.state(connection).is_err(), "the connection has closed");
    assert_eq!(rig.harness.state(served.wire)?.writing(), WireWriting::Shut);

    Ok(())
}

#[test]
fn a_caller_that_ends_while_tcp_dials_has_the_connection_shut_as_it_comes() -> Result<(), Unheard> {
    // Catches a handshake begun on a connection whose asker is already gone.
    let mut rig = Rig::scripted()?;
    let caller = caller(&mut rig, 0)?;
    rig.harness.settle();
    rig.harness.tell(caller, &Leave)?;
    rig.harness.settle();

    let served = rig.carry()?;

    assert_eq!(rig.harness.state(served.wire)?.writing(), WireWriting::Shut);
    assert_eq!(rig.harness.state(served.wire)?.written(), b"", "no hello was sent");

    Ok(())
}
