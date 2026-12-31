//! The store's tools on the native host (ADR-0039, ADR-0036): `StoreTools` beside a real store kept in a directory of
//! the test's, the test asking the tools' worker each call as a holder would.
#![allow(clippy::disallowed_methods, reason = "a test lays out and reads back its files, outside the engine")]

use aethereal_actor::{Answered, ProtocolRef};
use aethereal_chassis_headless::Headless;
use aethereal_chassis_headless::scratch::Scratch;
use aethereal_data::Digest;
use aethereal_data::{
    Budget, JsonValue, Plain, Schema, SchemaNodes, Str, from_bytes, from_json, read_json, text, to_bytes, to_json,
};
use aethereal_store::{
    Binary, CheckIn, DEFAULT_LIST_LIMIT, Entry, Held, Hold, ListStored, Pin, Store, StoreName, StoreSettings,
    StoreTools, StoreToolsConfig, Stored, StoredBinary, StoredShown, Unpin,
};
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{EngineSettings, Host};
use aethereal_tools::{Call, Called, Caller, Done, Tool, Tooling};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;

/// The most bytes a test's walk takes.
const WALK_BYTES: usize = 1 << 20;

/// A directory for one test, named for it, removed when dropped: the files a test checks in beneath `files/`, and the
/// store kept beneath `store/`.
struct Dir(Scratch);

impl Dir {
    /// An empty directory for `test`.
    fn new(test: &str) -> Self {
        let root = Scratch::new(test);
        let made = fs::create_dir_all(root.path("files"));
        assert!(made.is_ok(), "the test's directory is made");

        Self(root)
    }

    /// Writes `bytes` as the file `name` beneath `files/`, and answers with its path.
    fn file(&self, name: &str, bytes: &[u8]) -> String {
        let file = self.0.path("files").join(name);
        assert!(fs::write(&file, bytes).is_ok(), "the test's file `{name}` is written");

        file.display().to_string()
    }

    /// The path of `name` beneath `files/`, which the test may not have written.
    fn path(&self, name: &str) -> String {
        self.0.path("files").join(name).display().to_string()
    }

    /// The store's settings, kept here, each file at most `most_file_bytes`.
    fn settings(&self, most_file_bytes: u64) -> StoreSettings {
        StoreSettings { root: self.0.named("store"), most_bytes: 1 << 30, most_file_bytes }
    }
}

/// A program holding the store, kept as `settings` say, and its tools, with the tools' worker.
fn store_tools(settings: StoreSettings) -> Result<(Harness<Headless>, ProtocolRef<Tooling>), Unheard> {
    let engine = EngineSettings { read_limit: 64 * 1024, ..EngineSettings::default() };
    let mut harness = Harness::of(Headless::program().with_engine(engine).root_with::<Store>(settings))?;
    harness.add_root::<StoreTools>(&(), StoreToolsConfig)?;
    let worker = StoreTools::worker(harness.root::<StoreTools>());

    Ok((harness, worker))
}

/// `value` as bytes.
fn bytes_of<T: Plain>(value: &T) -> Vec<u8> {
    let Ok(bytes) = to_bytes(value) else {
        panic!("the value encodes");
    };

    bytes
}

/// What the tools `worker` answer a call of `tool` with the input `bytes`.
fn called_with(
    harness: &mut Harness<Headless>,
    worker: ProtocolRef<Tooling>,
    tool: &str,
    input: Vec<u8>,
) -> Result<Answered<Called>, Unheard> {
    let input = harness.put(input)?;
    let asked = harness.ask(worker, &Call { tool: Str::copy_str(tool), input, caller: Caller::Owner })?;

    harness.answer(asked)
}

/// What the tools `worker` answer a call of `tool` with `input`.
fn called<T: Plain>(
    harness: &mut Harness<Headless>,
    worker: ProtocolRef<Tooling>,
    tool: &str,
    input: &T,
) -> Result<Answered<Called>, Unheard> {
    called_with(harness, worker, tool, bytes_of(input))
}

/// The output `called` holds, read out of its blob in `harness` as `T`.
fn output<T: Plain>(harness: &mut Harness<Headless>, called: Answered<Called>) -> T {
    let Answered::Yes(Called::Output(bytes)) = called else {
        panic!("the tool answers an output: {called:?}");
    };
    let Some(bytes) = harness.read(&bytes) else {
        panic!("the output's blob is held");
    };
    let Ok(output) = from_bytes(bytes, &mut Budget::new(WALK_BYTES)) else {
        panic!("the output reads as the tool's output kind");
    };

    output
}

