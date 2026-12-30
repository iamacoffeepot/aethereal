//! The library on a bare engine beside the file capability, its `Code` unavailable so it opens with no module, and its
//! guests' code the harness's native modules: what it publishes for a [`PublishBytes`] is read in the engine's heads,
//! and what it answered in the typed mail it answered (ADR-0054).

use crate::harness::{
    BARE, FIRST_LAMP, FirstLamp, Flick, NativeModules, SECOND_LAMP, SHADE, Shade, UNFIT, Watch, Watcher,
};
use crate::{BytesPublished, Holder, Library, LibraryConfig, MadeModule, PublishBytes};
use aethereal_actor::{ActorRef, Answered, Bytes, Entry, Guests, Services, Table};
use aethereal_data::{ActorPath, Budget, Kind, KindId, KindName, PathSegment, Plain, from_bytes};
use aethereal_files::{Files, FilesConfig};
use aethereal_substrate::harness::{Bench, Harness, Jobbed, Steps, Unheard};
use aethereal_substrate::{Engine, Inline, Jobs};
use core::num::NonZeroUsize;
use std::sync::Arc;

/// The guests' code of the harness's lamps.
fn lamps() -> Arc<dyn Guests> {
    let Ok(lamps) = NativeModules::lamps() else {
        panic!("the lamps' sections read back");
    };

    lamps
}

/// An engine whose guests' code is the harness's native modules and whose jobs run inline, its blocking turns pumped
/// by the test, with the file capability
/// over no mount and the library holding the engine's publisher: its harness, before any step.
fn unopened() -> Result<Harness<Bench>, Unheard> {
    let jobs: Arc<dyn Jobs> = Arc::new(Inline::new(Arc::new(Services::none())));
    let setup = Engine::new(NonZeroUsize::MIN, 1 << 20, 0, 1 << 26, 0)
        .with_guests(lamps())
        .with_jobs(jobs)
        .add_root::<Files>(&(), FilesConfig::default());
    let Ok(setup) = setup else {
        panic!("the file capability is made");
    };
    let mut engine = setup.ready();
    let Ok(publisher) = engine.publisher() else {
        panic!("the engine hands out its publisher once");
    };
    engine.add_root::<Library>(&(), LibraryConfig { publisher })?;
    let mut harness = Harness::bare(engine)?;
    Steps::engine(harness.host()).record_jobs();

    Ok(harness)
}

/// The engine of [`unopened`], settled, so the library has found `Code` unavailable and opened.
fn opened() -> Result<Harness<Bench>, Unheard> {
    let mut harness = unopened()?;
    settle(&mut harness);

    Ok(harness)
}

/// Settles the engine until no step hands out a job or a blocking turn: so each job run inline, each compiler's turn
/// pumped, and all that follows from their answers, has run.
fn settle(harness: &mut Harness<Bench>) {
    loop {
        harness.settle_blocking();
        let started = Steps::engine(harness.host())
            .take_jobbed()
            .into_iter()
            .any(|jobbed| matches!(jobbed, Jobbed::Started { .. }));
        if !started {
            return;
        }
    }
}

/// What the library answers a [`PublishBytes`] of `modules`, each put as a blob, once all it caused has run.
fn publish(harness: &mut Harness<Bench>, modules: &[&[u8]]) -> Result<BytesPublished, Unheard> {
    let library = harness.root::<Library>();
    let modules = modules.iter().map(|module| harness.put(module.to_vec())).collect::<Result<Vec<Bytes>, _>>()?;
    let asked = harness.ask(library, &PublishBytes { modules })?;
    settle(harness);
    let answered = harness.answer(asked)?;
    let Answered::Yes(published) = answered else {
        panic!("the library answers each publish: {answered:?}");
    };

    Ok(published)
}

