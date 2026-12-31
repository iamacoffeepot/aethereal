//! Tests for hub [`Tickets`]: its files kept through `Files` in `Save`, reloaded, filtered, read back with their
//! images, updated, commented on, and deleted; and an index it cannot take in failing it rather than starting empty.
#![allow(clippy::disallowed_methods, reason = "a test lays out and reads back its files, outside the engine")]

use super::saves::{self, TicketIndex};
use super::tools::TicketsToolsConfig;
use super::{
    ApplyUpdateTicket, DeleteTicket, ListTickets, ReadTicket, TicketDeleted, TicketGot, TicketUpdated, Tickets,
    TicketsListed, TicketsSettings, TicketsTools, Unloaded, UpdateTicket,
};
use aethereal_actor::{ActorRef, Answered, WallTime};
use aethereal_chassis_headless::{FileRoots, Headless, WallClock};
use aethereal_data::{Budget, KindId, Str, from_bytes, text, to_bytes};
use aethereal_files::{FileRemoved, FileWritten, Files};
use aethereal_link::{TicketContext, TicketMarkup, TicketRow, TicketStatus};
use aethereal_substrate::harness::{Handed, Harness, Turned, Unheard};
use aethereal_substrate::{EngineSettings, Halted, Host, Lifecycle, Unbooted};
use aethereal_tools::{Call, Called, Caller, Tool, unfit_sheets};
use std::path::PathBuf;
use std::{env, fs, process};

/// The wall time the hub's steps carry while a ticket is commented on: apart from the seeded ticket's own date.
const COMMENTED_UNIX_SECS: u64 = 1_800_000_000;

/// The directories `Files` keeps for a test named `test`, removed when dropped: the tickets are in its saves.
struct Saves(PathBuf);

impl Saves {
    fn new(test: &str) -> Self {
        let dir = env::temp_dir().join(format!("aethereal-hub-tickets-{}-{test}", process::id()));
        let _ = fs::remove_dir_all(&dir);

        Self(dir)
    }

    /// `Files`' settings, its saves beneath this directory.
    fn roots(&self) -> FileRoots {
        let beneath = |name: &str| self.0.join(name).display().to_string();

        FileRoots {
            assets: beneath("assets"),
            save: beneath("save"),
            code: beneath("code"),
            cache: beneath("cache"),
            readers: 2,
        }
    }

    /// Where the save at `path` is on the disk.
    fn file(&self, path: &str) -> PathBuf {
        self.0.join("save").join(path)
    }

    /// Writes `bytes` as the save at `path`, as a hub before this one left it.
    fn put(&self, path: &str, bytes: &[u8]) {
        let file = self.file(path);
        let made = file.parent().map(fs::create_dir_all).transpose().and_then(|_| fs::write(&file, bytes));
        assert!(made.is_ok(), "the test's save `{path}` is written");
    }

    /// The index on the disk.
    fn index(&self) -> TicketIndex {
        let read = fs::read(self.file("tickets/index.json")).ok();
        let Some(index) = read.as_deref().and_then(saves::decode_index) else {
            panic!("the index on the disk decodes");
        };

        index
    }
}

