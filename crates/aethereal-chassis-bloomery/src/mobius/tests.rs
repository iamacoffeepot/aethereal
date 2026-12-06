#![allow(clippy::disallowed_methods, reason = "a test makes and reads back its directory, outside the engine")]

use super::{MOST_LOOP_ITERATIONS, MobiusSettings, Platform};
use aethereal_actor::Answered;
use aethereal_chassis_headless::waiting::{self, BUDGET};
use aethereal_chassis_headless::{FileRoots, Headless};
use aethereal_data::{Plain, to_bytes};
use aethereal_files::Files;
use aethereal_http::{Http, HttpSettings};
use aethereal_library::Library;
use aethereal_link::{Link, LinkSettings};
use aethereal_mobius_effects::https::HttpsEffects;
use aethereal_mobius_effects::library::LibraryEffects;
use aethereal_mobius_effects::tools::ToolsEffects;
use aethereal_mobius_journal::{Append, Appended, Batch, Cause, GetHead, HeadIs, Journal, Seq};
use aethereal_mobius_program::Driver;
use aethereal_mobius_reactor::Reactors;
use aethereal_secrets::Secrets;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{EngineSettings, Halted, Host, Lifecycle};
use aethereal_tcp::Tcp;
use aethereal_tls::Tls;
use aethereal_tools::Tools;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::{env, fs, iter, process};

/// An environment of `vars` alone, as [`Platform::data_directory`] reads one.
fn environment<'vars>(vars: &'vars [(&str, &str)]) -> impl Fn(&str) -> Option<OsString> + 'vars {
    move |name| vars.iter().find(|(set, _)| *set == name).map(|(_, value)| OsString::from(value))
}

#[test]
fn each_platform_keeps_bloomery_where_its_convention_says() {
    // Catches a platform reading another's variable, or joining the wrong directory beneath the one it reads.
    let home = [("HOME", "/home/someone"), ("APPDATA", "/roaming"), ("XDG_DATA_HOME", "/data")];

    assert_eq!(
        Platform::MacOs.data_directory(environment(&home)),
        Some(PathBuf::from("/home/someone/Library/Application Support/Bloomery"))
    );
    assert_eq!(Platform::Windows.data_directory(environment(&home)), Some(PathBuf::from("/roaming/Bloomery")));
    assert_eq!(Platform::Unix.data_directory(environment(&home)), Some(PathBuf::from("/data/bloomery")));
}

#[test]
fn a_unix_data_home_unset_empty_or_relative_falls_back_to_the_home_directory() {
    // Catches an empty or relative `XDG_DATA_HOME` taken as set, which the XDG specification says to ignore: an empty
    // one would keep the journal in the directory Bloomery happened to start in.
    let fallback = Some(PathBuf::from("/home/someone/.local/share/bloomery"));

    for data_home in [None, Some(""), Some("relative/data")] {
        let vars: Vec<(&str, &str)> =
            iter::once(("HOME", "/home/someone")).chain(data_home.map(|data| ("XDG_DATA_HOME", data))).collect();
        assert_eq!(Platform::Unix.data_directory(environment(&vars)), fallback, "XDG_DATA_HOME={data_home:?}");
    }
}

#[test]
fn a_platform_whose_variables_are_missing_or_empty_names_no_data_directory() {
    // Catches an empty `HOME` or `APPDATA` joined into a path relative to wherever Bloomery started.
    for platform in [Platform::MacOs, Platform::Windows, Platform::Unix] {
        assert_eq!(platform.data_directory(environment(&[])), None, "{platform:?} with nothing set");
        let empty = [("HOME", ""), ("APPDATA", ""), ("XDG_DATA_HOME", "")];
        assert_eq!(platform.data_directory(environment(&empty)), None, "{platform:?} with everything empty");
    }
}

#[test]
fn the_journal_and_the_view_snapshots_are_kept_apart_beneath_the_data_directory() {
    // Catches the snapshots written into the journal's own directory, or either one kept outside the data directory,
    // and the loop limit Bloomery raises left at the reactors' default.
    let settings = MobiusSettings::kept_in(Path::new("/data/bloomery"));

    assert_eq!(Path::new(&settings.journal.root), Path::new("/data/bloomery/journal"));
    assert_eq!(Path::new(&settings.reactors.view_snapshot_dir), Path::new("/data/bloomery/snapshots"));
    assert_eq!(settings.reactors.most_loop_iterations, MOST_LOOP_ITERATIONS);
}

