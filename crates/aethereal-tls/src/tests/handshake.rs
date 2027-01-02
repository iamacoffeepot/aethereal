//! A connection's handshake: run off the step, answered only once it has ended, and failed with the reason that ended
//! it, the peer sent an alert where there is one.

use super::{Rig, settings};
use crate::scripted::{PEER, Record, ScriptedConnector, WireWriting};
use crate::{AlpnProtocol, Connected, TlsFailure, TlsSettings, TlsUnreached};
use aethereal_actor::Answered;
use aethereal_substrate::harness::Unheard;
use aethereal_tcp::{Framing, HungUp};

const CHUNKS: Framing = Framing::Chunks { most_bytes: 64 };

/// The answer a connect is refused with when its handshake fails `why`.
const fn failed(why: TlsFailure) -> Answered<Connected> {
    Answered::Yes(Connected::Unreached(TlsUnreached::Handshake(why)))
}

#[test]
fn a_connection_is_handed_over_only_once_its_handshake_has_succeeded() -> Result<(), Unheard> {
    // Catches a connection handed over as soon as TCP connects, so its holder writes plaintext before the session is
    // open; a hello that names another host or offers other protocols; a server's step left unanswered; a client's
    // `Finished` never sent, so the server never finishes; and the protocol the server picked lost.
    let mut rig = Rig::scripted()?;
    let asked = rig.ask(&Rig::connect_to("example.test", CHUNKS))?;
    let mut served = rig.carry()?;

    let hello = Record::Hello { host: String::from("example.test"), alpn: vec![String::from("http/1.1")] };
    assert_eq!(rig.written(&mut served)?, [hello]);
    rig.deliver(&served, &[Record::ServerStep])?;
    assert_eq!(rig.written(&mut served)?, [Record::ClientStep]);
    assert_eq!(rig.harness.rest(), Vec::new(), "nothing is answered mid-handshake");

    served.shake(&mut rig.harness)?;
    rig.harness.settle();
    let Answered::Yes(Connected::Open { connection, peer, alpn }) = rig.harness.answer(asked)? else {
        panic!("the connection opened");
    };
    assert_eq!((peer, alpn), (PEER, Some(AlpnProtocol::HTTP_1_1)));
    assert_eq!(rig.written(&mut served)?, [Record::Finished]);

    // Catches a deadline left running past the handshake, which would hang up an open connection when it comes.
    rig.jobs.ring();
    rig.harness.settle();
    assert!(rig.harness.state(connection).is_ok(), "the open connection stands past its handshake's time");

    Ok(())
}

#[test]
fn a_refused_handshake_sends_its_alert_shuts_its_connection_and_answers_why() -> Result<(), Unheard> {
    // Catches a failure answered as another, an alert left unsent, so the server never learns why, and a TCP
    // connection left open beneath a failed handshake.
    let mut rig = Rig::scripted()?;
    let asked = rig.ask(&Rig::connect_to("example.test", CHUNKS))?;
    let mut served = rig.carry()?;
    let _hello = rig.written(&mut served)?;

    rig.deliver(&served, &[Record::Reject(TlsFailure::CertificateRejected)])?;

    assert_eq!(rig.harness.answer(asked)?, failed(TlsFailure::CertificateRejected));
    assert_eq!(rig.written(&mut served)?, [Record::Alert(TlsFailure::CertificateRejected)]);
    assert_eq!(rig.harness.state(served.wire)?.writing(), WireWriting::Shut);

    Ok(())
}

#[test]
fn a_handshake_past_its_time_fails_timed_out() -> Result<(), Unheard> {
    // Catches a deadline never run, or never heard, so a server that says nothing holds a connection, and its asker,
    // for good.
    let mut rig = Rig::scripted()?;
    let asked = rig.ask(&Rig::connect_to("example.test", CHUNKS))?;
    let served = rig.carry()?;

    rig.jobs.ring();

    assert_eq!(rig.harness.answer(asked)?, failed(TlsFailure::TimedOut));
    rig.harness.settle();
    assert_eq!(rig.harness.state(served.wire)?.writing(), WireWriting::Shut);

    Ok(())
}

#[test]
fn a_peer_that_sends_more_than_a_handshake_holds_fails_too_large() -> Result<(), Unheard> {
    // Catches a limit never checked, so a peer that never finishes its handshake fills the connection's memory.
    let mut rig = Rig::new(TlsSettings { most_handshake_bytes: 64, ..settings() }, Some(ScriptedConnector::new()))?;
    let asked = rig.ask(&Rig::connect_to("example.test", CHUNKS))?;
    let served = rig.carry()?;

    rig.deliver(&served, &vec![Record::ServerStep; 22])?;

    assert_eq!(rig.harness.answer(asked)?, failed(TlsFailure::TooLarge));

    Ok(())
}

#[test]
fn a_connection_that_ends_mid_handshake_fails_unexpected_eof() -> Result<(), Unheard> {
    // Catches a handshake left waiting for bytes that will never come.
    let mut rig = Rig::scripted()?;
    let asked = rig.ask(&Rig::connect_to("example.test", CHUNKS))?;
    let served = rig.carry()?;

    rig.hang(&served, HungUp::Peer)?;

    assert_eq!(rig.harness.answer(asked)?, failed(TlsFailure::UnexpectedEof));

    Ok(())
}

#[test]
fn a_host_that_serves_no_connector_answers_unavailable() -> Result<(), Unheard> {
    // Catches a missing connector answered as a broken handshake, which a caller would retry, or never answered.
    let mut rig = Rig::new(settings(), None)?;
    let asked = rig.ask(&Rig::connect_to("example.test", CHUNKS))?;
    let served = rig.carry()?;

    assert_eq!(rig.harness.answer(asked)?, Answered::Yes(Connected::Unavailable));
    rig.harness.settle();
    assert_eq!(rig.harness.state(served.wire)?.writing(), WireWriting::Shut);

    Ok(())
}
