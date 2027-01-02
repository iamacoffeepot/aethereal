//! The desk's requests and cancels on their way into the journal: each recorded in the order the person asked for it,
//! whatever became of the one before it.

use super::driving::type_text;
use super::{desk_session, open_desk_chat};
use crate::Desk;
use crate::tests::{Bench, desk_of, program, run, window_of};
use aethereal_actor::{ActorRef, Answered, Services};
use aethereal_bloomery_journal::memory::{Broken, Memory};
use aethereal_bloomery_journal::{Append, Appended, EntriesRead, Entry, Journal, ReadEntries, Seq, Vault};
use aethereal_bloomery_llm::{SessionCancelled, SessionId};
use aethereal_bloomery_program::decode;
use aethereal_bloomery_views::DeskRequested;
use aethereal_data::{Budget, Kind, KindId, from_bytes, text};
use aethereal_substrate::Inline;
use aethereal_substrate::harness::{Handed, Harness, Steps, Turned, Unheard};
use aethereal_window::{KeyEvent, Keyed};
use std::sync::Arc;

/// What the desk recorded, by the session each is of.
#[derive(Debug, PartialEq, Eq)]
enum Recorded {
    Requested(SessionId),
    Cancelled(SessionId),
}

impl Recorded {
    /// What `entry` records of a desk's session, if anything.
    fn of(entry: &Entry) -> Option<Self> {
        if entry.kind_key == SessionCancelled::KEY {
            return decode::<SessionCancelled>(&entry.payload).ok().map(|cancelled| Self::Cancelled(cancelled.session));
        }
        if entry.kind_key != DeskRequested::KEY {
            return None;
        }
        let requested = decode::<DeskRequested>(&entry.payload).ok()?;

        requested.session.id().ok().map(Self::Requested)
    }
}

/// The requests and cancels in the journal, in order.
fn recorded(harness: &mut Harness<Bench>) -> Result<Vec<Recorded>, Unheard> {
    let journal = harness.root::<Journal>();
    let read = harness.ask(journal, &ReadEntries { since: Seq::ZERO, limit: 32 })?;
    let Answered::Yes(EntriesRead::Read { entries, .. }) = harness.answer(read)? else {
        panic!("the journal reads its entries");
    };
    let page = harness.read(&entries).map(<[u8]>::to_vec).unwrap_or_default();
    let entries = from_bytes::<Vec<Entry>>(&page, &mut Budget::new(1 << 20))?;

    Ok(entries.iter().filter_map(Recorded::of).collect())
}

/// Runs the journal's jobs over `vault` from now on.
fn keep_in(harness: &mut Harness<Bench>, vault: Arc<dyn Vault>) {
    let services = Services::none().with::<dyn Vault>(vault);
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
}

/// Hands the desk the Enter key, and runs nothing.
fn press_enter(harness: &mut Harness<Bench>, desk: ActorRef<Desk>) -> Result<(), Unheard> {
    let window = window_of(harness)?;
    let event = KeyEvent::KeyDown { code: text!("Enter"), key: text!("Enter"), repeat: false };

    harness.tell(desk, &Keyed { window, entry: 0, event })
}

/// Whether `turned` handled mail of the kind `K`.
fn was_handed<K: Kind>(turned: &Turned) -> bool {
    matches!(&turned.handed, Handed::Mail(mail) if mail.kind() == KindId::of::<K>())
}

/// Steps until a turn was handed mail of `K`, and no further.
fn step_to<K: Kind>(harness: &mut Harness<Bench>) -> Result<(), Unheard> {
    Steps::engine(harness.host()).record_turns();

    harness.wait_until(|harness| {
        let turned = Steps::engine(harness.host()).take_turned();
        let is_handed = turned.iter().any(was_handed::<K>);

        Ok(is_handed.then_some(()))
    })
}

#[test]
fn a_stop_pressed_while_its_request_is_being_appended_is_recorded_behind_it() -> Result<(), Unheard> {
    // Catches the append that lands taking the stop queued behind it for its own, so the log never holds the cancel:
    // the desk says the turn stopped, and the agent runs on.
    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    open_desk_chat(&mut harness)?;
    type_text(&mut harness, "first turn")?;

    press_enter(&mut harness, desk)?;
    step_to::<Append>(&mut harness)?;
    press_enter(&mut harness, desk)?;
    run(&mut harness, 2);

    assert!(!harness.state(desk)?.is_waiting());
    let session = desk_session("desk", 1)?;
    assert_eq!(recorded(&mut harness)?, [Recorded::Requested(session.clone()), Recorded::Cancelled(session)]);

    Ok(())
}

#[test]
fn a_refused_append_is_dropped_alone_and_what_the_person_asked_after_it_is_recorded() -> Result<(), Unheard> {
    // Catches one refusal throwing away every append queued behind it: the stop, and the next message typed, which
    // the desk would wait on forever.
    let mut harness = program()?;
    let kept: Arc<dyn Vault> = Arc::new(Memory::default());
    keep_in(&mut harness, Arc::clone(&kept));
    let desk = desk_of(&mut harness)?;
    open_desk_chat(&mut harness)?;
    type_text(&mut harness, "first turn")?;

    keep_in(&mut harness, Arc::new(Broken));
    press_enter(&mut harness, desk)?;
    step_to::<Append>(&mut harness)?;
    press_enter(&mut harness, desk)?;
    let window = window_of(&mut harness)?;
    harness.tell(desk, &Keyed { window, entry: 0, event: KeyEvent::Text { text: text!("second turn") } })?;
    press_enter(&mut harness, desk)?;
    step_to::<Appended>(&mut harness)?;
    keep_in(&mut harness, kept);
    run(&mut harness, 2);

    assert!(harness.state(desk)?.is_waiting(), "the second message is being worked on");
    let first = desk_session("desk", 1)?;
    let second = desk_session("desk", 2)?;
    assert_eq!(recorded(&mut harness)?, [Recorded::Cancelled(first), Recorded::Requested(second)]);

    Ok(())
}