#[test]
fn a_program_embedding_mobius_reads_its_flags_with_none_renamed() {
    // Catches two of the embedded roots' settings suggesting one flag, as the driver's and the reactors' do, left to
    // collide: Bloomery would then refuse every command line before it opened its window.
    let mobius = MobiusSettings::kept_in(Path::new("/data"));
    let program = Headless::program()
        .root_with::<Files>(files(Path::new("/data")))
        .root::<Library>()
        .root::<Tools>()
        .root::<Tcp>()
        .root::<Tls>()
        .root::<Http>()
        .root::<Secrets>()
        .root_with::<Journal>(mobius.journal)
        .root::<Driver>()
        .root_with::<Reactors>(mobius.reactors)
        .root::<HttpsEffects>()
        .root::<ToolsEffects>()
        .root::<LibraryEffects>();
    let flags = program.flag_table();

    let Ok(flags) = flags else {
        panic!("the program's flags are read: {flags:?}");
    };
    for long in ["journal.root", "driver.max-wasm-stack-bytes", "reactors.max-wasm-stack-bytes", "secrets.vault-path"] {
        assert!(flags.long(long).is_some(), "--{long} is a flag");
    }
}

/// A directory for one test, named for it, removed when dropped.
struct Dir(PathBuf);

impl Dir {
    /// An empty directory for `test`.
    fn new(test: &str) -> Self {
        let root = env::temp_dir().join(format!("aethereal-bloomery-{}-{test}", process::id()));
        let _ = fs::remove_dir_all(&root);

        Self(root)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// An event a person's request might leave.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.bloomery.asked")]
struct Asked {
    request: u32,
}

/// Where the file capability finds each namespace, beneath `dir`: its `Code` holds no module, so the library opens
/// with none.
fn files(dir: &Path) -> FileRoots {
    let at = |name: &str| dir.join(name).display().to_string();

    FileRoots { assets: at("assets"), save: at("save"), code: at("code"), cache: at("cache"), readers: 2 }
}

/// An engine large enough for HTTP's reads and blobs.
fn engine() -> EngineSettings {
    let http = HttpSettings::default();

    EngineSettings {
        read_limit: http.most_read_bytes().try_into().unwrap_or(u32::MAX),
        blob_bytes: http.most_blob_bytes().try_into().unwrap_or(u64::MAX),
        ..EngineSettings::default()
    }
}

/// Bloomery's embedded roots over its files, its library, its tools, and the TCP capability, on the headless host, keeping everything in `dir`,
/// with no hub: built and started.
fn embedded(dir: &Dir) -> Result<Harness<Headless>, Unheard> {
    let mobius = MobiusSettings::kept_in(&dir.0);
    let program = Headless::program()
        .with_engine(engine())
        .root_with::<Files>(files(&dir.0))
        .root::<Library>()
        .root::<Tools>()
        .root::<Tcp>()
        .root::<Tls>()
        .root::<Http>()
        .root::<Secrets>()
        .root_with::<Journal>(mobius.journal)
        .root::<Driver>()
        .root_with::<Reactors>(mobius.reactors)
        .root::<HttpsEffects>()
        .root::<ToolsEffects>()
        .root::<LibraryEffects>();

    Harness::of(program)
}

/// Bloomery's roots that run with no window, in its order: its files, its library, its tools, the TCP capability, the embedded roots keeping
/// everything in `dir`, and its optional link, given no token, as Bloomery started by hand with no hub flags is: built
/// and started, on an engine that reads a whole frame of the link, as Bloomery's does.
fn standalone(dir: &Dir) -> Result<Harness<Headless>, Unheard> {
    let link = LinkSettings { optional: true, ..LinkSettings::default() };
    let engine = engine();
    let engine = EngineSettings { read_limit: engine.read_limit.max(link.most_bytes), ..engine };
    let mobius = MobiusSettings::kept_in(&dir.0);
    let program = Headless::program()
        .with_engine(engine)
        .root_with::<Files>(files(&dir.0))
        .root::<Library>()
        .root::<Tools>()
        .root::<Tcp>()
        .root::<Tls>()
        .root::<Http>()
        .root::<Secrets>()
        .root_with::<Journal>(mobius.journal)
        .root::<Driver>()
        .root_with::<Reactors>(mobius.reactors)
        .root::<HttpsEffects>()
        .root::<ToolsEffects>()
        .root::<LibraryEffects>()
        .root_with::<Link>(link);

    Harness::of(program)
}

/// Commits the event a person's first request leaves to an empty journal, and answers whether it was.
fn commit_first(harness: &mut Harness<Headless>) -> Result<Answered<Appended>, Unheard> {
    let mut batch = Batch::new();
    batch.event(&Asked { request: 1 }, Cause::Seed)?;
    let journal = harness.root::<Journal>();
    let bytes = harness.put(to_bytes(&batch)?)?;
    let asked = harness.ask(journal, &Append { expect_head: Seq::ZERO, batch: bytes })?;

    harness.answer(asked)
}

/// Where the program `harness` steps stands.
fn lifecycle(harness: &mut Harness<Headless>) -> Lifecycle {
    harness.host().engine().lifecycle()
}

/// The journal's head, as it answers it.
fn head(harness: &mut Harness<Headless>) -> Result<Seq, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &GetHead)?;
    let Answered::Yes(HeadIs { head }) = harness.answer(asked)? else {
        panic!("the journal answers its head");
    };

