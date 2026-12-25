use super::*;
use crate::{
    BlobId, Bytes, ErasedActorRef, Portability, ProtocolRef, SeatNumber, Seated, Upgrade, Upgrades, actor, pins,
};
use aethereal_data::{
    ActorId, Bound, DEPTH_LIMIT, Encode, FieldNode, Plain, SchemaFault, SchemaNode, from_bytes, to_bytes,
};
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

/// A task as its first version wrote it: saving settings, or idle.
#[derive(Plain)]
enum TaskOne {
    Saving { settings: SettingsOne, attempt: u32 },
    Idle,
}

/// The task's next version, which reads the settings it saves field by field.
#[derive(Plain, Portability)]
enum Task {
    Saving {
        attempt: u32,
        #[portable]
        settings: Settings,
    },
    Idle,
}

/// A segment as its first version wrote it: its ends, by position.
#[derive(Plain)]
struct SegmentOne(u32, String);

/// The segment's next version, with a third position new.
#[derive(Plain, Portability)]
struct Segment(u32, String, bool);

/// A shape whose variants hold their fields by position, as its first version wrote it.
#[derive(Plain)]
enum ShapeOne {
    Dot,
    Pair(u8, String),
}

/// The shape's next version, whose pair holds a third field.
#[derive(Plain, Portability)]
enum Shape {
    Pair(u8, String, bool),
    Dot,
}

/// A state that keeps none of its old fields, which it reads only as JSON.
#[derive(Plain, Portability)]
struct Emptied;

/// What a player was doing in a version that named the pause's ticks: `Paused` changed from holding its field by
/// position to holding it by name.
#[derive(Plain, Portability)]
enum NamedMode {
    Idle,
    Moving { speed: f32 },
    Paused { ticks: u32 },
}

/// A state holding a reference to a model and one to a blob.
#[derive(Bound)]
struct Linked {
    model: ProtocolRef<ModelOne>,
    icon: Bytes,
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

    /// It as an old state, read within `read_limit` bytes.
    fn state(&self, read_limit: usize) -> OldState<'_> {
        OldState::new(&self.written, &self.schema, read_limit)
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
        let fields = Vec::from([FieldNode { name: aethereal_data::text!("inner"), shape: level }]);
        nodes.push(SchemaNode::Struct { name: aethereal_data::text!("Level{level}"), fields });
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

    let state = old.state(1024);
    let Ok(hud) = Hud::read(&state) else {
        panic!("the state moves");
    };

    assert_eq!(hud.form.save, Ok(Some(Save { index: 2, title: String::from("north") })));
    assert_eq!(hud.form.health, Ok(Some(40.5)));
    assert_eq!(hud.form.show_cooldowns, Ok(None));
    assert_eq!(hud.form.hit_points, Ok(None));
}

#[test]
fn a_field_of_another_layout_reads_as_a_mismatch_and_its_old_value_as_json() {
    // Catches a field matched by its name alone, so a `u32`'s bits are read as an `f32`; one read as absent, so its
    // value is replaced by a default no one chose; a mismatch that fails the whole read, so `take_over` never sees it;
    // and a changed field whose old value the new code cannot reach.
    let old = Old::of(&Counted { health: 1_000 });

    let state = old.state(1024);
    let Ok(hud) = Hud::read(&state) else {
        panic!("the state reads");
    };

    assert_eq!(hud.form.health, Err(TakeOverError::Mismatch { field: "health" }));
    assert_eq!(text(hud.values.json("health")), Ok(Some(String::from("1000"))));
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

    let state = old.state(1024);
    let Ok(hud) = Hud::read(&state) else {
        panic!("the state moves");
    };

    assert_eq!(text(hud.values.json("cooldowns")), Ok(Some(String::from("[4,5,6]"))));
    assert_eq!(text(hud.values.json("hp")), Ok(Some(String::from("30"))));
    assert_eq!(text(hud.values.json("stamina")), Ok(None));
}

