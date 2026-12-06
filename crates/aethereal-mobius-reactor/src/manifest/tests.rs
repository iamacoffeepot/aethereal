//! The manifests as a bundle's constants write them, and as a host reads them back.

use super::*;
use crate::ReactorAdvanced;
use crate::samples::{Configured, Echo, Note, Posted, Tally, Totaled, module};
use crate::section::reactor::{self as reactors, DeclaredReactor};
use crate::section::view::{self as views, DeclaredView};
use aethereal_data::{Kind, KindId, to_bytes};
use alloc::vec;

crate::views!(Tally);
crate::reactors!(Echo, Configured);

const VIEWS: &[&DeclaredView] = &[&DeclaredView::of::<Tally>()];
const VIEW_ROOM: usize = views::room(VIEWS);
const VIEWS_LEN: usize = views::len::<VIEW_ROOM>(VIEWS);
const VIEW_SECTION: [u8; VIEWS_LEN] = views::bytes::<VIEWS_LEN, VIEW_ROOM>(VIEWS);

const REACTORS: &[&DeclaredReactor] = &[&DeclaredReactor::of::<Echo>(), &DeclaredReactor::of::<Configured>()];
const REACTOR_ROOM: usize = reactors::room(REACTORS);
const REACTORS_LEN: usize = reactors::len::<REACTOR_ROOM>(REACTORS);
const REACTOR_SECTION: [u8; REACTORS_LEN] = reactors::bytes::<REACTORS_LEN, REACTOR_ROOM>(REACTORS);

/// The manifest of the sample view bundle, as a native caller makes it from the views' types.
fn view_manifest() -> ViewBundleManifest {
    ViewBundleManifest { views: vec![ViewManifest::of::<Tally>()] }
}

/// The manifest of the sample reactor bundle, as a native caller makes it from the reactors' types.
fn reactor_manifest() -> ReactorBundleManifest {
    ReactorBundleManifest { reactors: vec![ReactorManifest::of::<Echo>(), ReactorManifest::of::<Configured>()] }
}

/// A module whose section `name` is the plain bytes of `manifest`.
fn module_of<T: Plain>(name: &str, manifest: &T) -> Vec<u8> {
    let Ok(bytes) = to_bytes(manifest) else {
        panic!("a manifest encodes")
    };
    module(name, &bytes)
}

#[test]
fn a_section_written_in_a_constant_is_the_manifest_its_views_or_reactors_make() {
    // Catches the constant writers and the manifests' plain layouts drifting apart: a field written out of order, a
    // subscription, read view, emission, or config schema written other than `Plain` encodes it.
    assert_eq!(to_bytes(&view_manifest()), Ok(VIEW_SECTION.to_vec()));
    assert_eq!(to_bytes(&reactor_manifest()), Ok(REACTOR_SECTION.to_vec()));
}

#[test]
fn a_modules_manifest_reads_back_and_finds_each_view_and_reactor() {
    // Catches a reader that reads another section, or a lookup that finds a view or a reactor by another's name.
    let Ok(read) = read_view_manifest(&module(VIEW_SECTION_NAME, &VIEW_SECTION)) else {
        panic!("the view section reads back");
    };
    assert_eq!(read, view_manifest());
    assert_eq!(read.view(&Tally::NAME).map(|view| view.answer.kind_id), Some(KindId::of::<Totaled>()));
    assert_eq!(read.view(&ViewName::new("absent")), None);

    let Ok(read) = read_reactor_manifest(&module(REACTOR_SECTION_NAME, &REACTOR_SECTION)) else {
        panic!("the reactor section reads back");
    };
    assert_eq!(read, reactor_manifest());
    assert_eq!(read.reactor(&Echo::NAME).map(|reactor| reactor.reads.clone()), Some(vec![Tally::NAME]));
    assert_eq!(
        read.reactor(&Echo::NAME).map(|reactor| reactor.emits.clone()),
        Some(vec![Emission::Event(Posted::KEY)])
    );
    assert_eq!(read.reactor(&Echo::NAME).and_then(|reactor| reactor.config.as_ref()), None);
    assert_eq!(
        read.reactor(&Configured::NAME).map(|reactor| reactor.subscribes.clone()),
        Some(vec![Subscription::Artifact(Note::KEY)])
    );
    assert_eq!(
        read.reactor(&Configured::NAME).and_then(|reactor| reactor.config.as_ref().map(|schema| schema.kind_key)),
        Some(Note::KEY)
    );
    assert_eq!(read.reactor(&ReactorName::new("absent")), None);
    assert_eq!(
        read_reactor_manifest(&module(VIEW_SECTION_NAME, &VIEW_SECTION)),
        Err(ManifestError::Missing { section: REACTOR_SECTION_NAME })
    );
}

#[test]
fn a_manifest_misstating_a_kind_declaring_reserved_or_naming_one_twice_is_refused() {
    // Catches a reader that trusts the ids a manifest states, allows a reactor to declare host-reserved emissions,
    // or takes the first of two views or reactors of one name.
    let mut misstated = view_manifest();
    misstated.views[0].query.kind_id = KindId::of::<Totaled>();
    let mut misstated_config = reactor_manifest();
    if let Some(config) = &mut misstated_config.reactors[1].config {
        config.kind_id = KindId::of::<Totaled>();
    }
    let mut reserved_emit = reactor_manifest();
    reserved_emit.reactors[0].emits.push(Emission::Event(ReactorAdvanced::KEY));
    let mut repeated_view = view_manifest();
    repeated_view.views.push(ViewManifest::of::<Tally>());
    let mut repeated_reactor = reactor_manifest();
    repeated_reactor.reactors[1].name = Echo::NAME;

    assert_eq!(
        read_view_manifest(&module_of(VIEW_SECTION_NAME, &misstated)),
        Err(ManifestError::Misstated { view: Tally::NAME })
    );
    assert_eq!(
        read_reactor_manifest(&module_of(REACTOR_SECTION_NAME, &misstated_config)),
        Err(ManifestError::MisstatedReactor { reactor: Configured::NAME })
    );
    assert_eq!(
        read_reactor_manifest(&module_of(REACTOR_SECTION_NAME, &reserved_emit)),
        Err(ManifestError::MisstatedReactor { reactor: Echo::NAME })
    );
    assert_eq!(
        read_view_manifest(&module_of(VIEW_SECTION_NAME, &repeated_view)),
        Err(ManifestError::RepeatedView { view: Tally::NAME })
    );
    assert_eq!(
        read_reactor_manifest(&module_of(REACTOR_SECTION_NAME, &repeated_reactor)),
        Err(ManifestError::RepeatedReactor { reactor: Echo::NAME })
    );
}
