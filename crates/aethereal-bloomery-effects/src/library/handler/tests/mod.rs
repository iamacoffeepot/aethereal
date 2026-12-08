//! The handler on a bare engine beside the journal, the driver, and the library, its effects asked by programs the
//! driver runs on a native executor, and the modules they publish the library harness's native modules, so what the
//! library publishes is read in the engine's heads (ADR-0054, ADR-0064).

mod driving;

use super::{LibraryEffects, LibraryEffectsConfig};
use crate::driving::{Replaying, fault, result, run, run_staged, settle};
use crate::library::{PublishHolder, PublishModulesRequest, PublishOutcome, PublishedModule};
use aethereal_actor::{ActorRef, Answered, Guests, Services, Table, Unanswered};
use aethereal_bloomery_journal::memory::Memory;
use aethereal_bloomery_journal::{Batch, Blob, Journal, JournalConfig, Seq, Stored, Text, Vault, framing};
use aethereal_bloomery_program::{
    Driver, DriverSettings, EffectCall, EffectHandler, Executor, FaultReason, HandleEffect,
};
use aethereal_data::{ActorPath, Digest, Kind, KindId, KindName, PathSegment, text, to_bytes};
use aethereal_files::{Files, FilesConfig};
use aethereal_library::harness::{
    BARE, FIRST_LAMP, FirstLamp, Flick, NativeModules, SECOND_LAMP, SHADE, Shade, UNFIT, Watch, Watcher,
};
use aethereal_library::{Library, LibraryConfig};
use aethereal_substrate::harness::{Bench, Harness, Steps, Unheard};
use aethereal_substrate::{Engine, Inline, Jobs};
use core::num::NonZeroUsize;
use driving::{Digests, Garble, Guess, Mislabel, PROGRAMS, Publish};
use std::sync::Arc;

/// A rig running the file capability over no storage, the library over the harness's native modules, the journal over
/// `vault`, the driver over the [`Replaying`] executor, and the handler, recording its jobs, once the library has
/// found `Code` unavailable and opened.
fn rig(vault: Memory) -> Result<(Harness<Bench>, ActorRef<LibraryEffects>), Unheard> {
    let Ok(lamps) = NativeModules::lamps() else {
        panic!("the lamps' sections read back");
    };
    let vault: Arc<dyn Vault> = Arc::new(vault);
    let executor: Arc<dyn Executor> = Arc::new(Replaying(&PROGRAMS));
    let services = Services::none().with::<dyn Vault>(vault).with::<dyn Executor>(executor);
    let jobs: Arc<dyn Jobs> = Arc::new(Inline::new(Arc::new(services)));
    let setup = Engine::new(NonZeroUsize::MIN, 1 << 20, 0, 1 << 26, 0)
        .with_guests(lamps as Arc<dyn Guests>)
        .with_jobs(jobs)
        .add_root::<Files>(&(), FilesConfig);
    let Ok(setup) = setup else {
        panic!("the file capability is made");
    };
    let mut engine = setup.ready();
    let Ok(publisher) = engine.publisher() else {
        panic!("the engine hands out its publisher once");
    };
    engine.add_root::<Library>(&(), LibraryConfig { publisher })?;
    let mut harness = Harness::bare(engine)?;
    let journal = JournalConfig { most_artifact_bytes: 1 << 16, most_batch_events: 64, most_read_entries: 64 };
    let Ok(driver) = DriverSettings::default().config() else {
        panic!("the default settings fit a driver");
    };
    harness.add_root::<Journal>(&(), journal)?;
    harness.add_root::<Driver>(&(), driver)?;
    harness.add_root::<LibraryEffects>(&(), LibraryEffectsConfig)?;
    Steps::engine(harness.host()).record_jobs();
    settle(&mut harness);
    let effects = harness.root::<LibraryEffects>();

    Ok((harness, effects))
}

/// Commits a request to run [`Publish`] on `modules`, each staged as a blob beside it, and answers with the request's
/// position.
fn publish(harness: &mut Harness<Bench>, modules: &[&[u8]]) -> Result<Seq, Unheard> {
    run_staged::<Publish>(harness, &PROGRAMS, |batch| {
        let modules = modules.iter().map(|module| batch.stage(&Blob(module.to_vec()))).collect::<Result<_, _>>()?;
        batch.stage(&PublishModulesRequest { modules })
    })
}