impl Drop for Saves {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The hub's store over `saves`, `Files` listed before it as the hub lists it, on an engine set as `engine` says.
fn store(saves: &Saves, engine: EngineSettings) -> Result<Harness<Headless>, Unheard> {
    let settings = TicketsSettings { most_image_bytes: 1 << 20 };

    Harness::of(
        Headless::program().with_engine(engine).root_with::<Files>(saves.roots()).root_with::<Tickets>(settings),
    )
}

/// What `Files` has answered `tickets` of the changes of its files it asked: how many writes, and how many removals.
#[derive(Debug, Default, PartialEq, Eq)]
struct Landed {
    writes: usize,
    removals: usize,
}

/// Steps until `Files` has answered `tickets` `count` changes of its files, writes and removals, counted from the turns
/// recorded since turns were first recorded, and answers with what it counted.
fn landed(harness: &mut Harness<Headless>, tickets: ActorRef<Tickets>, count: usize) -> Result<Landed, Unheard> {
    let mut landed = Landed::default();
    harness.wait_until(|harness| {
        for turn in harness.host().engine_mut().take_turned() {
            match answered(&turn, tickets) {
                Some(kind) if kind == KindId::of::<FileWritten>() => landed.writes += 1,
                Some(kind) if kind == KindId::of::<FileRemoved>() => landed.removals += 1,
                Some(_) | None => {}
            }
        }

        Ok((landed.writes + landed.removals >= count).then_some(()))
    })?;

    Ok(landed)
}

/// The kind of what `turn` handed `tickets`: none when it is another actor's turn, or not one of mail.
fn answered(turn: &Turned, tickets: ActorRef<Tickets>) -> Option<KindId> {
    let Handed::Mail(arrival) = &turn.handed else {
        return None;
    };
    if turn.actor != tickets.seated() {
        return None;
    }

    Some(arrival.kind())
}

/// A ticket with an image of `image_bytes` bytes, as an engine saved it.
fn seeded(id: u64, image_bytes: u64) -> TicketRow {
    TicketRow {
        id,
        created_unix_secs: 1_700_000_000,
        engine: text!("corkboard"),
        labels: vec![text!("overlay"), text!("tabs")],
        ticket: text!("Close button needed"),
        status: TicketStatus::Open,
        resolution: Str::empty(),
        width: 1280,
        height: 720,
        image_bytes,
        context: TicketContext {
            logical_width: 1280.0,
            logical_height: 720.0,
            scale: 1.0,
            paused: true,
            engine_nanos: 42_000,
            markup: vec![TicketMarkup::Box { colour: text!("red"), min_x: 0.1, min_y: 0.2, max_x: 0.3, max_y: 0.4 }],
            screens_json: text!("[\"overlay\",\"paint-tickets\"]"),
            upgrades_json: Str::empty(),
            recent_logs: vec![text!("sample warning")],
            scene_json: Str::empty(),
        },
        comments: Vec::new(),
    }
}

/// An update setting the text of the ticket numbered `id` to `text`, for a session.
fn retext(id: u64, text: &str) -> ApplyUpdateTicket {
    let update = UpdateTicket {
        id,
        ticket: Some(Str::copy_str(text)),
        add_labels: None,
        remove_labels: None,
        status: None,
        resolution: None,
        comment: None,
        author: None,
    };

    ApplyUpdateTicket { author: text!("session:3"), update }
}

/// The index as a hub before this one left it, holding `tickets`.
fn indexed(saves: &Saves, next_id: u64, tickets: Vec<TicketRow>) {
    let Some(json) = saves::encode_index(&TicketIndex { next_id, tickets }) else {
        panic!("the test's index encodes");
    };
    saves.put("tickets/index.json", &json);
}

#[test]
#[allow(clippy::too_many_lines, reason = "one store's tickets across a restart, end to end")]
fn the_store_reloads_its_tickets_from_save_and_keeps_every_change_there() -> Result<(), Unheard> {
    // Catches tickets kept anywhere but `Files`' `Save`, an index or an image lost across a restart, label and status
    // filtering bugs, an update or a comment not written, and a deleted ticket's image left behind or its id reused.
    let saves = Saves::new("reload");
    let sample_png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3, 4];
    let image_bytes = u64::try_from(sample_png.len()).unwrap_or(u64::MAX);
    indexed(&saves, 2, vec![seeded(1, image_bytes)]);
    saves.put("tickets/1.png", &sample_png);

    {
        let mut harness = store(&saves, EngineSettings::default())?;
        harness.host().set_wall_clock(WallClock::Fixed(WallTime::from_secs(COMMENTED_UNIX_SECS)));
        let tickets = harness.root::<Tickets>();
        harness.host().engine_mut().record_turns();

        let tabs = harness.ask(tickets, &ListTickets { label: Some(text!("TABS")), status: None, limit: None })?;
        let Answered::Yes(TicketsListed { tickets: listed, omitted: 0 }) = harness.answer(tabs)? else {
            panic!("the tickets are listed");
        };
        let found: Vec<(u64, u32, u32)> =
            listed.iter().map(|row| (row.id, row.markup_count, row.comment_count)).collect();
        assert_eq!(found, vec![(1, 1, 0)]);
        let bounded = harness.ask(tickets, &ListTickets { label: None, status: None, limit: Some(0) })?;
        assert_eq!(harness.answer(bounded)?, Answered::Yes(TicketsListed { tickets: Vec::new(), omitted: 1 }));

        let read = harness.ask(tickets, &ReadTicket { id: 1 })?;
        let Answered::Yes(TicketGot::WithImage { ticket, png }) = harness.answer(read)? else {
            panic!("the ticket is read with its image");
        };
        assert_eq!((ticket.id, ticket.context.recent_logs.as_slice()), (1, &[text!("sample warning")][..]));
        assert_eq!(harness.read(&png), Some(sample_png.as_slice()));

        let resolve = ApplyUpdateTicket {
            author: text!("session:3"),
            update: UpdateTicket {
                id: 1,
                ticket: Some(text!("Updated ticket text")),
                add_labels: Some(vec![text!("done")]),
                remove_labels: Some(vec![text!("tabs")]),
                status: Some(text!("resolved")),
                resolution: Some(text!("Fixed in PR")),
                author: None,
                comment: Some(text!("Implemented close button")),
            },
        };
        let resolving = harness.ask(tickets, &resolve)?;
        let Answered::Yes(TicketUpdated::Updated(updated)) = harness.answer(resolving)? else {
            panic!("the ticket is updated");
        };
        assert_eq!(
            (updated.labels.as_slice(), updated.status),
            (&[text!("overlay"), text!("done")][..], TicketStatus::Resolved)
        );
        assert_eq!(
            (updated.comments.len(), updated.comments[0].author.as_str(), updated.comments[0].created_unix_secs),
            (1, "session:3", COMMENTED_UNIX_SECS)
        );
        assert_eq!(landed(&mut harness, tickets, 1)?, Landed { writes: 1, removals: 0 }, "the index is written once");
    }

