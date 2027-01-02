//! [`Boot`](super::Boot) over the journal of an earlier launch: what the user deployed stays live, and the rest is this
//! binary's (Bloomery ADR-0003, §2.3).

use crate::runtime::release::{
    BUNDLED_GUESTS, BundledGuests, PONG_STAGE_KEY, SANDBOX_STAGE_KEY, bundled_programs_wasm, bundled_views_wasm,
};
use crate::runtime::tests::booting::{
    BootProbe, append, booted, deploy_module, journal_deploy, launch_with_boot, launch_with_rebuild_stub, launched,
    versioned,
};
use crate::runtime::{ACTIVE_REACTORS, BootSettings, RELEASE_HEAD, Release, Stage, TREE_PROGRAMS_KEY};
use crate::tests::Bench;
use aethereal_bloomery_effects::lifecycle::Booted;
use aethereal_bloomery_journal::harness::{artifact, log};
use aethereal_bloomery_journal::memory::Memory;
use aethereal_bloomery_journal::{Batch, Blob, Cause, Entry, Head, HeadBinding, HeadMoved, Heads, Journaled};
use aethereal_bloomery_reactor::{ReactorSet, ViewName, ViewRef};
use aethereal_bloomery_stage::{ACTIVE_STAGES, StageSet};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_data::{Decode, FixedStr, Kind, KindName, text};
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_ui::DefaultPin;
use std::collections::BTreeMap;
use std::sync::Arc;

fn key(name: &str) -> FixedStr<64> {
    FixedStr::try_from(name).expect("a key")
}

/// What `head` points at in `harness`'s journal.
fn pointed<K: Kind + Decode<Journaled>>(harness: &mut Harness<Bench>, head: Head<K>) -> Result<K, Unheard> {
    let mut heads = Heads::new();
    for entry in &log(harness)? {
        heads.apply(entry).expect("the head folds");
    }
    let HeadBinding::Current(reference) = heads.get(&head) else {
        panic!("the head is set");
    };

    artifact(harness, reference)
}

fn head_moves(entries: &[Entry]) -> usize {
    entries.iter().filter(|entry| entry.kind_key == HeadMoved::KEY).count()
}

#[test]
fn a_relaunch_moves_no_head_until_something_is_deployed_and_then_keeps_it() -> Result<(), Unheard> {
    // Catches a launch taking a stage deployed over a bundled one for a stale bundled one, and one that moves a head,
    // or records what it installed, again and again.
    let vault = Arc::new(Memory::default());
    let mut harness = launched(&vault, 1_000)?;
    let moves = head_moves(&log(&mut harness)?);
    drop(harness);

    let mut harness = launched(&vault, 2_000)?;
    assert_eq!(head_moves(&log(&mut harness)?), moves, "the same binary moves no head");
    let mine = deploy_module(&mut harness, PONG_STAGE_KEY, versioned(crate::Pong::WASM, "mine"))?;
    let moves = head_moves(&log(&mut harness)?);
    drop(harness);

    let mut harness = launched(&vault, 3_000)?;
    assert_eq!(pointed(&mut harness, ACTIVE_STAGES)?.bundles[&key(PONG_STAGE_KEY)], mine, "the change stays live");
    assert_eq!(head_moves(&log(&mut harness)?), moves, "nothing is put back");

    Ok(())
}