/// What the run [`Publish`]ing `modules` came to, once it has settled.
fn published(harness: &mut Harness<Bench>, modules: &[&[u8]]) -> Result<PublishOutcome, Unheard> {
    let asked = publish(harness, modules)?;

    result::<PublishOutcome>(harness, asked)
}

/// The bytes of the head of the kind `kind`, and the number of the publish that made it, as of the last step.
fn head(harness: &mut Harness<Bench>, kind: &KindName) -> Option<(Vec<u8>, u64)> {
    let engine = Steps::engine(harness.host());
    let head = engine.head(kind)?;
    let (blob, number) = (head.blob().clone(), head.number());

    engine.blob(&blob).map(|bytes| (bytes.to_vec(), number))
}

/// The path of the root of the type `K`.
fn root_path<K: Kind>() -> ActorPath {
    ActorPath::from_root(&PathSegment::new(K::NAME, &()))
}

#[test]
fn modules_the_journal_keeps_are_published_as_one_group_and_a_second_publish_moves_a_kind_s_head() -> Result<(), Unheard>
{
    // Catches a module read from another reference than the one at its place, kinds answered for another module or
    // out of order, a group published as publishes of its own, and a second publish that keeps a head a kind has.
    let (mut harness, _) = rig(Memory::default())?;

    let first = published(&mut harness, &[FIRST_LAMP, SHADE])?;
    let PublishOutcome::Published { publish: number, made } = first else {
        panic!("the modules are published: {first:?}");
    };
    let expected = vec![
        PublishedModule { module: 0, kinds: vec![FirstLamp::NAME] },
        PublishedModule { module: 1, kinds: vec![Shade::NAME] },
    ];
    assert_eq!(made, expected);
    assert_eq!(head(&mut harness, &FirstLamp::NAME), Some((FIRST_LAMP.to_vec(), number)));
    assert_eq!(head(&mut harness, &Shade::NAME), Some((SHADE.to_vec(), number)));

    let second = published(&mut harness, &[SECOND_LAMP])?;
    let PublishOutcome::Published { publish: moved, made } = second else {
        panic!("the second build is published: {second:?}");
    };
    assert_eq!(made, vec![PublishedModule { module: 0, kinds: vec![FirstLamp::NAME] }]);
    assert!(moved > number);
    assert_eq!(head(&mut harness, &FirstLamp::NAME), Some((SECOND_LAMP.to_vec(), moved)), "the lamp's head moved");
    assert_eq!(head(&mut harness, &Shade::NAME), Some((SHADE.to_vec(), number)), "the shade's head stands");
    Ok(())
}

#[test]
fn a_publish_naming_no_module_is_answered_nothing_and_publishes_nothing() -> Result<(), Unheard> {
    // Catches an empty publish left waiting on reads that never come, or asked of the library as a group of none.
    let (mut harness, _) = rig(Memory::default())?;

    assert_eq!(published(&mut harness, &[])?, PublishOutcome::Nothing);
    assert_eq!(head(&mut harness, &FirstLamp::NAME), None);
    Ok(())
}

#[test]
fn a_reference_the_journal_keeps_no_blob_under_is_missing_at_its_place() -> Result<(), Unheard> {
    // Catches a digest the journal keeps nothing under, or keeps another kind under, read as a blob, so text or a
    // program's result is taken in as code; the place of another module named; and the modules read published
    // without the one that is missing.
    let (mut harness, _) = rig(Memory::default())?;
    let absent = Digest::of(b"no artifact has this digest");

    let asked = run_staged::<Guess>(&mut harness, &PROGRAMS, |batch| {
        let text = batch.stage(&Text(text!("not a module")))?;
        let lamp = batch.stage(&Blob(FIRST_LAMP.to_vec()))?;
        batch.stage(&Digests { digests: vec![lamp.digest(), text.digest()] })
    })?;
    let not_a_blob = result::<PublishOutcome>(&mut harness, asked)?;
    let asked = run::<Guess>(&mut harness, &PROGRAMS, &Digests { digests: vec![absent] })?;
    let missing = result::<PublishOutcome>(&mut harness, asked)?;

    assert_eq!(not_a_blob, PublishOutcome::BlobMissing { module: 1 });
    assert_eq!(missing, PublishOutcome::BlobMissing { module: 0 });
    assert_eq!(head(&mut harness, &FirstLamp::NAME), None, "the blob read is not published without the other");
    Ok(())
}

