//! Tests for hub [`Tickets`] persistence, filtering, image readback, context, comments, updates, and deletion.

use super::{
    ApplyUpdateTicket, DeleteTicket, ListTickets, ReadTicket, TicketDeleted, TicketGot, TicketUpdated, Tickets,
    TicketsListed, TicketsSettings, TicketsTools, UpdateTicket,
};
use aethereal_actor::Answered;
use aethereal_chassis_headless::Headless;
use aethereal_chassis_headless::waiting::{self, BUDGET};
use aethereal_link::{TicketContext, TicketMarkup, TicketRow, TicketStatus};
use aethereal_substrate::Host;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_tools::{CommandLine, FlagsFault, Tool};
use std::path::PathBuf;
use std::{env, fs, process};

struct TempTicketsDir(PathBuf);

impl TempTicketsDir {
    fn new(name: &str) -> Self {
        let dir = env::temp_dir().join(format!("aethereal-hub-tickets-{}-{name}", process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp tickets dir created");

        Self(dir)
    }
}

impl Drop for TempTicketsDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
#[allow(clippy::too_many_lines, reason = "end-to-end persistence and reload scenario")]
fn saves_lists_reads_updates_comments_reloads_and_deletes_visual_tickets() -> Result<(), Unheard> {
    // Catches broken PNG persistence, index reload loss across restarts, label/status filtering bugs, missing markup or
    // comment persistence, or stale files left behind on delete.
    let dir = TempTicketsDir::new("roundtrip");
    let settings = TicketsSettings { dir: dir.0.to_string_lossy().into_owned(), most_image_bytes: 1 << 20 };

    let sample_png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3, 4];

    let seeded = TicketRow {
        id: 1,
        created_unix_secs: 1_700_000_000,
        engine: String::from("corkboard"),
        labels: vec![String::from("overlay"), String::from("tabs")],
        ticket: String::from("Close button needed"),
        status: TicketStatus::Open,
        resolution: String::new(),
        width: 1280,
        height: 720,
        image_bytes: u64::try_from(sample_png.len()).expect("len"),
        context: TicketContext {
            logical_width: 1280.0,
            logical_height: 720.0,
            scale: 1.0,
            paused: true,
            engine_nanos: 42_000,
            markup: vec![TicketMarkup::Box {
                colour: String::from("red"),
                min_x: 0.1,
                min_y: 0.2,
                max_x: 0.3,
                max_y: 0.4,
            }],
            screens_json: String::from("[\"overlay\",\"paint-tickets\"]"),
            upgrades_json: String::new(),
            recent_logs: vec![String::from("sample warning")],
            scene_json: String::new(),
        },
        comments: Vec::new(),
    };
    let index = super::jobs::TicketIndex { next_id: 2, tickets: vec![seeded] };
    let json = super::jobs::encode_index(&index).expect("encode index");
    fs::write(dir.0.join("index.json"), &json).expect("write index.json");
    fs::write(dir.0.join("1.png"), &sample_png).expect("write 1.png");

    {
        let program = Headless::program().root_with::<Tickets>(settings.clone());
        let mut harness = Harness::of(program)?;
        let tickets = harness.root::<Tickets>();

        // Wait until LoadIndex finishes and ListTickets sees ticket #1.
        let mut listed = Vec::new();
        waiting::until(BUDGET, || {
            harness.step();
            if let Ok(asked) =
                harness.ask(tickets, &ListTickets { label: Some(String::from("TABS")), status: None, limit: None })
                && let Ok(Answered::Yes(TicketsListed { tickets: found, omitted: 0 })) = harness.answer(asked)
                && !found.is_empty()
            {
                listed = found;
                return true;
            }
            false
        });
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, 1);
        assert_eq!(listed[0].markup_count, 1);
        assert_eq!(listed[0].comment_count, 0);

        // `limit: Some(0)` reports the matching ticket in `omitted` (ADR-0037).
        let ask_bounded = harness.ask(tickets, &ListTickets { label: None, status: None, limit: Some(0) })?;
        assert_eq!(harness.answer(ask_bounded)?, Answered::Yes(TicketsListed { tickets: Vec::new(), omitted: 1 }));

        // ReadTicket returns exact PNG bytes + full context.
        let ask_read = harness.ask(tickets, &ReadTicket { id: 1 })?;
        let Answered::Yes(TicketGot::WithImage { ticket, png }) = harness.answer(ask_read)? else {
            panic!("expected TicketGot::WithImage");
        };
        assert_eq!(ticket.id, 1);
        assert_eq!(ticket.context.markup.len(), 1);
        assert_eq!(ticket.context.recent_logs, vec!["sample warning"]);
        assert_eq!(harness.read(&png).expect("png bytes"), sample_png.as_slice());

        // UpdateTicket edits text, adds/removes labels, appends a comment, marks resolved.
        let ask_update = harness.ask(
            tickets,
            &ApplyUpdateTicket {
                author: String::from("session:3"),
                update: UpdateTicket {
                    id: 1,
                    ticket: Some(String::from("Updated ticket text")),
                    add_labels: Some(vec![String::from("done")]),
                    remove_labels: Some(vec![String::from("tabs")]),
                    status: Some(String::from("resolved")),
                    resolution: Some(String::from("Fixed in PR")),
                    author: None,
                    comment: Some(String::from("Implemented close button")),
                },
            },
        )?;
        let Answered::Yes(TicketUpdated::Updated(updated)) = harness.answer(ask_update)? else {
            panic!("expected TicketUpdated::Updated");
        };
        assert_eq!(updated.ticket, "Updated ticket text");
        assert_eq!(updated.labels, vec!["overlay", "done"]);
        assert_eq!(updated.status, TicketStatus::Resolved);
        assert_eq!(updated.resolution, "Fixed in PR");
        assert_eq!(updated.comments.len(), 1);
        assert_eq!(updated.comments[0].author, "session:3");
        assert_eq!(updated.comments[0].body, "Implemented close button");

        waiting::until(BUDGET, || {
            harness.step();
            fs::read_to_string(dir.0.join("index.json"))
                .ok()
                .is_some_and(|text| text.contains("Implemented close button"))
        });
    }