    let mut harness = store(&saves, EngineSettings::default())?;
    let tickets = harness.root::<Tickets>();
    harness.host().engine_mut().record_turns();

    let resolved = harness.ask(tickets, &ListTickets { label: None, status: Some(text!("resolved")), limit: None })?;
    let Answered::Yes(TicketsListed { tickets: listed, omitted: 0 }) = harness.answer(resolved)? else {
        panic!("the resolved tickets are listed");
    };
    let found: Vec<(u64, u32)> = listed.iter().map(|row| (row.id, row.comment_count)).collect();
    assert_eq!(found, vec![(1, 1)], "the update and its comment outlast the restart");

    let deleting = harness.ask(tickets, &DeleteTicket { id: 1 })?;
    assert_eq!(harness.answer(deleting)?, Answered::Yes(TicketDeleted::Deleted));
    let deleted = landed(&mut harness, tickets, 2)?;
    assert_eq!(deleted, Landed { writes: 1, removals: 1 }, "the image is removed, and the index written");
    assert!(!saves.file("tickets/1.png").exists(), "the deleted ticket's image is removed");
    let index = saves.index();
    assert_eq!((index.next_id, index.tickets.len()), (2, 0), "no ticket is left, and no id is taken again");

    Ok(())
}

#[test]
fn two_changes_asked_together_land_in_the_order_asked() -> Result<(), Unheard> {
    // Catches the index's writes sent around `Files`' queue of its file, or a stale index sent after a newer one, so
    // the older lands last and the newer change is lost though both were answered; and changes asked while the index
    // is read answered missing rather than waiting for it. Both are asked before the index is read, so the store takes
    // them in the one turn it holds the index in, and writes the index twice in it.
    let saves = Saves::new("order");
    indexed(&saves, 2, vec![seeded(1, 0)]);
    let mut harness = store(&saves, EngineSettings::default())?;
    let tickets = harness.root::<Tickets>();
    harness.host().engine_mut().record_turns();

    let first = harness.ask(tickets, &retext(1, "first"))?;
    let second = harness.ask(tickets, &retext(1, "second"))?;

    let texts: Vec<Option<Str>> = harness
        .answers(vec![first, second])?
        .into_iter()
        .map(|answered| match answered {
            Answered::Yes(TicketUpdated::Updated(row)) => Some(row.ticket),
            _ => None,
        })
        .collect();
    assert_eq!(texts, vec![Some(text!("first")), Some(text!("second"))]);
    assert_eq!(landed(&mut harness, tickets, 2)?, Landed { writes: 2, removals: 0 }, "the index is written twice");
    let index = saves.index();
    let kept: Vec<&str> = index.tickets.iter().map(|row| row.ticket.as_str()).collect();
    assert_eq!(kept, vec!["second"], "the change asked last lands last");

    Ok(())
}