/// The reason `called` refuses with.
fn refusal(called: Answered<Called>) -> Str {
    let Answered::Yes(Called::Refused(why)) = called else {
        panic!("the tool refuses: {called:?}");
    };

    why
}

/// The input of `check_in` for `path` under `under`.
fn check_in_input(path: String, under: &str) -> CheckIn {
    CheckIn { path: Str::from_owned(path), name: name(under) }
}

/// What `check_in` answers of `path` under `name`, which the test expects to be stored.
fn checked_in(
    harness: &mut Harness<Headless>,
    worker: ProtocolRef<Tooling>,
    path: String,
    name: &str,
) -> Result<StoredBinary, Unheard> {
    let called = called(harness, worker, "check_in", &check_in_input(path, name))?;

    Ok(output(harness, called))
}

/// What `list_stored` answers.
fn listed(harness: &mut Harness<Headless>, worker: ProtocolRef<Tooling>) -> Result<Vec<Entry>, Unheard> {
    let called = called(harness, worker, "list_stored", &ListStored::default())?;
    let stored: Stored = output(harness, called);

    Ok(stored.entries)
}

/// The BLAKE3 hash of `bytes`, as the test computes it.
fn hash_of(bytes: &[u8]) -> Digest {
    Digest::from_bytes(*blake3::hash(bytes).as_bytes())
}

/// The name `text`.
fn name(text: &str) -> StoreName {
    let Ok(name) = StoreName::parse(text) else {
        panic!("the test's name `{text}` conforms");
    };

    name
}

/// The string the JSON object `json` holds at `member`.
fn json_string(json: &str, member: &str) -> String {
    let Ok(tree) = read_json(json, &mut Budget::new(WALK_BYTES)) else {
        panic!("the output is JSON: {json}");
    };
    let JsonValue::Object(span) = tree.root() else {
        panic!("the output is an object: {json}");
    };
    let Some(JsonValue::String(text)) = tree.member(*span, member) else {
        panic!("the output holds the string `{member}`: {json}");
    };

    text.clone()
}

#[test]
fn check_in_answers_the_hash_the_store_holds_as_lowercase_hex_of_its_blake3_in_json() -> Result<(), Unheard> {
    // Catches a hash, size, or freshness lost or swapped converting the store's answer, a hash kind JSON writes as
    // anything but 64 hexadecimal digits (an array of numbers, a newtype's object), so an agent could not read it or
    // write it back, and a check-in the tool answered stored that the store does not hold.
    let dir = Dir::new("hash");
    let bytes = b"a binary, as far as the store can tell".repeat(64);
    let (mut harness, worker) = store_tools(dir.settings(1 << 20))?;

    let answer = checked_in(&mut harness, worker, dir.file("engine", &bytes), "engine")?;

    let length = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    assert_eq!(answer, StoredBinary { hash: hash_of(&bytes), bytes: length, fresh: true });
    let listed = listed(&mut harness, worker)?;
    let hashes: Vec<Digest> = listed.iter().map(|entry| entry.hash).collect();
    assert_eq!(hashes, vec![answer.hash], "the store holds the hash the tool answered");
    let written = to_json(&SchemaNodes::of(&StoredBinary::SHAPE), &bytes_of(&answer), &mut Budget::new(WALK_BYTES));
    let Ok(json) = written else {
        panic!("the output writes as JSON");
    };
    assert_eq!(json_string(&json, "hash"), blake3::hash(&bytes).to_hex().as_str());

    Ok(())
}

#[test]
fn list_stored_shows_each_entrys_hash_names_size_pin_and_hold() -> Result<(), Unheard> {
    // Catches an entry's names, size, pin, or hold lost or swapped converting the store's listing to the agent's (the
    // two flags read in the wrong order), and the store's order, last checked in first, not kept.
    let dir = Dir::new("list");
    let (mut harness, worker) = store_tools(dir.settings(1 << 20))?;
    let older = checked_in(&mut harness, worker, dir.file("a", b"pinned build"), "tool")?;
    let newer = checked_in(&mut harness, worker, dir.file("b", b"held"), "game")?;
    let pinning = called(&mut harness, worker, "pin", &Pin { binary: Binary::Hash(older.hash) })?;
    let pinned: Done = output(&mut harness, pinning);
    assert_eq!(pinned, Done {});
    let store = harness.root::<Store>();
    let holding = harness.ask(store, &Hold { hash: newer.hash })?;
    assert_eq!(harness.answer(holding)?, Answered::Yes(Held::Done));

    let entries = listed(&mut harness, worker)?;

    let expected = vec![
        Entry { hash: newer.hash, names: vec![name("game")], bytes: 4, pinned: false, held: true },
        Entry { hash: older.hash, names: vec![name("tool")], bytes: 12, pinned: true, held: false },
    ];
    assert_eq!(entries, expected);

    Ok(())
}