    Ok(head)
}

#[test]
fn bloomery_s_embedded_mobius_starts_with_no_hub_and_keeps_its_journal_across_a_restart() -> Result<(), Unheard> {
    // Catches an embedded root that cannot bootstrap on its own (one needing a hub, a root listed before what it
    // depends on, or an engine too small for HTTP), the driver, the reactors, the HTTPS, tools, or library effects left
    // unseated, and a journal that does not keep what it committed in the directory its settings name.
    let dir = Dir::new("restart");
    let mut harness = embedded(&dir)?;
    let _ = (
        harness.root::<Driver>(),
        harness.root::<Reactors>(),
        harness.root::<HttpsEffects>(),
        harness.root::<ToolsEffects>(),
        harness.root::<LibraryEffects>(),
    );
    let committed = Answered::Yes(Appended::Committed { first: Seq::new(1), head: Seq::new(1) });
    assert_eq!(commit_first(&mut harness)?, committed);
    drop(harness);

    let mut harness = embedded(&dir)?;
    assert_eq!(head(&mut harness)?, Seq::new(1), "the committed event is read back after the restart");
    assert!(dir.0.join("journal").is_dir(), "the journal is kept beneath the data directory");

    Ok(())
}

#[test]
fn bloomery_with_its_optional_link_runs_with_no_hub_token_and_stops_when_asked() -> Result<(), Unheard> {
    // Catches Bloomery's stack refusing to start with no `--link.hub-token`, as a link that is not optional does, and
    // an unlinked link that ends the program anyway, before the journal is asked or once it has committed; and a
    // program that, so linked, does not stop when its host asks it to, as a window closing does.
    let dir = Dir::new("standalone");
    let mut harness = standalone(&dir)?;
    let committed = Answered::Yes(Appended::Committed { first: Seq::new(1), head: Seq::new(1) });

    assert_eq!(commit_first(&mut harness)?, committed);
    assert_eq!(lifecycle(&mut harness), Lifecycle::Running, "the program runs on with no hub");

    harness.host().engine_mut().quit();
    waiting::until(BUDGET, || {
        harness.step();
        lifecycle(&mut harness) == Lifecycle::Stopped(Halted::Quit)
    });
    assert_eq!(lifecycle(&mut harness), Lifecycle::Stopped(Halted::Quit), "the program stops when asked");
    drop(harness);

    let mut harness = embedded(&dir)?;
    assert_eq!(head(&mut harness)?, Seq::new(1), "the committed event is kept once the program has stopped");

    Ok(())
}
