use super::*;
use crate::{BlobId, Bytes, ErasedActorRef, Portability, ProtocolRef, SeatNumber, Seated, pins};
use aethereal_data::{
    ActorId, Bound, DEPTH_LIMIT, Encode, FieldNode, Plain, SchemaFault, SchemaNode, from_bytes, to_bytes,
};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

#[derive(Plain)]
struct SaveOne {
    slot: u8,
    label: String,
}

#[derive(Plain, Debug, PartialEq)]
struct Save {
    index: u8,
    title: String,
}

/// A HUD's state as its first version wrote it.
#[derive(Plain)]
struct HudOne {
    hp: u32,
    cooldowns: Vec<u32>,
    health: f32,
    save: SaveOne,
}

/// The HUD's next version: `cooldowns` removed, `hp` renamed, `show_cooldowns` new, and the rest reordered.
#[derive(Plain, Portability)]
struct Hud {
    save: Save,
    health: f32,
    show_cooldowns: bool,
    hit_points: u32,
}

/// Its health, as a version that changed the field's type without naming it anew wrote it.
#[derive(Plain)]
struct Counted {
    health: u32,
}

/// Two names, each well inside a read limit of 100 bytes and together past it.
#[derive(Plain, Portability)]
struct Names {
    first: String,
    second: String,
}

/// A state holding two references.
#[derive(Bound)]
struct Pictured {
    icon: Bytes,
    banner: Bytes,
}

/// Its next version, which keeps the icon and leaves the banner behind.
#[derive(Bound, Portability)]
struct Iconed {
    icon: Bytes,
}

/// Mail a screen's model is poked with.
#[derive(Plain)]
#[kind(name = "aether.test.poke")]
struct Poke;

/// Mail its model is shut with, which the model's next version takes as well.
#[derive(Plain)]
#[kind(name = "aether.test.shut")]
struct Shut;

/// The model a screen's first version refers to, which takes pokes.
type ModelOne = (Poke,);

/// The model its next version refers to, whose kinds changed: it takes shuts too.
type Model = (Poke, Shut);

/// A watch held inside a screen's first version.
#[derive(Bound)]
struct WatchOne {
    target: ProtocolRef<ModelOne>,
    since: u32,
}

/// The watch as the next version holds it.
#[derive(Bound, Portability, Debug, PartialEq)]
struct Watch {
    target: ProtocolRef<Model>,
    since: u32,
}

/// The watch as a version that also widened `since` holds it.
#[derive(Bound)]
struct WatchWide {
    target: ProtocolRef<ModelOne>,
    since: u64,
}

/// A screen's state as its first version wrote it: references to its model, bare and nested.
#[derive(Bound)]
struct ScreenOne {
    model: ProtocolRef<ModelOne>,
    watchers: Vec<ProtocolRef<ModelOne>>,
    watch: WatchOne,
}

/// Its next version, which keeps every field while the model's kinds change.
#[derive(Bound, Portability)]
struct Screen {
    model: ProtocolRef<Model>,
    watchers: Vec<ProtocolRef<Model>>,
    watch: Watch,
}

/// Its next version, as one that reads its watch field by field.
#[derive(Bound, Portability)]
struct WatchedScreen {
    #[portable]
    watch: Watch,
}

/// Its watch, as a version that changed `since` beside the model's kinds wrote it.
#[derive(Bound)]
struct WidenedScreen {
    watch: WatchWide,
}

/// Its model, as a version that held it with no protocol wrote it.
#[derive(Bound)]
struct ErasedScreen {
    model: ErasedActorRef,
}

/// A player's settings as their first version wrote them.
#[derive(Plain)]
struct SettingsOne {
    volume: u8,
    theme: String,
}

/// The settings as a version that widened the volume wrote them.
#[derive(Plain)]
struct SettingsWide {
    volume: u16,
    theme: String,
}

/// What a player was doing, as the first version wrote it.
#[derive(Plain)]
enum ModeOne {
    Idle,
    Moving { speed: f32 },
    Paused(u32),
}

/// A player's preferences as their first version wrote them.
#[derive(Plain)]
struct PrefsOne {
    settings: SettingsOne,
    mode: ModeOne,
    name: String,
}

/// Its preferences with the settings widened.
#[derive(Plain)]
struct WidePrefs {
    settings: SettingsWide,
}