#[test]
fn pin_written_as_the_hex_the_agent_read_pins_and_unpin_clears_it() -> Result<(), Unheard> {
    // Catches `pin` and `unpin` swapped, as both are answered `Pinned`, a pin that never reaches the store, and a hash
    // the agent writes back in the hexadecimal it read that does not name the entry.
    let dir = Dir::new("pin");
    let bytes = b"keep me";
    let (mut harness, worker) = store_tools(dir.settings(1 << 20))?;
    let stored = checked_in(&mut harness, worker, dir.file("keep", bytes), "keep")?;
    let hex = blake3::hash(bytes).to_hex();
    let written = format!("{{\"binary\":\"{hex}\"}}");
    let pin = from_json(&SchemaNodes::of(&Pin::SHAPE), &written, &mut Budget::new(WALK_BYTES));
    let unpin = from_json(&SchemaNodes::of(&Unpin::SHAPE), &written, &mut Budget::new(WALK_BYTES));
    let (Ok(pin), Ok(unpin)) = (pin, unpin) else {
        panic!("the hexadecimal hash is the input of `pin` and of `unpin`");
    };

    let pinning = called_with(&mut harness, worker, "pin", pin)?;
    let _: Done = output(&mut harness, pinning);
    let pinned: Vec<bool> = listed(&mut harness, worker)?.iter().map(|entry| entry.pinned).collect();
    assert_eq!(pinned, vec![true], "the entry {:?} is pinned", stored.hash);

    let unpinning = called_with(&mut harness, worker, "unpin", unpin)?;
    let _: Done = output(&mut harness, unpinning);
    let pinned: Vec<bool> = listed(&mut harness, worker)?.iter().map(|entry| entry.pinned).collect();
    assert_eq!(pinned, vec![false], "the entry's pin is cleared");

    Ok(())
}

#[test]
fn each_case_short_of_done_is_refused_with_its_own_reason() -> Result<(), Unheard> {
    // Catches a refusal the agent cannot act on: a missing path, a directory, a file past the store's limit, and an
    // unknown hash each refused under another case's reason or answered as an output; and a name that does not conform
    // sent to the store anyway, which would move no name but leave the agent reading a decoder's fault.
    let dir = Dir::new("refused");
    let (mut harness, worker) = store_tools(dir.settings(8))?;
    let directory = dir.0.named("files");
    let unknown = hash_of(b"never checked in");
    let fits = dir.file("fits", b"8 bytes!").replace('\\', "\\\\");
    let bad_input = from_json(
        &SchemaNodes::of(&CheckIn::SHAPE),
        &format!("{{\"path\":\"{fits}\",\"name\":\"../tool\"}}"),
        &mut Budget::new(WALK_BYTES),
    );
    let Ok(bad_input) = bad_input else {
        panic!("a name of any text is a string, so the JSON reads as `check_in`'s input");
    };

    let missing = called(&mut harness, worker, "check_in", &check_in_input(dir.path("absent"), "tool"))?;
    let not_a_file = called(&mut harness, worker, "check_in", &check_in_input(directory, "tool"))?;
    let too_large = called(&mut harness, worker, "check_in", &check_in_input(dir.file("large", b"9 bytes!!"), "tool"))?;
    let bad_name = called_with(&mut harness, worker, "check_in", bad_input)?;
    let pin_unknown = called(&mut harness, worker, "pin", &Pin { binary: Binary::Hash(unknown) })?;
    let unpin_unknown = called(&mut harness, worker, "unpin", &Unpin { binary: Binary::Named(name("absent")) })?;

    assert_eq!(refusal(missing), "nothing is at that path");
    assert_eq!(refusal(not_a_file), "that is not a regular file");
    assert_eq!(refusal(too_large), "the file is larger than the store takes");
    let expected = "the input of `check_in`: plain data: not a StoreName: a name is 1 to 128 of ASCII letters, digits, \
                    `_`, `-`, and `.`, and not the 64 lowercase hexadecimal digits that spell a hash";
    assert_eq!(refusal(bad_name), expected);
    assert_eq!(refusal(pin_unknown), "no binary of that name or hash is stored");
    assert_eq!(refusal(unpin_unknown), "no binary of that name or hash is stored");
    assert_eq!(listed(&mut harness, worker)?, Vec::new(), "nothing was checked in");

    Ok(())
}