    // Reload a fresh Tickets actor from disk, confirm updated ticket + comment persisted, then delete it.
    {
        let program = Headless::program().root_with::<Tickets>(settings);
        let mut harness = Harness::of(program)?;
        let tickets = harness.root::<Tickets>();

        let mut loaded = Vec::new();
        waiting::until(BUDGET, || {
            harness.step();
            if let Ok(asked) =
                harness.ask(tickets, &ListTickets { label: None, status: Some(String::from("resolved")), limit: None })
                && let Ok(Answered::Yes(TicketsListed { tickets: found, omitted: 0 })) = harness.answer(asked)
                && !found.is_empty()
            {
                loaded = found;
                return true;
            }
            false
        });
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].comment_count, 1);

        let ask_del = harness.ask(tickets, &DeleteTicket { id: 1 })?;
        assert_eq!(harness.answer(ask_del)?, Answered::Yes(TicketDeleted::Deleted));

        waiting::until(BUDGET, || {
            harness.step();
            !dir.0.join("1.png").exists()
        });
    }

    Ok(())
}

#[test]
fn every_sheet_s_flags_fit_its_input() {
    // Catches a `#[flag]` an `Offer` refuses (`Offered::BadFlags`): the tool would be missing from the hub, and nothing
    // would answer when it is called.
    let sheets = TicketsTools::sheets();
    let refused: Vec<(&str, FlagsFault)> = sheets
        .iter()
        .filter_map(|sheet| CommandLine::of(sheet).err().map(|fault| (sheet.name.as_str(), fault)))
        .collect();

    assert!(refused.is_empty(), "{refused:?}");
}

#[test]
fn every_list_sheet_is_bounded() {
    // Catches a tool whose output carries an unbounded sequence without a limit and omitted count (ADR-0037).
    let sheets = TicketsTools::sheets();
    let refused: Vec<(&str, aethereal_tools::ListBoundFault)> = sheets
        .iter()
        // `update_ticket` answers with the single updated `TicketRow` rather than a multi-record listing.
        .filter(|sheet| !&["update_ticket"].contains(&sheet.name.as_str()))
        .filter_map(|sheet| aethereal_tools::list_bound(sheet).err().map(|fault| (sheet.name.as_str(), fault)))
        .collect();

    assert!(refused.is_empty(), "{refused:?}");
}