/// The value of `P` the blob `bytes` holds.
fn read<P: Plain>(harness: &mut Harness<Bench>, bytes: &Bytes) -> Result<P, Unheard> {
    let Some(read) = harness.read(bytes).map(<[u8]>::to_vec) else {
        panic!("the answer's blob is held");
    };

    Ok(from_bytes(&read, &mut Budget::new(1 << 16))?)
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
fn modules_sent_are_published_as_one_group_and_a_second_publish_moves_a_kind_s_head() -> Result<(), Unheard> {
    // Catches modules sent published under a number of their own each, a module's kinds answered as another's or out
    // of the order sent, and a publish that, as `Defaults` does, keeps a head a kind already has.
    let mut harness = opened()?;

    let first = publish(&mut harness, &[FIRST_LAMP, SHADE])?;
    let BytesPublished::Published { publish: number, made } = first else {
        panic!("the modules are published: {first:?}");
    };
    let made: Vec<MadeModule> = read(&mut harness, &made)?;
    let expected = vec![
        MadeModule { module: 0, kinds: vec![FirstLamp::NAME] },
        MadeModule { module: 1, kinds: vec![Shade::NAME] },
    ];
    assert_eq!(made, expected);
    assert_eq!(head(&mut harness, &FirstLamp::NAME), Some((FIRST_LAMP.to_vec(), number)));
    assert_eq!(head(&mut harness, &Shade::NAME), Some((SHADE.to_vec(), number)), "one group, under one number");

    let second = publish(&mut harness, &[SECOND_LAMP])?;
    let BytesPublished::Published { publish: moved, .. } = second else {
        panic!("the second build is published: {second:?}");
    };
    assert!(moved > number);
    assert_eq!(head(&mut harness, &FirstLamp::NAME), Some((SECOND_LAMP.to_vec(), moved)), "the lamp's head moved");
    assert_eq!(head(&mut harness, &Shade::NAME), Some((SHADE.to_vec(), number)), "the shade's head stands");
    Ok(())
}

#[test]
fn nothing_sent_and_a_library_not_yet_open_publish_nothing() -> Result<(), Unheard> {
    // Catches an empty publish asked of the engine, which refuses it, and modules published before `Code` is, which
    // `Code` would then replace or clash with.
    let mut harness = unopened()?;

    let early = publish(&mut harness, &[FIRST_LAMP])?;
    let empty = publish(&mut harness, &[])?;

    assert!(matches!(early, BytesPublished::Unopened), "{early:?}");
    assert!(matches!(empty, BytesPublished::Nothing), "{empty:?}");
    assert_eq!(head(&mut harness, &FirstLamp::NAME), None);
    Ok(())
}

#[test]
fn a_module_refused_or_making_nothing_or_two_making_one_kind_publish_none_of_the_group() -> Result<(), Unheard> {
    // Catches a module the guests' host refuses, or one that makes nothing, passed over so its siblings are published
    // without it; another module's place named; and one of two modules that make a kind chosen as its head.
    let mut harness = opened()?;

    let unfit = publish(&mut harness, &[SHADE, UNFIT])?;
    let bare = publish(&mut harness, &[SHADE, BARE])?;
    let twice = publish(&mut harness, &[FIRST_LAMP, SECOND_LAMP])?;

    assert!(matches!(unfit, BytesPublished::Unfit { module: 1 }), "{unfit:?}");
    assert!(matches!(bare, BytesPublished::MakesNothing { module: 1 }), "{bare:?}");
    assert!(matches!(&twice, BytesPublished::Twice { kind } if *kind == FirstLamp::NAME), "{twice:?}");
    assert_eq!(head(&mut harness, &Shade::NAME), None);
    assert_eq!(head(&mut harness, &FirstLamp::NAME), None);
    Ok(())
}

#[test]
fn a_publish_dropping_what_a_live_holder_relies_on_names_the_holder_and_moves_no_head() -> Result<(), Unheard> {
    // Catches a refusal for dependents answered with no holder, another actor, or another kind than the one the group
    // drops, so the asker cannot tell what to end or publish beside it; and a refused group that moves a head.
    let mut harness = opened()?;
    let first = publish(&mut harness, &[FIRST_LAMP])?;
    assert!(matches!(first, BytesPublished::Published { .. }), "{first:?}");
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

    let refused = publish(&mut harness, &[SECOND_LAMP])?;

    let BytesPublished::Dependents { holders } = refused else {
        panic!("the group is refused for its dependents: {refused:?}");
    };
    let holders: Vec<Holder> = read(&mut harness, &holders)?;
    assert_eq!(holders, vec![Holder { path: root_path::<Watcher>(), kinds: vec![KindId::of::<Flick>()] }]);
    assert_eq!(head(&mut harness, &FirstLamp::NAME).map(|(bytes, _)| bytes), Some(FIRST_LAMP.to_vec()));
    Ok(())
}

#[test]
fn a_group_refused_for_one_module_stops_the_compilers_of_the_rest_so_none_hands_its_code_back() -> Result<(), Unheard> {
    // Catches a sibling of a module the guests' host refused compiled and handed back to a library that no longer
    // wants it, so what it compiled is dropped as the library's log records, rather than never compiled at all.
    let mut harness = opened()?;
    let library = harness.root::<Library>();
    let modules = [UNFIT, SHADE].map(|module| harness.put(module.to_vec()));
    let modules = modules.into_iter().collect::<Result<Vec<Bytes>, _>>()?;
    let asked = harness.ask(library, &PublishBytes { modules })?;
    harness.settle();
    let away = Steps::engine(harness.host()).blocking_in_flight().len();

    // The first compiler's turn alone runs, and its refusal lands while its sibling's turn still waits to run.
    harness.pump_one_blocking();
    harness.settle();
    settle(&mut harness);
    let answered = harness.answer(asked)?;

    assert_eq!(away, 2, "each module's compiler is away at once");
    assert!(matches!(answered, Answered::Yes(BytesPublished::Unfit { module: 0 })), "{answered:?}");
    let dropped =
        Steps::engine(harness.host()).log(library.seated()).filter(|entry| matches!(entry, Entry::Dropped(_))).count();
    assert_eq!(dropped, 0, "the sibling's compiler handed nothing back for the library to drop");
    Ok(())
}