/// What the tools `worker` answer a call of `check_in` of `path` under `under`, as the session numbered `session`
/// calls it on its route.
fn checked_in_by(
    harness: &mut Harness<Headless>,
    worker: ProtocolRef<Tooling>,
    session: u32,
    path: &str,
    under: &str,
) -> Result<Answered<Called>, Unheard> {
    let input = harness.put(bytes_of(&check_in_input(String::from(path), under)))?;
    let caller = Caller::Session { session };
    let asked = harness.ask(worker, &Call { tool: text!("check_in"), input, caller })?;

    harness.answer(asked)
}

#[test]
#[cfg(unix)]
fn a_session_checks_in_only_a_regular_file_of_its_own_drop_box_and_follows_no_link() -> Result<(), Unheard> {
    // Catches a session's check-in that reads a path on the hub's machine it names, a link it put in its box to a
    // file of the hub's followed so that file's bytes enter the store, and another session's box reached through a
    // path that climbs out of its own (ADR-0057).
    let dir = Dir::new("drop-box");
    let (mut harness, worker) = store_tools(dir.settings(1 << 20))?;
    let secret = dir.file("secret", b"the owner's");
    let drops = dir.0.path("store").join("drops");
    let made = [fs::create_dir_all(drops.join("3")), fs::create_dir_all(drops.join("4"))];
    assert!(made.iter().all(Result::is_ok), "the boxes are made");
    let written =
        [fs::write(drops.join("3").join("engine"), b"a build"), fs::write(drops.join("4").join("theirs"), b"x")];
    assert!(written.iter().all(Result::is_ok), "the boxes' files are written");
    let linked = symlink(&secret, drops.join("3").join("link"));
    assert!(linked.is_ok(), "the session's link is made");

    let built = checked_in_by(&mut harness, worker, 3, "/session/drop/engine", "built")?;
    let stored: StoredBinary = output(&mut harness, built);
    let named_outside = checked_in_by(&mut harness, worker, 3, &secret, "secret")?;
    let through_link = checked_in_by(&mut harness, worker, 3, "/session/drop/link", "secret")?;
    let climbing = checked_in_by(&mut harness, worker, 3, "/session/drop/../4/theirs", "theirs")?;
    let not_its_own = checked_in_by(&mut harness, worker, 3, "/session/drop/theirs", "theirs")?;

    assert_eq!(stored, StoredBinary { hash: hash_of(b"a build"), bytes: 7, fresh: true });
    let outside = "a session checks in a file it put directly in `/session/drop`, by its path there";
    assert_eq!(refusal(named_outside), outside);
    assert_eq!(refusal(through_link), "that is not a regular file");
    assert_eq!(refusal(climbing), outside);
    assert_eq!(refusal(not_its_own), "nothing is at that path");
    let names: Vec<Vec<StoreName>> = listed(&mut harness, worker)?.into_iter().map(|entry| entry.names).collect();
    assert_eq!(names, vec![vec![name("built")]], "only the session's own build was checked in");

    Ok(())
}