/// What the store failed with over `saves`, on an engine set as `engine` says, a change asked as it began left unmade.
fn refused(saves: &Saves, engine: EngineSettings) -> Result<Unloaded, Unheard> {
    let mut harness = store(saves, engine)?;
    let tickets = harness.root::<Tickets>();
    let _ = harness.ask(tickets, &retext(1, "written over"))?;

    let lifecycle = harness.wait_until(|harness| {
        let lifecycle = harness.host().engine().lifecycle();

        Ok(matches!(lifecycle, Lifecycle::Unbooted(_) | Lifecycle::Stopped(_)).then_some(lifecycle))
    })?;
    // The index is answered on the chain the store's `begin` set off, which the program's boot may or may not wait on.
    let (Lifecycle::Unbooted(Unbooted::Failed(_, fault)) | Lifecycle::Stopped(Halted::Failed(_, fault))) = lifecycle
    else {
        panic!("the program stops as its store failed: {lifecycle:?}");
    };
    let Ok(Some(unloaded)) = fault.read::<Unloaded>(&mut Budget::new(64)) else {
        panic!("the store failed as its index was not taken in");
    };

    Ok(unloaded)
}

#[test]
fn an_index_that_cannot_be_read_or_decoded_fails_the_store_and_is_never_written_over() -> Result<(), Unheard> {
    // Catches an index `Files` failed to read, or one that does not decode, taken for no index: the store starting
    // empty, so its next save writes over every ticket on the disk and its next id names an image already there.
    let saves = Saves::new("unread");
    let mut padded = vec![seeded(1, 0); 16];
    for (at, row) in padded.iter_mut().enumerate() {
        row.id = u64::try_from(at).unwrap_or(u64::MAX) + 1;
    }
    indexed(&saves, 17, padded);
    let before = fs::read(saves.file("tickets/index.json")).ok();
    let index_bytes = before.as_ref().map_or(0, Vec::len);
    // `Files` refuses a file past the engine's budget for blobs, so the index fails to read on an engine whose budget
    // it is past.
    let small = EngineSettings { blob_bytes: u64::try_from(index_bytes / 2).unwrap_or(0), ..EngineSettings::default() };

    assert_eq!(refused(&saves, small)?, Unloaded::Unread);
    assert_eq!(fs::read(saves.file("tickets/index.json")).ok(), before, "the index is as it was");

    let garbled = Saves::new("garbled");
    garbled.put("tickets/index.json", b"{\"next_id\": 4, \"tickets\": [");
    assert_eq!(refused(&garbled, EngineSettings::default())?, Unloaded::Undecodable);
    let kept = fs::read(garbled.file("tickets/index.json")).ok();
    assert_eq!(kept.as_deref(), Some(&b"{\"next_id\": 4, \"tickets\": ["[..]), "the index is as it was");

    Ok(())
}

#[test]
fn every_sheet_is_fit_to_offer() {
    // Catches a flag that fits no field of its input, and a list no limit bounds (ADR-0037).
    // `update_ticket` answers with the single updated `TicketRow` rather than a multi-record listing.
    assert_eq!(unfit_sheets(&TicketsTools::sheets(), &["update_ticket"]), []);
}

/// The author `update_ticket` leaves on the comment `caller` makes with it on the ticket numbered 1.
fn comment_author(harness: &mut Harness<Headless>, caller: Caller) -> Result<Str, Unheard> {
    let update = UpdateTicket { ticket: None, comment: Some(text!("Seen")), ..retext(1, "").update };
    let input = harness.put(to_bytes(&update)?)?;
    let worker = TicketsTools::worker(harness.root::<TicketsTools>());
    let asked = harness.ask(worker, &Call { tool: text!("update_ticket"), input, caller })?;
    let Answered::Yes(Called::Output(output)) = harness.answer(asked)? else {
        panic!("the ticket is updated");
    };
    let row = harness.read(&output).map(|bytes| from_bytes::<TicketRow>(bytes, &mut Budget::new(1 << 16)));
    let Some(Ok(TicketRow { comments, .. })) = row else {
        panic!("the output is the updated ticket");
    };

    Ok(comments.last().map(|comment| comment.author.clone()).unwrap_or_default())
}

#[test]
fn a_comment_made_with_the_tool_is_by_who_called_it() -> Result<(), Unheard> {
    // Catches a session's comment signed as the owner's agent, or as another session.
    let saves = Saves::new("author");
    indexed(&saves, 2, vec![seeded(1, 0)]);
    let mut harness = store(&saves, EngineSettings::default())?;
    harness.add_root::<TicketsTools>(&(), TicketsToolsConfig)?;

    assert_eq!(comment_author(&mut harness, Caller::Owner)?, "agent");
    assert_eq!(comment_author(&mut harness, Caller::Session { session: 4 })?, "session:4");

    Ok(())
}