/// Its preferences as a version that held its settings as one number wrote them.
#[derive(Plain)]
struct NumberedPrefs {
    settings: u32,
}

/// The settings' next version: reordered, with `captions` new.
#[derive(Plain, Portability)]
struct Settings {
    theme: String,
    volume: u8,
    captions: bool,
}

/// What a player is doing in the next version: the variants reordered, so their selectors differ, `Moving` with a
/// field new, and no `Paused`.
#[derive(Plain, Portability)]
enum Mode {
    Moving { heading: f32, speed: f32 },
    Idle,
}

/// The preferences' next version, which reads its settings and its mode field by field.
#[derive(Plain, Portability)]
struct Prefs {
    name: String,
    #[portable]
    settings: Settings,
    #[portable]
    mode: Mode,
}

/// An old value as its own type wrote it, with the schema it was written with.
struct Old {
    written: Written,
    schema: SchemaNodes,
}

impl Old {
    /// `value` as its own type writes it.
    fn of<T: Encode<Within> + Schema>(value: &T) -> Self {
        let Ok(written) = Written::of(value) else {
            panic!("the old state is written");
        };

        Self { written, schema: SchemaNodes::of(&T::SHAPE) }
    }

    /// `T`'s portable form of it, read within `read_limit` bytes.
    fn read<T: Portability>(&self, read_limit: usize) -> Result<T::Form<'_>, TakeOverError> {
        T::read(&OldState::new(&self.written, &self.schema, read_limit))
    }
}

/// The actor at `id`, in a seat of the same number.
const fn seated(id: u64) -> Seated {
    Seated { id: ActorId::new(id), seat: SeatNumber::new(id) }
}

/// Each blob's net change of pins among `changes`.
fn net(changes: &[pins::Change], blob: BlobId) -> i64 {
    changes.iter().filter(|(id, _)| *id == blob).map(|(_, by)| by).sum()
}

/// The text of a JSON read.
fn text(json: Result<Option<Json>, TakeOverError>) -> Result<Option<String>, TakeOverError> {
    json.map(|json| json.map(|json| json.as_str().to_string()))
}

/// A schema of `levels` structs, each holding the next as its one field, and a boolean at the bottom, which a single
/// byte is a value of.
fn chain(levels: u32) -> SchemaNodes {
    let mut nodes = Vec::from([SchemaNode::Boolean]);
    for level in 0..levels {
        let fields = Vec::from([FieldNode { name: String::from("inner"), shape: level }]);
        nodes.push(SchemaNode::Struct { name: format!("Level{level}"), fields });
    }
    let Ok(bytes) = to_bytes(&nodes) else {
        panic!("the chain encodes");
    };
    let Ok(schema) = from_bytes::<SchemaNodes>(&bytes, &mut Budget::new(1 << 20)) else {
        panic!("the chain decodes");
    };

    schema
}

#[test]
fn each_field_is_read_by_its_name_whatever_the_old_state_held_around_it() {
    // Catches a field read from where its new version places it, or from the wrong bytes once a field before it was
    // removed; a field whose type was renamed inside, with fields renamed, taken for another; and a renamed field read
    // by its position or its type, which a version must name in `take_over` instead.
    let old = Old::of(&HudOne {
        hp: 30,
        cooldowns: Vec::from([4, 5, 6]),
        health: 40.5,
        save: SaveOne { slot: 2, label: String::from("north") },
    });

    let Ok(hud) = old.read::<Hud>(1024) else {
        panic!("the state moves");
    };

    assert_eq!(hud.save, Ok(Some(Save { index: 2, title: String::from("north") })));
    assert_eq!(hud.health, Ok(Some(40.5)));
    assert_eq!(hud.show_cooldowns, Ok(None));
    assert_eq!(hud.hit_points, Ok(None));
}

#[test]
fn a_field_of_another_layout_reads_as_a_mismatch_and_its_old_value_as_json() {
    // Catches a field matched by its name alone, so a `u32`'s bits are read as an `f32`; one read as absent, so its
    // value is replaced by a default no one chose; a mismatch that fails the whole read, so `take_over` never sees it;
    // and a changed field whose old value the new code cannot reach.
    let old = Old::of(&Counted { health: 1_000 });

    let Ok(hud) = old.read::<Hud>(1024) else {
        panic!("the state reads");
    };

    assert_eq!(hud.health, Err(TakeOverError::Mismatch { field: "health" }));
    assert_eq!(text(hud.json("health")), Ok(Some(String::from("1000"))));
}