#[test]
fn bytes_the_journal_keeps_that_are_not_the_blob_named_are_corrupt() -> Result<(), Unheard> {
    // Catches bytes whose digest is not the reference's taken in as code, and bytes the journal checks whole that do
    // not read as a blob taken in as their raw bytes, or failing the run rather than answering it.
    let rotted = Digest::of(b"the bytes under this digest have changed");
    let rotted_bytes = Stored {
        kind_key: Blob::KEY,
        kind_id: KindId::of::<Blob>(),
        framed: framing::frame(KindId::of::<Blob>(), &to_bytes(&Blob(FIRST_LAMP.to_vec()))?),
    };
    let unreadable_payload = vec![0xff];
    let unreadable = framing::address(KindId::of::<Blob>(), &unreadable_payload);
    let unreadable_bytes = Stored {
        kind_key: Blob::KEY,
        kind_id: KindId::of::<Blob>(),
        framed: framing::frame(KindId::of::<Blob>(), &unreadable_payload),
    };

    for (digest, stored) in [(rotted, rotted_bytes), (unreadable, unreadable_bytes)] {
        let (mut harness, _) = rig(Memory::rotted(digest, stored))?;
        let asked = run::<Guess>(&mut harness, &PROGRAMS, &Digests { digests: vec![digest] })?;

        assert_eq!(result::<PublishOutcome>(&mut harness, asked)?, PublishOutcome::BlobCorrupt { module: 0 });
        assert_eq!(head(&mut harness, &FirstLamp::NAME), None);
    }
    Ok(())
}

#[test]
fn what_the_library_refuses_is_answered_as_it_refused_it() -> Result<(), Unheard> {
    // Catches a module the guests' host refuses, one that makes nothing, or two that make one kind answered as another
    // refusal, at another module's place, or as a failure of the run; and a refused group that moves a head.
    let (mut harness, _) = rig(Memory::default())?;

    let unfit = published(&mut harness, &[SHADE, UNFIT])?;
    let bare = published(&mut harness, &[SHADE, BARE])?;
    let twice = published(&mut harness, &[FIRST_LAMP, SECOND_LAMP])?;

    assert_eq!(unfit, PublishOutcome::Unfit { module: 1 });
    assert_eq!(bare, PublishOutcome::MakesNothing { module: 1 });
    assert_eq!(twice, PublishOutcome::Twice { kind: FirstLamp::NAME });
    assert_eq!(head(&mut harness, &Shade::NAME), None);
    assert_eq!(head(&mut harness, &FirstLamp::NAME), None);
    Ok(())
}

#[test]
fn a_publish_dropping_what_a_live_holder_relies_on_names_the_holder_and_its_kinds() -> Result<(), Unheard> {
    // Catches the holders the library names lost on the way to the program, read as another actor or another kind,
    // so the program cannot tell what to publish beside its module; and a refused group that moves a head.
    let (mut harness, _) = rig(Memory::default())?;
    let first = published(&mut harness, &[FIRST_LAMP])?;
    assert!(matches!(first, PublishOutcome::Published { .. }), "{first:?}");
    let Some(code) = Steps::engine(harness.host()).head(&FirstLamp::NAME).map(|head| head.blob().clone()) else {
        panic!("the lamp has a head");
    };
    let engine = Steps::engine(harness.host());
    engine.add_root_from::<FirstLamp>(&code, &(), &FirstLamp)?;
    engine.add_root::<Watcher>(&(), Watcher { at: root_path::<FirstLamp>() })?;
    let Some(watcher) = Table::resolve(Steps::engine(harness.host()).table(), &root_path::<Watcher>()) else {
        panic!("the watcher is live");
    };
    harness.tell(ActorRef::<Watcher>::found(watcher), &Watch)?;
    settle(&mut harness);

    let refused = published(&mut harness, &[SECOND_LAMP])?;

    let holder = PublishHolder { path: root_path::<Watcher>(), kinds: vec![KindId::of::<Flick>()] };
    assert_eq!(refused, PublishOutcome::Dependents { holders: vec![holder] });
    assert_eq!(head(&mut harness, &FirstLamp::NAME).map(|(bytes, _)| bytes), Some(FIRST_LAMP.to_vec()));
    Ok(())
}