#[test]
fn list_stored_hides_unkept_entries_by_default_and_shows_them_with_all() -> Result<(), Unheard> {
    // Catches `list_stored` flooding answers with superseded unnamed, unpinned, unheld entries by default, or hiding
    // them when `show: All` is asked (ADR-0037); and a pin by a name that pins nothing, or goes with the name to newer
    // bytes.
    let dir = Dir::new("show");
    let (mut harness, worker) = store_tools(dir.settings(1 << 20))?;
    let superseded = checked_in(&mut harness, worker, dir.file("v1", b"old build"), "app")?;
    let held_only = checked_in(&mut harness, worker, dir.file("v2", b"held build"), "app")?;
    let store = harness.root::<Store>();
    let holding = harness.ask(store, &Hold { hash: held_only.hash })?;
    assert_eq!(harness.answer(holding)?, Answered::Yes(Held::Done));
    let pinned_only = checked_in(&mut harness, worker, dir.file("v3", b"pinned build"), "app")?;
    let pinning = called(&mut harness, worker, "pin", &Pin { binary: Binary::Named(name("app")) })?;
    let _: Done = output(&mut harness, pinning);
    let named = checked_in(&mut harness, worker, dir.file("v4", b"latest build"), "app")?;

    let default_json = from_json(&SchemaNodes::of(&ListStored::SHAPE), "{}", &mut Budget::new(WALK_BYTES))
        .expect("empty JSON decodes as default ListStored");
    let kept_call = called_with(&mut harness, worker, "list_stored", default_json)?;
    let kept: Stored = output(&mut harness, kept_call);
    let kept_hashes: Vec<Digest> = kept.entries.iter().map(|entry| entry.hash).collect();
    assert_eq!(kept_hashes, vec![named.hash, pinned_only.hash, held_only.hash]);
    assert_eq!(kept.omitted, 0);

    let all_call = called(&mut harness, worker, "list_stored", &ListStored::all())?;
    let all: Stored = output(&mut harness, all_call);
    let all_hashes: Vec<Digest> = all.entries.iter().map(|entry| entry.hash).collect();
    assert_eq!(all_hashes, vec![named.hash, pinned_only.hash, held_only.hash, superseded.hash]);
    assert_eq!(all.omitted, 0);

    Ok(())
}

#[test]
fn list_stored_caps_newest_first_and_reports_omitted_count() -> Result<(), Unheard> {
    // Catches `list_stored` ignoring `limit` or its default cap, returning oldest first, repeating or passing over
    // entries from one page to the next, or miscounting `omitted` (ADR-0037).
    let dir = Dir::new("limit");
    let (mut harness, worker) = store_tools(dir.settings(1 << 20))?;
    let total = usize::try_from(DEFAULT_LIST_LIMIT).unwrap_or(20) + 3;
    let mut hashes = Vec::with_capacity(total);
    for index in 0..total {
        let body = format!("build-{index}");
        let under = format!("app-{index}");
        let stored = checked_in(&mut harness, worker, dir.file(&under, body.as_bytes()), &under)?;
        hashes.push(stored.hash);
    }

    let default_call = called(&mut harness, worker, "list_stored", &ListStored::default())?;
    let default_list: Stored = output(&mut harness, default_call);
    assert_eq!(default_list.entries.len(), usize::try_from(DEFAULT_LIST_LIMIT).unwrap_or(20));
    assert_eq!(default_list.omitted, 3);
    assert_eq!(default_list.entries[0].hash, hashes[total - 1], "newest checked-in entry comes first");

    let small_call = called(
        &mut harness,
        worker,
        "list_stored",
        &ListStored { limit: Some(2), show: Some(StoredShown::Kept), skip: None },
    )?;
    let small: Stored = output(&mut harness, small_call);
    assert_eq!(
        small.entries.iter().map(|entry| entry.hash).collect::<Vec<_>>(),
        vec![hashes[total - 1], hashes[total - 2]],
    );
    assert_eq!(small.omitted, u32::try_from(total - 2).unwrap_or(u32::MAX));

    let skipping = ListStored { limit: Some(2), skip: Some(2), ..ListStored::default() };
    let next_call = called(&mut harness, worker, "list_stored", &skipping)?;
    let next: Stored = output(&mut harness, next_call);
    assert_eq!(
        next.entries.iter().map(|entry| entry.hash).collect::<Vec<_>>(),
        vec![hashes[total - 3], hashes[total - 4]],
        "the next page goes on where the one before ended",
    );
    assert_eq!(next.omitted, u32::try_from(total - 4).unwrap_or(u32::MAX));
    let past = ListStored { skip: Some(u32::MAX), ..ListStored::default() };
    let past_call = called(&mut harness, worker, "list_stored", &past)?;
    assert_eq!(output::<Stored>(&mut harness, past_call), Stored { entries: Vec::new(), omitted: 0 });

    let zero_call =
        called(&mut harness, worker, "list_stored", &ListStored { limit: Some(0), ..ListStored::default() })?;
    let zero: Stored = output(&mut harness, zero_call);
    assert!(zero.entries.is_empty());
    assert_eq!(zero.omitted, u32::try_from(total).unwrap_or(u32::MAX));

    Ok(())
}
