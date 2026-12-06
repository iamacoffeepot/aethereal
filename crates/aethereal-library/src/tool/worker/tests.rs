//! The library's tools' tests: their sheets, and what `upgrades` reads from what the engine records of the moves.

use super::LibraryTool;
use crate::{BehindGuest, GuestStanding, GuestWaits, HeadRecord, Upgrading};
use aethereal_actor::{ActorName, Behind, HeadMoves, Standing, Standings, WaitsOn};
use aethereal_data::{ActorPath, KindName, PathSegment, Str, text};
use aethereal_tools::{CommandLine, FlagsFault, Tool};

const HUD: KindName = KindName::new("aether.test.hud");
const MAP: KindName = KindName::new("aether.test.map");

/// The group of the publish `publish`, standing so, by its guest of the kind `kind` at the root keyed `key`.
fn behind(kind: KindName, key: u64, publish: u64, standing: Standing) -> Behind {
    let actor = ActorName::Path(ActorPath::from_root(&PathSegment::new(kind.clone(), &key)));

    Behind { actor, kind, publish, standing }
}

/// A group's standing as `upgrades` gives it, waiting `steps` steps for what `on` says.
const fn waiting(on: GuestWaits, steps: u32) -> GuestStanding {
    GuestStanding::Waiting { on, steps }
}

/// The name `upgrades` gives the guest of the kind `kind` at the root keyed `key`.
fn named(kind: KindName, key: u64) -> Str {
    Str::from_owned(ActorPath::from_root(&PathSegment::new(kind, &key)).to_string())
}

#[test]
fn upgrades_reads_every_head_s_moves_and_every_group_behind_with_where_it_stands() {
    // Catches a head's count of moves, the fields its movers' old states lacked, or its publish's number lost on the
    // way to the agent; and a group that waits on a guest or is parked dropped, read as another standing, given another
    // guest, kind or publish, or its steps, what it waits for, or its reason lost.
    let reason = String::from("take_over: save missing");
    let standings = Standings {
        heads: vec![
            HeadMoves { kind: HUD, publish: 4, moved: 2, absent: vec![String::from("show_cooldowns")] },
            HeadMoves { kind: MAP, publish: 5, moved: 0, absent: Vec::new() },
        ],
        behind: vec![
            behind(HUD, 2, 3, Standing::Parked { reason: reason.clone() }),
            behind(HUD, 1, 4, Standing::Waiting { on: WaitsOn::Later, steps: 3 }),
            behind(MAP, 3, 5, Standing::Waiting { on: WaitsOn::Mail, steps: 1 }),
            behind(MAP, 4, 6, Standing::Waiting { on: WaitsOn::Ask, steps: 2 }),
        ],
    };

    let upgrading = Upgrading::of(&standings);

    let heads = vec![
        HeadRecord { kind: HUD, publish: 4, moved: 2, absent: vec![text!("show_cooldowns")] },
        HeadRecord { kind: MAP, publish: 5, moved: 0, absent: Vec::new() },
    ];
    let guests = vec![
        BehindGuest {
            actor: named(HUD, 2),
            kind: HUD,
            publish: 3,
            standing: GuestStanding::Parked { reason: Str::copy_str(&reason) },
        },
        BehindGuest { actor: named(HUD, 1), kind: HUD, publish: 4, standing: waiting(GuestWaits::Later, 3) },
        BehindGuest { actor: named(MAP, 3), kind: MAP, publish: 5, standing: waiting(GuestWaits::Mail, 1) },
        BehindGuest { actor: named(MAP, 4), kind: MAP, publish: 6, standing: waiting(GuestWaits::Ask, 2) },
    ];
    assert_eq!(upgrading, Upgrading { heads, guests });
}

#[test]
fn every_sheet_s_flags_fit_its_input() {
    // Catches a `#[flag]` an `Offer` refuses (`Offered::BadFlags`): the tool would be missing from a running engine,
    // and nothing would answer when it is called.
    let sheets = LibraryTool::sheets();
    let refused: Vec<(&str, FlagsFault)> = sheets
        .iter()
        .filter_map(|sheet| CommandLine::of(sheet).err().map(|fault| (sheet.name.as_str(), fault)))
        .collect();

    assert!(refused.is_empty(), "{refused:?}");
}

#[test]
fn every_list_sheet_is_bounded() {
    // Catches a tool whose output carries an unbounded sequence without a limit and omitted count (ADR-0037).
    let sheets = LibraryTool::sheets();
    let refused: Vec<(&str, aethereal_tools::ListBoundFault)> = sheets
        .iter()
        // `upgrades` returns one entry per published kind head and waiting guest group.
        .filter(|sheet| !&["upgrades"].contains(&sheet.name.as_str()))
        .filter_map(|sheet| aethereal_tools::list_bound(sheet).err().map(|fault| (sheet.name.as_str(), fault)))
        .collect();

    assert!(refused.is_empty(), "{refused:?}");
}
