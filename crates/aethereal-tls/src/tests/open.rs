//! An open connection: read as a stream of frames paced by its reader's credit, written with its writes sealed, and
//! ended by `close_notify`, by a peer that cuts it short, or by its holder.

use super::{Reader, Rig, Stood, Taking, settings};
use crate::scripted::{Record, ScriptedConnector, WireWriting};
use crate::{Connected, Finish, TlsSettings, Write, Writing, Wrote};
use aethereal_actor::{ActorRef, Answered};
use aethereal_substrate::harness::Unheard;
use aethereal_tcp::{Framing, HungUp};

/// The frames `reader` has read, and where its stream stands.
fn read(rig: &mut Rig, reader: ActorRef<Reader>) -> Result<(Vec<Vec<u8>>, Stood), Unheard> {
    rig.harness.settle();
    let reader = rig.harness.state(reader)?;

    Ok((reader.frames.clone(), reader.stood))
}

/// Application data carrying `text`.
fn data(text: &str) -> Record {
    Record::Data(text.as_bytes().to_vec())
}

#[test]
fn plaintext_is_read_in_the_chunks_its_framing_cuts() -> Result<(), Unheard> {
    // Catches ciphertext handed to the reader unopened, and a chunk past the framing's limit.
    let mut rig = Rig::scripted()?;
    let (connection, served) = rig.open(Framing::Chunks { most_bytes: 4 })?;
    let reader = rig.reader(0, connection, 8, Taking::Freely)?;

    rig.deliver(&served, &[data("hello world")])?;

    let frames: Vec<&[u8]> = vec![b"hell", b"o wo", b"rld"];
    assert_eq!(read(&mut rig, reader)?, (frames.iter().map(|frame| frame.to_vec()).collect(), Stood::Reading));

    Ok(())
}

#[test]
fn length_prefixed_frames_are_whole_across_records_and_each_write_is_one() -> Result<(), Unheard> {
    // Catches a frame cut where a record ends rather than where its length says, and a write sealed without its
    // length, or with one counting only its first part.
    let mut rig = Rig::scripted()?;
    let (connection, mut served) = rig.open(Framing::LengthPrefixed { most_bytes: 16 })?;
    let reader = rig.reader(0, connection, 8, Taking::Freely)?;

    rig.deliver(&served, &[Record::Data(vec![0, 0, 0, 3, b'a', b'b'])])?;
    rig.deliver(&served, &[Record::Data(vec![b'c', 0, 0, 0, 1, b'd'])])?;
    let parts = vec![rig.harness.put(b"xy".to_vec())?, rig.harness.put(b"z".to_vec())?];
    let wrote = rig.harness.ask(connection.protocol::<Writing>(), &Write { parts })?;

    assert_eq!(read(&mut rig, reader)?, (vec![b"abc".to_vec(), b"d".to_vec()], Stood::Reading));
    assert_eq!(rig.harness.answer(wrote)?, Answered::Yes(Wrote::Sent));
    assert_eq!(rig.written(&mut served)?, [Record::Data(vec![0, 0, 0, 3, b'x', b'y', b'z'])]);

    Ok(())
}

#[test]
fn a_reader_that_falls_behind_holds_the_tcp_connection_back() -> Result<(), Unheard> {
    // Catches a connection that grants TCP credit as it takes each chunk, whatever its reader's pace, so a slow reader
    // lets the peer fill the connection's memory; and one that never grants it again once its reader catches up.
    let mut rig = Rig::new(TlsSettings { window: 1, ..settings() }, Some(ScriptedConnector::new()))?;
    let (connection, served) = rig.open(Framing::Chunks { most_bytes: 64 })?;
    let reader = rig.reader(0, connection, 1, Taking::Held)?;

    for text in ["one", "two", "three"] {
        rig.deliver(&served, &[data(text)])?;
    }
    assert_eq!(read(&mut rig, reader)?.0, [b"one".to_vec()]);
    assert_eq!(rig.harness.state(served.wire)?.waiting(), 2, "the TCP connection is held back");

    rig.harness.tell(reader, &super::Grant { parts: 1 })?;

    assert_eq!(read(&mut rig, reader)?.0, [b"one".to_vec(), b"two".to_vec()]);
    assert_eq!(rig.harness.state(served.wire)?.waiting(), 1);

    Ok(())
}