#[test]
fn a_dropped_field_is_read_by_its_name_as_json() {
    // Catches a field the new type dropped that the new code cannot reach, one written from another field's bytes or
    // the schema's wrong node, and a missing field read as something.
    let old = Old::of(&HudOne {
        hp: 30,
        cooldowns: Vec::from([4, 5, 6]),
        health: 40.5,
        save: SaveOne { slot: 2, label: String::from("north") },
    });

    let Ok(hud) = old.read::<Hud>(1024) else {
        panic!("the state moves");
    };

    assert_eq!(text(hud.json("cooldowns")), Ok(Some(String::from("[4,5,6]"))));
    assert_eq!(text(hud.json("hp")), Ok(Some(String::from("30"))));
    assert_eq!(text(hud.json("stamina")), Ok(None));
}

#[test]
fn the_read_limit_holds_for_the_whole_state() {
    // Catches each field read within a limit of its own, so a state of many fields reads past the engine's limit.
    let old = Old::of(&Names { first: "a".repeat(60), second: "b".repeat(60) });

    let within = old.read::<Names>(200).map(|form| matches!((form.first, form.second), (Ok(Some(_)), Ok(Some(_)))));
    let past = old.read::<Names>(100).err();

    assert_eq!(within, Ok(true));
    assert!(matches!(past, Some(TakeOverError::Unreadable(DecodeError::BudgetExceeded { .. }))), "{past:?}");
}

#[test]
fn a_reference_kept_is_a_pin_of_its_own_and_one_left_behind_goes_with_the_old_state() {
    // Catches a reference read across with no pin of its own, freed once the old state goes; and a reference in a
    // field left behind kept pinned by the read, so its blob outlives the state that held it.
    let (icon, banner) = (BlobId::new(21, 3), BlobId::new(21, 4));
    pins::open(21, Vec::new());
    let value = Pictured { icon: Bytes::pin(icon), banner: Bytes::pin(banner) };
    let old = Old::of(&value);

    let read = old.read::<Iconed>(1024).map(|form| form.icon);
    drop((value, old));
    let kept = pins::close();
    let read_icon = read.as_ref().ok().and_then(|icon| icon.as_ref().ok()).and_then(Option::as_ref).map(Bytes::id);
    pins::open(21, Vec::new());
    drop(read);
    let released = pins::close();

    assert_eq!(read_icon, Some(icon));
    assert_eq!((net(&kept, icon), net(&kept, banner)), (1, 0));
    assert_eq!(net(&released, icon), -1);
}

#[test]
fn a_field_that_differs_only_in_its_references_protocols_is_read() {
    // Catches a field refused because the protocol its reference names changed with its kinds, though its bytes did
    // not: bare, inside a sequence, inside a struct read whole, and inside a struct read field by field, so a
    // comparison that forgets the protocol only at the top still refuses the nested ones.
    let old = Old::of(&ScreenOne {
        model: ProtocolRef::found(seated(1)),
        watchers: Vec::from([ProtocolRef::found(seated(2)), ProtocolRef::found(seated(3))]),
        watch: WatchOne { target: ProtocolRef::found(seated(4)), since: 9 },
    });

    let (Ok(screen), Ok(watched)) = (old.read::<Screen>(1024), old.read::<WatchedScreen>(1024)) else {
        panic!("the state moves");
    };
    let Ok(Some(watch)) = watched.watch else {
        panic!("the watch is read field by field");
    };

    assert_eq!(screen.model, Ok(Some(ProtocolRef::found(seated(1)))));
    assert_eq!(screen.watchers, Ok(Some(Vec::from([ProtocolRef::found(seated(2)), ProtocolRef::found(seated(3))]))));
    assert_eq!(screen.watch, Ok(Some(Watch { target: ProtocolRef::found(seated(4)), since: 9 })));
    assert_eq!((watch.target, watch.since), (Ok(Some(ProtocolRef::found(seated(4)))), Ok(Some(9))));
}