#[test]
fn a_journal_no_launch_recorded_its_guests_in_keeps_what_was_deployed_since_the_last_one() -> Result<(), Unheard> {
    // Catches the first launch to record what it installs, over a journal of a binary that did not, discarding what the
    // user deployed since, or keeping that binary's own guests as though the user had deployed them; and a stage that
    // an earlier launch had put back brought back, or what that launch left live lost with nothing said.
    let vault = Arc::new(Memory::default());
    let own = ViewName::new("user.view");
    let [views, programs] =
        [bundled_views_wasm(), bundled_programs_wasm()].map(|wasm| wasm.expect("the guests are bundled"));

    // The sets of a binary before it, whose views, reactors, and programs were others.
    let mut harness = launch_with_boot(Arc::clone(&vault), 1_000, BootSettings::default())?;
    assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));
    let mut batch = Batch::new();
    let tree = batch.stage(&Tree::new(BTreeMap::new()))?;
    let source = batch.stage(&Commit { tree, parents: Vec::new(), message: text!("shipped"), author: None })?;
    let old_views = batch.stage(&Blob(versioned(views, "old")))?;
    let old_programs = batch.stage(&Blob(versioned(programs, "old")))?;
    let old_pong = batch.stage(&Blob(crate::Pong::WASM.to_vec()))?;
    let view = |name, bundle| (name, ViewRef { bundle, name });
    let old_view = ViewName::new("bloomery.builds_before");
    let mut set = ReactorSet { views: BTreeMap::from([view(old_view, old_views)]), ..ReactorSet::default() };
    let staged = batch.stage(&set)?;
    let mut release = Release {
        version: crate::runtime::ReleaseVersion::current(),
        source,
        programs: BTreeMap::from([(key(TREE_PROGRAMS_KEY), old_programs)]),
        screens: BTreeMap::new(),
        reactors: staged,
    };
    let staged_release = batch.stage(&release)?;
    let old_sandbox = batch.stage(&Blob(crate::Sandbox::WASM.to_vec()))?;
    let bundles = BTreeMap::from([(key(PONG_STAGE_KEY), old_pong), (key(SANDBOX_STAGE_KEY), old_sandbox)]);
    let stages = batch.stage(&StageSet { bundles: bundles.clone() })?;
    batch.event(&ACTIVE_REACTORS.move_to(staged).into_event(), Cause::Seed)?;
    batch.event(&ACTIVE_STAGES.move_to(stages).into_event(), Cause::Seed)?;
    batch.event(&RELEASE_HEAD.move_to(staged_release).into_event(), Cause::Seed)?;
    batch.event(&Booted { started_millis: 1_500 }, Cause::Seed)?;
    append(&mut harness, &batch)?;

    // Two stages deployed, and both put back in the set by the next launch of that binary, which published the last again.
    for (target, wasm, kind) in [
        (PONG_STAGE_KEY, crate::Pong::WASM, "bloomery.pong"),
        (SANDBOX_STAGE_KEY, crate::Sandbox::WASM, "test.sandbox"),
    ] {
        journal_deploy(&mut harness, target, versioned(wasm, "mine"), &[KindName::new(kind)])?;
    }
    let mut batch = Batch::new();
    batch.event(&Booted { started_millis: 1_700 }, Cause::Seed)?;
    append(&mut harness, &batch)?;

    // A view of the user's and a change to the programs, deployed since.
    let mut batch = Batch::new();
    let my_programs = batch.stage(&Blob(versioned(programs, "mine")))?;
    set.views.extend([view(own, old_views)]);
    release.reactors = batch.stage(&set)?;
    release.programs.insert(key(TREE_PROGRAMS_KEY), my_programs);
    let staged_release = batch.stage(&release)?;
    batch.event(&ACTIVE_REACTORS.move_to(release.reactors).into_event(), Cause::Seed)?;
    batch.event(&RELEASE_HEAD.move_to(staged_release).into_event(), Cause::Seed)?;
    append(&mut harness, &batch)?;
    drop(harness);

    let mut harness = launch_with_rebuild_stub(vault, 2_000, BootSettings::default(), None)?;
    assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));
    let set = pointed(&mut harness, ACTIVE_REACTORS)?;
    let release = pointed(&mut harness, RELEASE_HEAD)?;
    let installed: BundledGuests = pointed(&mut harness, BUNDLED_GUESTS)?;
    assert_eq!(set.views.get(&own).map(|view| view.bundle), Some(old_views), "the user's own view is kept");
    assert!(!set.views.contains_key(&old_view), "the last binary's view goes, as this one does not ship it");
    assert!(
        installed.guests.reactors.views.iter().all(|(name, view)| set.views.get(name) == Some(view)),
        "this binary's views stand"
    );
    assert!(!installed.guests.reactors.views.is_empty());
    assert_eq!(release.programs[&key(TREE_PROGRAMS_KEY)], my_programs, "the user's programs are kept");
    let mut stages = pointed(&mut harness, ACTIVE_STAGES)?.bundles;
    stages.retain(|key, _| bundles.contains_key(key));
    assert_eq!(stages, bundles, "the bundled stages stand");
    let probe = harness.root::<BootProbe>();
    let probe = harness.state(probe)?;
    assert!(probe.told_of("sandbox"), "what was live is kept, and cannot be rebuilt here");
    assert!(!probe.told_of("pong"), "what had been put back stays so");

    Ok(())
}