#[test]
fn a_write_past_what_the_connection_holds_unsent_is_answered_full() -> Result<(), Unheard> {
    // Catches unsent bytes never counted, so a holder writing faster than TCP takes fills memory, and a write refused
    // as full sealed all the same, so the peer reads it though its writer was told it was not sent.
    let mut rig = Rig::new(TlsSettings { most_unsent_bytes: 8, ..settings() }, Some(ScriptedConnector::new()))?;
    let (connection, mut served) = rig.open(Framing::Chunks { most_bytes: 64 })?;
    let writing = connection.protocol::<Writing>();

    let first = vec![rig.harness.put(b"hello".to_vec())?];
    let second = vec![rig.harness.put(b"world".to_vec())?];
    let first = rig.harness.ask(writing, &Write { parts: first })?;
    let second = rig.harness.ask(writing, &Write { parts: second })?;

    assert_eq!(rig.harness.answers((first, second))?, (Answered::Yes(Wrote::Sent), Answered::Yes(Wrote::Full)));
    assert_eq!(rig.written(&mut served)?, [data("hello")]);

    Ok(())
}

#[test]
fn a_write_past_the_limit_is_sent_whole_by_a_connection_that_holds_nothing() -> Result<(), Unheard> {
    // Catches a write larger than the connection may hold answered `Full` though nothing is unsent, so its writer asks
    // it again for ever; a piece of it sealed twice, left out, or out of order; and `close_notify` sent once its first
    // piece is, so the peer reads the rest as nothing.
    let mut rig = Rig::scripted()?;
    let (connection, mut served) = rig.open(Framing::Chunks { most_bytes: 64 })?;
    let writing = connection.protocol::<Writing>();
    let most = usize::try_from(settings().most_unsent_bytes).unwrap_or(usize::MAX);
    // A pattern no piece's or record's length divides.
    let payload: Vec<u8> = (0..3 * most).map(|index| u8::try_from(index % 251).unwrap_or(0)).collect();

    let (head, body) = payload.split_at(100);
    let parts = vec![rig.harness.put(head.to_vec())?, rig.harness.put(body.to_vec())?];
    let wrote = rig.harness.ask(writing, &Write { parts })?;
    rig.harness.tell(writing, &Finish)?;

    assert_eq!(rig.harness.answer(wrote)?, Answered::Yes(Wrote::Sent));
    let mut records = rig.written(&mut served)?;
    assert_eq!(records.pop(), Some(Record::CloseNotify));
    let mut sent = Vec::new();
    for record in records {
        let Record::Data(bytes) = record else {
            panic!("only application data is sent before the end: {record:?}");
        };
        sent.extend(bytes);
    }
    assert!(sent == payload, "every byte is sent, in order: {} of {}", sent.len(), payload.len());

    Ok(())
}

#[test]
fn a_finished_connection_sends_close_notify_and_reads_its_peers_reply_to_the_end() -> Result<(), Unheard> {
    // Catches a finish that shuts the TCP connection whole, so the peer's reply is lost; `close_notify` left unsent,
    // or sent before what was written; a write taken after the finish; and a connection that lingers once both sides
    // have ended.
    let mut rig = Rig::scripted()?;
    let (connection, mut served) = rig.open(Framing::Chunks { most_bytes: 64 })?;
    let reader = rig.reader(0, connection, 8, Taking::Freely)?;
    let writing = connection.protocol::<Writing>();
    let parts = vec![rig.harness.put(b"bye".to_vec())?];
    let wrote = rig.harness.ask(writing, &Write { parts })?;

    rig.harness.tell(writing, &Finish)?;
    let parts = vec![rig.harness.put(b"late".to_vec())?];
    let late = rig.harness.ask(writing, &Write { parts })?;

    assert_eq!(rig.harness.answers((wrote, late))?, (Answered::Yes(Wrote::Sent), Answered::Yes(Wrote::Finished)));
    assert_eq!(rig.written(&mut served)?, [data("bye"), Record::CloseNotify]);
    assert_eq!(rig.harness.state(served.wire)?.writing(), WireWriting::Finished);

    rig.deliver(&served, &[data("reply"), Record::CloseNotify])?;

    assert_eq!(read(&mut rig, reader)?, (vec![b"reply".to_vec()], Stood::Ended(HungUp::Peer)));
    assert!(rig.harness.state(connection).is_err(), "the connection closed once both sides ended");

    Ok(())
}