#[test]
fn a_field_that_differs_in_more_than_its_references_protocols_is_a_mismatch() {
    // Catches a comparison that stops looking once it meets a reference, so a field whose protocol and another part
    // both changed is read as the new type; and one that sees through the reference to the bytes it is written as, so
    // a reference no protocol was proven for is read as one proven for the model.
    let widened = Old::of(&WidenedScreen { watch: WatchWide { target: ProtocolRef::found(seated(4)), since: 9 } });
    let erased = Old::of(&ErasedScreen { model: ProtocolRef::<ModelOne>::found(seated(1)).erase() });

    let widened = widened.read::<Screen>(1024).map(|screen| screen.watch.err());
    let erased = erased.read::<Screen>(1024).map(|screen| screen.model.err());

    assert_eq!(widened, Ok(Some(TakeOverError::Mismatch { field: "watch" })));
    assert_eq!(erased, Ok(Some(TakeOverError::Mismatch { field: "model" })));
}

#[test]
fn a_field_added_inside_a_nested_value_is_absent_and_its_siblings_are_carried() {
    // Catches a nested value read whole by its layout, so a field added inside it refuses the whole value; one read by
    // position, so the reordered siblings swap; and a variant matched by its selector, which the reordering changed,
    // instead of its name.
    let old = Old::of(&PrefsOne {
        settings: SettingsOne { volume: 7, theme: String::from("dark") },
        mode: ModeOne::Moving { speed: 2.5 },
        name: String::from("ana"),
    });

    let Ok(prefs) = old.read::<Prefs>(1024) else {
        panic!("the state moves");
    };
    let (Ok(Some(settings)), Ok(Some(mode))) = (prefs.settings, prefs.mode) else {
        panic!("the settings and the mode are read field by field");
    };
    let PortableMode::Moving { heading, speed } = mode else {
        panic!("the mode is moving");
    };

    assert_eq!(prefs.name, Ok(Some(String::from("ana"))));
    assert_eq!(
        (settings.theme, settings.volume, settings.captions),
        (Ok(Some(String::from("dark"))), Ok(Some(7)), Ok(None))
    );
    assert_eq!((heading, speed), (Ok(None), Ok(Some(2.5))));
}

#[test]
fn a_nested_field_of_another_layout_reads_as_a_mismatch_beside_its_siblings() {
    // Catches a nested field read by its name alone, so a `u16` is read as a `u8`; a mismatch inside a nested value
    // that refuses the whole value or the whole state, so `take_over` cannot keep its siblings; a nested value of
    // another shape, or an enum's variant the new type lacks, failing the whole read; and a nested field's old value
    // the new code cannot reach.
    let wide = Old::of(&WidePrefs { settings: SettingsWide { volume: 300, theme: String::from("dark") } });
    let numbered = Old::of(&NumberedPrefs { settings: 5 });
    let paused = Old::of(&PrefsOne {
        settings: SettingsOne { volume: 7, theme: String::from("dark") },
        mode: ModeOne::Paused(4),
        name: String::from("ana"),
    });

    let Ok(Ok(Some(settings))) = wide.read::<Prefs>(1024).map(|prefs| prefs.settings) else {
        panic!("the settings are read field by field");
    };
    let numbered = numbered.read::<Prefs>(1024).map(|prefs| prefs.settings.err());
    let paused = paused.read::<Prefs>(1024).map(|prefs| prefs.mode.err());

    assert_eq!(settings.volume, Err(TakeOverError::Mismatch { field: "volume" }));
    assert_eq!(settings.theme, Ok(Some(String::from("dark"))));
    assert_eq!(text(settings.json("volume")), Ok(Some(String::from("300"))));
    assert_eq!(numbered, Ok(Some(TakeOverError::Mismatch { field: "settings" })));
    assert_eq!(paused, Ok(Some(TakeOverError::Mismatch { field: "mode" })));
}

#[test]
fn an_old_schema_nested_past_the_depth_limit_does_not_read() {
    // Catches a read that follows a schema from a guest's section as deep as it nests, and a limit off by one, which
    // refuses a schema every other walk follows.
    let written = Written::new(Vec::from([1]), Vec::new());
    let (deepest, past) = (chain(DEPTH_LIMIT), chain(DEPTH_LIMIT + 1));

    let deepest = Names::read(&OldState::new(&written, &deepest, 1024)).map(|names| names.first);
    let past = Names::read(&OldState::new(&written, &past, 1024)).err();

    assert_eq!(deepest, Ok(Ok(None)));
    let too_deep = DecodeError::InvalidSchema { node: DEPTH_LIMIT + 1, fault: SchemaFault::TooDeep };
    assert_eq!(past, Some(TakeOverError::Unreadable(too_deep)));
}