#[test]
fn publishes_at_once_are_each_answered_their_own() -> Result<(), Unheard> {
    // Catches effects served one at a time, so a second waits on the first, and two effects' reads or answers crossed,
    // so one is published with the other's modules or answered with the other's refusal.
    let (mut harness, _) = rig(Memory::default())?;
    let absent = Digest::of(b"no artifact has this digest");

    let lamp = publish(&mut harness, &[FIRST_LAMP])?;
    let missing = run::<Guess>(&mut harness, &PROGRAMS, &Digests { digests: vec![absent] })?;
    let shade = publish(&mut harness, &[SHADE])?;
    settle(&mut harness);

    let lamp = result::<PublishOutcome>(&mut harness, lamp)?;
    let missing = result::<PublishOutcome>(&mut harness, missing)?;
    let shade = result::<PublishOutcome>(&mut harness, shade)?;
    let PublishOutcome::Published { publish: lamp_number, made: lamp_made } = lamp else {
        panic!("the lamp is published: {lamp:?}");
    };
    let PublishOutcome::Published { publish: shade_number, made: shade_made } = shade else {
        panic!("the shade is published: {shade:?}");
    };
    assert_eq!(lamp_made, vec![PublishedModule { module: 0, kinds: vec![FirstLamp::NAME] }]);
    assert_eq!(shade_made, vec![PublishedModule { module: 0, kinds: vec![Shade::NAME] }]);
    assert_ne!(lamp_number, shade_number, "each is a group of its own");
    assert_eq!(missing, PublishOutcome::BlobMissing { module: 0 });
    assert_eq!(head(&mut harness, &FirstLamp::NAME), Some((FIRST_LAMP.to_vec(), lamp_number)));
    assert_eq!(head(&mut harness, &Shade::NAME), Some((SHADE.to_vec(), shade_number)));
    Ok(())
}

#[test]
fn an_effect_of_another_kind_is_denied_and_one_that_does_not_read_is_failed() -> Result<(), Unheard> {
    // Catches a call of another kind's key, relayed for the publish's id, served as a publish; bytes that do not read
    // taken as one; and either left unanswered, so its run waits for good.
    let (mut harness, _) = rig(Memory::default())?;
    let request = PublishModulesRequest { modules: Vec::new() };

    let mislabeled = run::<Mislabel>(&mut harness, &PROGRAMS, &request)?;
    let denied = fault(&mut harness, mislabeled)?;
    let garbled = run::<Garble>(&mut harness, &PROGRAMS, &request)?;
    let failed = fault(&mut harness, garbled)?;

    assert_eq!(denied.reason, FaultReason::DisallowedEffect, "{}", denied.detail);
    assert_eq!(failed.reason, FaultReason::Failed, "{}", failed.detail);
    Ok(())
}

#[test]
fn an_effect_mailed_by_any_but_the_driver_is_refused_and_nothing_is_published() -> Result<(), Unheard> {
    // Catches a handler that serves whoever mails it an effect, so an actor that is not the driver, or a guest that
    // names its type, publishes the engine's code without any program asking.
    let (mut harness, effects) = rig(Memory::default())?;
    let mut batch = Batch::new();
    let Ok(lamp) = batch.stage(&Blob(FIRST_LAMP.to_vec())) else {
        panic!("the blob stages");
    };
    let request = PublishModulesRequest { modules: vec![lamp] };
    let call = EffectCall {
        kind_key: PublishModulesRequest::KEY,
        kind_id: KindId::of::<PublishModulesRequest>(),
        payload: to_bytes(&request)?,
    };
    let effect = HandleEffect { call: harness.put(to_bytes(&call)?)? };

    // The handler as the driver holds it, by the protocol it registered: an `ActorRef` of its type does not build.
    let asked = harness.ask(effects.protocol::<EffectHandler>(), &effect)?;

    assert_eq!(harness.answer(asked)?, Answered::No(Unanswered::Unreadable));
    settle(&mut harness);
    assert_eq!(head(&mut harness, &FirstLamp::NAME), None);
    Ok(())
}