#[test]
fn the_read_limit_holds_for_the_whole_state() {
    // Catches each field read within a limit of its own, so a state of many fields reads past the engine's limit.
    let old = Old::of(&Names { first: "a".repeat(60), second: "b".repeat(60) });

    let (within, past) = (old.state(200), old.state(100));

    let within =
        Names::read(&within).map(|names| matches!((names.form.first, names.form.second), (Ok(Some(_)), Ok(Some(_)))));
    let past = Names::read(&past).err();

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

    let state = old.state(1024);
    let read = Iconed::read(&state).map(|iconed| iconed.form.icon);
    drop(state);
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

    let (state, watched_state) = (old.state(1024), old.state(1024));
    let (Ok(screen), Ok(watched)) = (Screen::read(&state), WatchedScreen::read(&watched_state)) else {
        panic!("the state moves");
    };
    let Ok(Some(watch)) = watched.form.watch else {
        panic!("the watch is read field by field");
    };

    assert_eq!(screen.form.model, Ok(Some(ProtocolRef::found(seated(1)))));
    assert_eq!(
        screen.form.watchers,
        Ok(Some(Vec::from([ProtocolRef::found(seated(2)), ProtocolRef::found(seated(3))])))
    );
    assert_eq!(screen.form.watch, Ok(Some(Watch { target: ProtocolRef::found(seated(4)), since: 9 })));
    assert_eq!((watch.form.target, watch.form.since), (Ok(Some(ProtocolRef::found(seated(4)))), Ok(Some(9))));
}