#[test]
fn a_peers_close_notify_ends_the_read_stream_as_the_peers_and_writing_goes_on() -> Result<(), Unheard> {
    // Catches a clean close read as a failure, and a connection that hangs up whole when its peer finishes, though
    // TLS lets the client write on.
    let mut rig = Rig::scripted()?;
    let (connection, mut served) = rig.open(Framing::Chunks { most_bytes: 64 })?;
    let reader = rig.reader(0, connection, 8, Taking::Freely)?;

    rig.deliver(&served, &[data("last"), Record::CloseNotify])?;
    let parts = vec![rig.harness.put(b"after".to_vec())?];
    let wrote = rig.harness.ask(connection.protocol::<Writing>(), &Write { parts })?;

    assert_eq!(read(&mut rig, reader)?, (vec![b"last".to_vec()], Stood::Ended(HungUp::Peer)));
    assert_eq!(rig.harness.answer(wrote)?, Answered::Yes(Wrote::Sent));
    assert_eq!(rig.written(&mut served)?, [data("after")]);

    Ok(())
}

#[test]
fn a_tcp_connection_that_ends_without_close_notify_is_read_as_reset() -> Result<(), Unheard> {
    // Catches truncation read as the peer's end: an attacker who cuts the TCP connection would have a response cut
    // short read as whole.
    let mut rig = Rig::scripted()?;
    let (connection, served) = rig.open(Framing::Chunks { most_bytes: 64 })?;
    let reader = rig.reader(0, connection, 8, Taking::Freely)?;

    rig.deliver(&served, &[data("partial")])?;
    rig.hang(&served, HungUp::Peer)?;

    assert_eq!(read(&mut rig, reader)?, (vec![b"partial".to_vec()], Stood::Ended(HungUp::Reset)));
    assert_eq!(rig.harness.state(served.wire)?.writing(), WireWriting::Shut);

    Ok(())
}

#[test]
fn plaintext_that_arrives_with_the_handshakes_end_is_read() -> Result<(), Unheard> {
    // Catches application data that came in the same chunk as the server's last handshake message dropped with the
    // step that finished the handshake.
    let mut rig = Rig::scripted()?;
    let asked = rig.ask(&Rig::connect_to("example.test", Framing::Chunks { most_bytes: 64 }))?;
    let served = rig.carry()?;
    rig.deliver(&served, &[Record::ServerDone { alpn: String::from("http/1.1") }, data("early")])?;
    let Answered::Yes(Connected::Open { connection, .. }) = rig.harness.answer(asked)? else {
        panic!("the connection opened");
    };

    let reader = rig.reader(0, connection, 8, Taking::Freely)?;

    assert_eq!(read(&mut rig, reader)?, (vec![b"early".to_vec()], Stood::Reading));

    Ok(())
}

#[test]
fn a_message_after_the_handshake_is_answered_in_turn() -> Result<(), Unheard> {
    // Catches a key update, or another message after the handshake, whose reply is left unsent, so the server stalls
    // or drops the connection.
    let mut rig = Rig::scripted()?;
    let (connection, mut served) = rig.open(Framing::Chunks { most_bytes: 64 })?;
    let reader = rig.reader(0, connection, 8, Taking::Freely)?;

    rig.deliver(&served, &[Record::KeyUpdate, data("after the update")])?;

    assert_eq!(rig.written(&mut served)?, [Record::KeyUpdated]);
    assert_eq!(read(&mut rig, reader)?, (vec![b"after the update".to_vec()], Stood::Reading));

    Ok(())
}