#[test]
fn a_field_that_differs_in_more_than_its_references_protocols_is_a_mismatch() {
    // Catches a comparison that stops looking once it meets a reference, so a field whose protocol and another part
    // both changed is read as the new type; and one that sees through the reference to the bytes it is written as, so
    // a reference no protocol was proven for is read as one proven for the model.
    let widened = Old::of(&WidenedScreen { watch: WatchWide { target: ProtocolRef::found(seated(4)), since: 9 } });
    let erased = Old::of(&ErasedScreen { model: ProtocolRef::<ModelOne>::found(seated(1)).erase() });

    let (widened, erased) = (widened.state(1024), erased.state(1024));

    let widened = Screen::read(&widened).map(|screen| screen.form.watch.err());
    let erased = Screen::read(&erased).map(|screen| screen.form.model.err());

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

    let state = old.state(1024);
    let Ok(prefs) = Prefs::read(&state) else {
        panic!("the state moves");
    };
    let (Ok(Some(settings)), Ok(Some(mode))) = (prefs.form.settings, prefs.form.mode) else {
        panic!("the settings and the mode are read field by field");
    };
    let PortableMode::Moving { heading, speed } = mode.form else {
        panic!("the mode is moving");
    };

    assert_eq!(prefs.form.name, Ok(Some(String::from("ana"))));
    assert_eq!(
        (settings.form.theme, settings.form.volume, settings.form.captions),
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

    let (wide, numbered, paused) = (wide.state(1024), numbered.state(1024), paused.state(1024));

    let Ok(Ok(Some(settings))) = Prefs::read(&wide).map(|prefs| prefs.form.settings) else {
        panic!("the settings are read field by field");
    };
    let numbered = Prefs::read(&numbered).map(|prefs| prefs.form.settings.err());
    let paused = Prefs::read(&paused).map(|prefs| prefs.form.mode.err());

    assert_eq!(settings.form.volume, Err(TakeOverError::Mismatch { field: "volume" }));
    assert_eq!(settings.form.theme, Ok(Some(String::from("dark"))));
    assert_eq!(text(settings.values.json("volume")), Ok(Some(String::from("300"))));
    assert_eq!(numbered, Ok(Some(TakeOverError::Mismatch { field: "settings" })));
    assert_eq!(paused, Ok(Some(TakeOverError::Mismatch { field: "mode" })));
}

#[test]
fn an_old_schema_nested_past_the_depth_limit_does_not_read() {
    // Catches a read that follows a schema from a guest's section as deep as it nests, and a limit off by one, which
    // refuses a schema every other walk follows.
    let written = Written::new(Vec::from([1]), Vec::new());
    let (deepest, past) = (chain(DEPTH_LIMIT), chain(DEPTH_LIMIT + 1));

    let deepest = Names::read(&OldState::new(&written, &deepest, 1024)).map(|names| names.form.first);
    let past = Names::read(&OldState::new(&written, &past, 1024)).err();

    assert_eq!(deepest, Ok(Ok(None)));
    let too_deep = DecodeError::InvalidSchema { node: DEPTH_LIMIT + 1, fault: SchemaFault::TooDeep };
    assert_eq!(past, Some(TakeOverError::Unreadable(too_deep)));
}

#[test]
fn a_portable_field_inside_a_variant_is_read_field_by_field() {
    // Catches `#[portable]` honoured on a struct's fields but not on a variant's, so the variant's settings are read
    // whole by their layout and the field added inside them refuses the whole value.
    let old =
        Old::of(&TaskOne::Saving { settings: SettingsOne { volume: 7, theme: String::from("dark") }, attempt: 2 });

    let state = old.state(1024);
    let Ok(task) = Task::read(&state) else {
        panic!("the task moves");
    };
    let PortableTask::Saving { attempt, settings: Ok(Some(settings)) } = task.form else {
        panic!("the task is saving, its settings read field by field");
    };

    assert_eq!(attempt, Ok(Some(2)));
    assert_eq!(
        (settings.form.theme, settings.form.volume, settings.form.captions),
        (Ok(Some(String::from("dark"))), Ok(Some(7)), Ok(None))
    );
}

#[test]
fn fields_held_by_position_are_read_by_their_position() {
    // Catches a tuple struct's or a tuple variant's fields named other than by their position, so they are all absent
    // or swapped; and a form that holds a position of its own, so the user's fields no longer destructure by position.
    let segment = Old::of(&SegmentOne(4, String::from("end")));
    let shape = Old::of(&ShapeOne::Pair(3, String::from("x")));

    let (segment, shape) = (segment.state(1024), shape.state(1024));
    let (Ok(segment), Ok(shape)) = (Segment::read(&segment), Shape::read(&shape)) else {
        panic!("the segment and the shape move");
    };
    let PortableSegment(start, end, closed) = segment.form;
    let PortableShape::Pair(left, right, joined) = shape.form else {
        panic!("the shape is a pair");
    };

    assert_eq!((start, end, closed), (Ok(Some(4)), Ok(Some(String::from("end"))), Ok(None)));
    assert_eq!((left, right, joined), (Ok(Some(3)), Ok(Some(String::from("x"))), Ok(None)));
}

#[test]
fn a_state_of_no_fields_reads_every_old_field_as_json() {
    // Catches a unit struct's form that refuses a struct with fields, or keeps none of the old value's fields to read.
    let old = Old::of(&SettingsOne { volume: 7, theme: String::from("dark") });

    let state = old.state(1024);
    let emptied = Emptied::read(&state);
    let volume = emptied.as_ref().map(|emptied| text(emptied.values.json("volume")));

    assert!(matches!(emptied.as_ref().map(|emptied| &emptied.form), Ok(PortableEmptied)));
    assert_eq!(volume, Ok(Ok(Some(String::from("7")))));
}

#[test]
fn a_root_enum_is_read_by_its_variant_s_name_and_an_unknown_variant_does_not_read() {
    // Catches a state that is an enum matched by its selector, which the reordering changed; a variant the new code
    // lacks read as a mismatch of no field, which a `take_over` cannot name, instead of an unreadable state; and a
    // variant whose fields changed from positions to names, whose old fields the new code cannot reach.
    let moving = Old::of(&ModeOne::Moving { speed: 2.5 });
    let paused = Old::of(&ModeOne::Paused(4));

    let (moving_state, paused_state) = (moving.state(1024), paused.state(1024));
    let Ok(PortableMode::Moving { heading, speed }) = Mode::read(&moving_state).map(|mode| mode.form) else {
        panic!("the mode is moving");
    };
    let unknown = Mode::read(&paused_state).err();
    let paused_state = paused.state(1024);
    let Ok(named) = NamedMode::read(&paused_state) else {
        panic!("the pause is read by its name");
    };
    let ticks = text(named.values.json("0"));

    assert_eq!((heading, speed), (Ok(None), Ok(Some(2.5))));
    let selector = DecodeError::InvalidSelector { name: "Mode", selector: 2 };
    assert_eq!(unknown, Some(TakeOverError::Unreadable(selector)));
    assert!(matches!(named.form, PortableNamedMode::Paused { ticks: Ok(None) }));
    assert_eq!(ticks, Ok(Some(String::from("4"))));
}

#[test]
fn json_reads_are_charged_to_the_state_s_one_read_limit() {
    // Catches each JSON read given what the form's reads left of the limit afresh, so a `take_over` that reads many
    // old fields as JSON allocates many times the engine's limit.
    let old = Old::of(&Names { first: "a".repeat(60), second: "b".repeat(60) });

    let state = old.state(100);
    let Ok(emptied) = Emptied::read(&state) else {
        panic!("the state reads");
    };
    let first = emptied.values.json("first").map(|json| json.is_some());
    let second = emptied.values.json("second").err();

    assert_eq!(first, Ok(true));
    assert!(matches!(second, Some(TakeOverError::Unreadable(DecodeError::BudgetExceeded { .. }))), "{second:?}");
}

#[test]
fn a_reference_read_as_json_is_written_as_its_bytes_and_pins_nothing() {
    // Catches a reference the JSON walk refuses, or follows to what it names, and one read as JSON that takes a pin on
    // its blob, which nothing then lets go of.
    let icon = BlobId::new(23, 5);
    pins::open(23, Vec::new());
    let model = Seated { id: ActorId::new(1), seat: SeatNumber::new(6) };
    let value = Linked { model: ProtocolRef::found(model), icon: Bytes::pin(icon) };
    let old = Old::of(&value);
    drop(value);
    let _ = pins::close();

    let state = old.state(1024);
    pins::open(23, Vec::new());
    let read =
        Emptied::read(&state).map(|emptied| (text(emptied.values.json("model")), text(emptied.values.json("icon"))));
    let changes = pins::close();

    let Ok((model, icon_json)) = read else {
        panic!("the state reads");
    };

    assert_eq!(model, Ok(Some(String::from("{\"id\":\"1\",\"seat\":\"6\"}"))));
    assert_eq!(icon_json, Ok(Some(String::from("{\"engine\":23,\"id\":\"5\"}"))));
    assert_eq!(net(&changes, icon), 0);
}

#[derive(Plain)]
struct UpgradeOld {
    required_id: u32,
    bad_default: String,
    clamped: i32,
    scaled: u32,
    stale_reset: String,
    base: u32,
}

#[derive(Plain)]
struct UpgradeMissingRequired {
    base: u32,
}

#[derive(Plain)]
struct UpgradeMismatchedRequired {
    required_id: String,
}

#[derive(Debug, PartialEq, Eq, Plain, Portability, Upgrades)]
#[kind("aether.test.derived_upgrade")]
#[upgrade(now, after = "Self::after_upgrade")]
struct DerivedUpgrade {
    #[upgrade(required)]
    required_id: u32,
    missing_default: u32,
    bad_default: u32,
    #[upgrade(default = 5, map = |v| v.clamp(10, 50))]
    clamped: i32,
    #[upgrade(default = 3, map = Self::double)]
    scaled: u32,
    #[upgrade(reset)]
    stale_reset: u32,
    #[upgrade(reset = 99)]
    explicit_reset: u32,
    #[upgrade(default = 7)]
    base: u32,
    #[upgrade(default = base + 10)]
    derived_from_base: u32,
    #[upgrade(reset)]
    post_hook_total: u32,
}

impl DerivedUpgrade {
    const fn double(value: u32) -> u32 {
        value * 2
    }

    fn after_upgrade(&mut self) {
        self.post_hook_total = self.required_id + self.derived_from_base;
    }
}

#[actor]
impl DerivedUpgrade {
    fn begin(state: Self) -> Self {
        state
    }
}

#[derive(Debug, PartialEq, Eq, Plain, Portability, Upgrades)]
#[kind("aether.test.guarded_upgrade")]
#[upgrade(when = Self::readiness, after = Self::validate)]
struct GuardedUpgrade {
    busy: bool,
    #[upgrade(required)]
    slot: u32,
}

impl GuardedUpgrade {
    const fn readiness(&self) -> Upgrade {
        if self.busy {
            Upgrade::Later
        } else {
            Upgrade::Now
        }
    }

    const fn validate(&mut self) -> Result<(), TakeOverError> {
        if self.slot == 0 {
            return Err(TakeOverError::missing("slot"));
        }

        Ok(())
    }
}

#[actor]
impl GuardedUpgrade {
    fn begin(state: Self) -> Self {
        state
    }
}

#[derive(Debug, PartialEq, Eq, Plain, Portability, Upgrades)]
#[kind("aether.test.tuple_upgrade")]
struct TupleUpgrade(#[upgrade(required)] u32, #[upgrade(default = 42)] u32);

#[actor]
impl TupleUpgrade {
    fn begin(state: Self) -> Self {
        state
    }
}

#[derive(Plain)]
struct TupleOld(u32);

#[derive(Debug, PartialEq, Eq, Plain, Portability, Upgrades)]
#[kind("aether.test.unit_upgrade")]
struct UnitUpgrade;

#[actor]
impl UnitUpgrade {
    fn begin(state: Self) -> Self {
        state
    }
}

#[test]
fn derived_upgrades_applies_required_defaults_maps_resets_and_after_hook() {
    // Catches derived `take_over` dropping required fields, failing on mismatched optional fields, ignoring `map` or
    // `reset`, failing to evaluate `default` against earlier fields, or skipping the `after` hook.
    let old = Old::of(&UpgradeOld {
        required_id: 11,
        bad_default: String::from("wrong type"),
        clamped: 120,
        scaled: 4,
        stale_reset: String::from("mismatched reset"),
        base: 20,
    });
    let state = old.state(1024);
    let Ok(portable) = DerivedUpgrade::read(&state) else {
        panic!("old state reads into portable form");
    };
    let upgraded = <DerivedUpgrade as Upgrades>::take_over(portable);

    assert_eq!(
        upgraded,
        Ok(DerivedUpgrade {
            required_id: 11,
            missing_default: 0,
            bad_default: 0,
            clamped: 50,
            scaled: 8,
            stale_reset: 0,
            explicit_reset: 99,
            base: 20,
            derived_from_base: 30,
            post_hook_total: 41,
        })
    );
    let Ok(actor) = upgraded else {
        panic!("upgraded");
    };
    assert_eq!(Upgrades::upgrade(&actor), Upgrade::Now);
}

#[test]
fn derived_upgrades_refuses_missing_or_mismatched_required_field() {
    // Catches `#[upgrade(required)]` silently falling back to a default when the field is absent or changed layout.
    let missing_old = Old::of(&UpgradeMissingRequired { base: 1 });
    let missing_state = missing_old.state(1024);
    let Ok(missing_portable) = DerivedUpgrade::read(&missing_state) else {
        panic!("missing state reads");
    };
    assert_eq!(
        <DerivedUpgrade as Upgrades>::take_over(missing_portable),
        Err(TakeOverError::Missing { field: "required_id" })
    );

    let bad_old = Old::of(&UpgradeMismatchedRequired { required_id: String::from("not a u32") });
    let bad_state = bad_old.state(1024);
    let Ok(bad_portable) = DerivedUpgrade::read(&bad_state) else {
        panic!("mismatched state reads");
    };
    assert_eq!(
        <DerivedUpgrade as Upgrades>::take_over(bad_portable),
        Err(TakeOverError::Mismatch { field: "required_id" })
    );
}

#[test]
fn derived_upgrades_supports_custom_when_and_fallible_after_hook() {
    // Catches `#[upgrade(when = …)]` ignoring custom readiness or a fallible `#[upgrade(after = …)]` discarding errors.
    let busy = GuardedUpgrade { busy: true, slot: 1 };
    let idle = GuardedUpgrade { busy: false, slot: 1 };
    assert_eq!(Upgrades::upgrade(&busy), Upgrade::Later);
    assert_eq!(Upgrades::upgrade(&idle), Upgrade::Now);

    let zero = Old::of(&GuardedUpgrade { busy: false, slot: 0 });
    let zero_state = zero.state(1024);
    let Ok(zero_portable) = GuardedUpgrade::read(&zero_state) else {
        panic!("zero state reads");
    };
    assert_eq!(<GuardedUpgrade as Upgrades>::take_over(zero_portable), Err(TakeOverError::Missing { field: "slot" }));

    let good = Old::of(&GuardedUpgrade { busy: true, slot: 9 });
    let good_state = good.state(1024);
    let Ok(good_portable) = GuardedUpgrade::read(&good_state) else {
        panic!("good state reads");
    };
    assert_eq!(<GuardedUpgrade as Upgrades>::take_over(good_portable), Ok(GuardedUpgrade { busy: true, slot: 9 }));
}

#[test]
fn derived_upgrades_handles_tuple_and_unit_structs() {
    // Catches tuple-struct positional indexing or unit-struct unused-parameter handling in `#[derive(Upgrades)]`.
    let old_tuple = Old::of(&TupleOld(7));
    let tuple_state = old_tuple.state(1024);
    let Ok(tuple_portable) = TupleUpgrade::read(&tuple_state) else {
        panic!("tuple reads");
    };
    assert_eq!(<TupleUpgrade as Upgrades>::take_over(tuple_portable), Ok(TupleUpgrade(7, 42)));

    let old_unit = Old::of(&UnitUpgrade);
    let unit_state = old_unit.state(1024);
    let Ok(unit_portable) = UnitUpgrade::read(&unit_state) else {
        panic!("unit reads");
    };
    assert_eq!(<UnitUpgrade as Upgrades>::take_over(unit_portable), Ok(UnitUpgrade));
}
