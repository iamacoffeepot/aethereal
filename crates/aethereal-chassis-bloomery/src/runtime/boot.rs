//! Bloomery's last root, which optionally seeds a fresh journal from a genesis [`Release`](super::Release) and tells
//! the journal its host has booted (ADR-0064).
//!
//! Once the corkboard has pinned its defaults and the engine's tools have settled:
//! - If no genesis source is configured (`source_pack` and `source_dir` empty, and no compile-time embedded source
//!   pack), `Boot` appends one [`Booted`] for the launch directly.
//! - If a genesis source is configured, `Boot` scans the journal for [`RELEASE_HEAD`]:
//!   - When already set, it skips seeding and appends [`Booted`] at the journal's current head (idempotent).
//!   - When unset (fresh journal), it runs [`PrepareGenesis`] on `Runner::Compute`, stages the file and `.wasm` blobs in
//!     a bounded sliding window, and atomically appends the trees, root source commit, [`Release`], initial heads
//!     (`bloomery/release`, `engine/upstream`, `engine/main`, and `reactors/active` when non-empty), and [`Booted`].

use super::bundle::ImportBloom;
use super::release::{
    GenesisPrepared, GenesisPreparer, GenesisPreparerConfig, GenesisSource, PrepareGenesis, RELEASE_HEAD,
    ReleaseVersion, embedded_source_pack,
};
use aethereal_actor::{ActorRef, Answered, Beginning, Bytes, Fault, Level, Turn, actor, path};
use aethereal_bloomery_effects::https::HttpsEffects;
use aethereal_bloomery_effects::library::LibraryEffects;
use aethereal_bloomery_effects::lifecycle::Booted;
use aethereal_bloomery_effects::tools::ToolsEffects;
use aethereal_bloomery_journal::{
    Append, Appended, Batch, Cause, EntriesRead, Entry, HeadMoved, Journal, ReadEntries, Seq, Stage as StageArtifact,
    StagePayload, Staged,
};
use aethereal_bloomery_program::Driver;
use aethereal_bloomery_reactor::Reactors;
use aethereal_bloomery_views::{DeskId, DeskPrewarm, DeskSession};
use aethereal_data::text;
use aethereal_data::{
    Bound, Boundary, Budget, Decode, DecodeError, Encode, EncodeError, Field, Kind, KindName, Plain, Reader, Schema,
    Shape, Str, Writer, from_bytes, to_bytes,
};
use aethereal_library::Library;
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_tools::{CallTool, Called, Caller, ListTools, Sheets, Tools};
use aethereal_ui::{BoardEvent, BoardSubscribe, CorkBoard, DefaultPins};
use core::marker::PhantomData;
use core::mem;

/// How many entries each `ReadEntries` page checks while scanning for [`RELEASE_HEAD`].
const SCAN_PAGE_ENTRIES: u32 = 128;

/// Maximum number of `Journal::Stage` blob requests kept in flight concurrently during genesis seeding.
const MOST_STAGING_IN_FLIGHT: u32 = 16;

/// Settings for [`Boot`] (section `boot`).
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.settings")]
#[settings]
pub struct BootSettings {
    /// Optional path to a packed `TreeArchive` file used to seed a fresh journal.
    #[flag]
    pub source_pack: String,
    /// Optional path to a workspace source directory snapshotted live in dev mode to seed a fresh journal.
    #[flag]
    pub source_dir: String,
    /// When true, seeds a fresh journal with an empty workspace tree plus Bloomery's bundled genesis `.wasm` modules
    /// even when no `source_pack`, `source_dir`, or embedded source pack is configured.
    pub seed_empty_genesis: bool,
    /// When true, emits [`DeskPrewarm`] after boot so the default desk ACP session initializes in the background.
    pub prewarm_desk: bool,
    /// Optional path to a `.bloom` project bundle to import and activate once Bloomery finishes booting.
    #[flag]
    pub open_bloom: String,
}

impl BootSettings {
    /// Resolves which [`GenesisSource`] to use, preferring `--boot.source-pack`, then `--boot.source-dir`, then any
    /// compile-time embedded source pack, and finally an empty tree when `seed_empty_genesis` is enabled.
    #[must_use]
    pub fn genesis_source(&self) -> Option<GenesisSource> {
        if !self.source_pack.is_empty() {
            Some(GenesisSource::PackFile(Str::copy_str(&self.source_pack)))
        } else if !self.source_dir.is_empty() {
            Some(GenesisSource::Directory(Str::copy_str(&self.source_dir)))
        } else if embedded_source_pack().is_some() {
            Some(GenesisSource::Embedded)
        } else if self.seed_empty_genesis {
            Some(GenesisSource::Empty)
        } else {
            None
        }
    }
}

/// What [`Boot`] begins with: optional genesis source to seed a fresh journal.
#[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot_config")]
pub struct BootConfig {
    /// Where to load the genesis source ball from when the journal has no [`RELEASE_HEAD`] yet.
    pub genesis: Option<GenesisSource>,
    pub prewarm_desk: bool,
    /// Optional `.bloom` bundle file path to import and activate immediately after boot.
    pub open_bloom: Option<Str>,
}

/// Context kept for [`Boot`]'s ask of the engine's tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.listing")]
pub struct Listing;

/// Context kept for [`Boot`]'s page read of the journal while checking for [`RELEASE_HEAD`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.reading")]
pub struct Reading;

/// Context kept while [`PrepareGenesis`] runs on the host CPU runner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.preparing")]
pub struct Preparing;

/// Context kept for each blob staged in the journal during genesis seeding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.staging")]
pub struct Staging;

/// Context kept for [`Boot`]'s append of [`Booted`] (or genesis + [`Booted`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.appending")]
pub struct Appending;

/// Fault raised when the engine's blob store refuses a batch or payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.unput")]
struct Unput;

/// Where [`Boot`] stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.stage")]
pub enum Stage {
    /// Subscribed to the board, waiting for its defaults to be pinned.
    WaitingBoard,
    /// Asked the engine's tools for their list, waiting for it.
    SyncingTools,
    /// Scanning the journal to see whether [`RELEASE_HEAD`] has already been seeded.
    CheckingRelease {
        started_millis: u64,
        since: Seq,
        has_release: bool,
    },
    /// Preparing the genesis source tree, commit, release, and batch on the host CPU runner.
    PreparingGenesis {
        started_millis: u64,
        head: Seq,
    },
    /// Staging genesis file and `.wasm` blobs in the journal ahead of the atomic genesis append.
    StagingGenesis {
        started_millis: u64,
        head: Seq,
        in_flight: u32,
    },
    /// Appending the atomic genesis batch (including [`Booted`]).
    AppendingGenesis {
        started_millis: u64,
    },
    /// Appending [`Booted`] of `started_millis` alone.
    Appending {
        started_millis: u64,
    },
    /// Appending [`DeskPrewarm`] so the default desk ACP session warms in the background.
    Prewarming,
    /// Importing a `.bloom` project bundle requested on startup (`--boot.open-bloom` / `bloomery open`).
    /// Listing `Tools` revision before importing a startup `.bloom` bundle.
    ListingToolsForBloom,
    OpeningBloom,
    /// Appended, or given up on, saying why: nothing more is done this launch.
    Done,
}

/// Context kept for [`Boot`]'s startup `import_bloom` call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.opening_bloom")]
pub struct OpeningBloom;

/// Whether a startup `.bloom` bundle was configured to open after boot.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.open_bloom_plan")]
enum OpenBloomPlan {
    None,
    Configured(Str),
}

/// Seeds a fresh journal with Bloomery's genesis [`Release`](super::Release) (when configured) and appends one
/// [`Booted`] each launch, once `CorkBoard<D>` has pinned its defaults and the engine's tools have settled.
///
/// A program has one, as `Boot<D>` shares one kind name whatever `D` is.
/// Configured genesis seed state held by [`Boot`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.genesis_plan")]
enum GenesisPlan {
    Disabled,
    Configured(GenesisSource),
}

/// Prepared atomic genesis batch waiting to be appended by [`Boot`].
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.boot.genesis_batch")]
enum GenesisBatch {
    Empty,
    Prepared(Bytes),
}

pub struct Boot<D = ()> {
    stage: Stage,
    genesis: GenesisPlan,
    prewarm_desk: bool,
    open_bloom: OpenBloomPlan,
    pending_blobs: Vec<Bytes>,
    genesis_batch: GenesisBatch,
    board: PhantomData<fn() -> D>,
}

impl<D> Boot<D> {
    /// Where it stands.
    #[must_use]
    pub const fn stage(&self) -> Stage {
        self.stage
    }
}

impl<D> Schema for Boot<D> {
    const SHAPE: Shape = Shape::Struct {
        name: "Boot",
        fields: &[
            Field { name: "stage", shape: Stage::SHAPE },
            Field { name: "genesis", shape: GenesisPlan::SHAPE },
            Field { name: "prewarm_desk", shape: bool::SHAPE },
            Field { name: "open_bloom", shape: OpenBloomPlan::SHAPE },
            Field { name: "pending_blobs", shape: Vec::<Bytes>::SHAPE },
            Field { name: "genesis_batch", shape: GenesisBatch::SHAPE },
        ],
    };
}

/// Named as one, whatever its board's defaults.
impl<D> Kind for Boot<D> {
    const NAME: KindName = KindName::new("bloomery.boot");
}

impl<D, B: Boundary> Encode<B> for Boot<D>
where
    Stage: Encode<B>,
    Option<GenesisSource>: Encode<B>,
    Vec<Bytes>: Encode<B>,
    GenesisBatch: Encode<B>,
{
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        self.stage.encode(out)?;
        self.genesis.encode(out)?;
        self.prewarm_desk.encode(out)?;
        self.open_bloom.encode(out)?;
        self.pending_blobs.encode(out)?;
        self.genesis_batch.encode(out)
    }
}

impl<D, B: Boundary> Decode<B> for Boot<D>
where
    Stage: Decode<B>,
    Option<GenesisSource>: Decode<B>,
    Vec<Bytes>: Decode<B>,
    GenesisBatch: Decode<B>,
{
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        Ok(Self {
            stage: Stage::decode(input)?,
            genesis: GenesisPlan::decode(input)?,
            prewarm_desk: bool::decode(input)?,
            open_bloom: OpenBloomPlan::decode(input)?,
            pending_blobs: Vec::<Bytes>::decode(input)?,
            genesis_batch: GenesisBatch::decode(input)?,
            board: PhantomData,
        })
    }
}

/// It stands up on every host that lists the board and the runtime's roots before it.
impl<H: Host, D: DefaultPins> Bootstrap<H> for Boot<D> {
    const SECTION: &'static str = "boot";
    type Settings = BootSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(settings: BootSettings, (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        let open_bloom = (!settings.open_bloom.is_empty()).then(|| Str::copy_str(&settings.open_bloom));
        cx.begin(
            &(),
            BootConfig { genesis: settings.genesis_source(), prewarm_desk: settings.prewarm_desk, open_bloom },
        )?;

        Ok(())
    }
}

#[actor(
    depends(
        Journal,
        Tools,
        CorkBoard<D>,
        Driver,
        Reactors,
        Library,
        HttpsEffects,
        ToolsEffects,
        LibraryEffects
    ),
    spawns(GenesisPreparer)
)]
impl<D: DefaultPins> Boot<D> {
    /// Asks the board to say where it stands.
    fn begin(config: BootConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<CorkBoard<D>>(())).send(&BoardSubscribe)?;

        Ok(Self {
            stage: Stage::WaitingBoard,
            genesis: config.genesis.map_or(GenesisPlan::Disabled, GenesisPlan::Configured),
            prewarm_desk: config.prewarm_desk,
            open_bloom: config.open_bloom.map_or(OpenBloomPlan::None, OpenBloomPlan::Configured),
            pending_blobs: Vec::new(),
            genesis_batch: GenesisBatch::Empty,
            board: PhantomData,
        })
    }

    /// The board's word: once it is ready, the engine's tools are asked for their list.
    #[tell]
    fn board_event(
        &mut self,
        event: BoardEvent,
        turn: &mut Turn<'_, Self, ActorRef<CorkBoard<D>>>,
    ) -> Result<(), Fault> {
        let is_ready = matches!(event, BoardEvent::Ready { .. });
        let is_waiting = self.stage == Stage::WaitingBoard;
        if !(is_ready && is_waiting) {
            return Ok(());
        }
        turn.to(path::<Tools>(())).ask(&ListTools, &Listing)?;
        self.stage = Stage::SyncingTools;

        Ok(())
    }

    /// The tools' list, answered after every offer asked before it: checks genesis when configured, or appends
    /// [`Booted`] directly.
    #[answer]
    fn listed(
        &mut self,
        (answered, Listing): (Answered<Sheets>, Listing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match self.stage {
            Stage::SyncingTools => {
                let Answered::Yes(Sheets { .. }) = answered else {
                    turn.log(
                        Level::Error,
                        format_args!("booted was not appended: the tools did not list: {answered:?}"),
                    );
                    self.stage = Stage::Done;
                    return Ok(());
                };
                let started_millis = turn.wall_time().millis();
                if matches!(self.genesis, GenesisPlan::Configured(_)) {
                    self.start_release_check(started_millis, Seq::ZERO, false, turn)
                } else {
                    self.append_booted(started_millis, Seq::ZERO, turn)
                }
            }
            Stage::ListingToolsForBloom => self.dispatch_open_bloom(answered, turn),
            _ => Ok(()),
        }
    }

    /// One page of entries while scanning for [`RELEASE_HEAD`].
    #[answer]
    fn read_page(
        &mut self,
        (answered, Reading): (Answered<EntriesRead>, Reading),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Stage::CheckingRelease { started_millis, since, mut has_release } = self.stage else {
            return Ok(());
        };
        let (entries, head) = match answered {
            Answered::Yes(EntriesRead::Read { entries, head }) => (entries, head),
            Answered::Yes(EntriesRead::Failed) => {
                turn.log(
                    Level::Error,
                    format_args!("genesis release check failed to read journal; falling back to booted"),
                );
                return self.append_booted(started_millis, Seq::ZERO, turn);
            }
            Answered::No(why) => {
                turn.log(
                    Level::Error,
                    format_args!("genesis release check unanswered ({why:?}); falling back to booted"),
                );
                return self.append_booted(started_millis, Seq::ZERO, turn);
            }
        };
        let bytes = turn.read(&entries);
        let mut budget = Budget::new(bytes.len().saturating_mul(4).max(65_536));
        let Ok(page) = from_bytes::<Vec<Entry>>(bytes, &mut budget) else {
            turn.log(Level::Error, format_args!("genesis release check failed to decode journal page"));
            return self.append_booted(started_millis, head, turn);
        };

        if !has_release {
            has_release = page_sets_release_head(&page);
        }

        if let Some(last) = page.last() {
            if !has_release && last.seq < head {
                return self.start_release_check(started_millis, last.seq, false, turn);
            }
        }

        if has_release {
            let _ = since;
            self.pending_blobs.clear();
            self.genesis_batch = GenesisBatch::Empty;
            return self.append_booted(started_millis, head, turn);
        }

        if let GenesisBatch::Prepared(batch) = self.genesis_batch.clone() {
            return self.append_genesis_batch(started_millis, head, batch, turn);
        }

        let GenesisPlan::Configured(source) = self.genesis.clone() else {
            return self.append_booted(started_millis, head, turn);
        };
        let req = PrepareGenesis {
            source,
            version: ReleaseVersion::current(),
            started_millis,
            include_bundled_shell: cfg!(feature = "bundled"),
        };
        let Ok(preparer) = turn.spawn::<GenesisPreparer>(&(), GenesisPreparerConfig) else {
            turn.log(Level::Error, format_args!("genesis preparer could not start; falling back to booted"));
            return self.append_booted(started_millis, head, turn);
        };
        turn.to(preparer).ask(&req, &Preparing)?;
        self.stage = Stage::PreparingGenesis { started_millis, head };

        Ok(())
    }

    /// Result of [`PrepareGenesis`]: begins windowed staging of blobs into the journal.
    #[answer]
    fn prepared(
        &mut self,
        (answered, Preparing): (Answered<GenesisPrepared>, Preparing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Stage::PreparingGenesis { started_millis, head } = self.stage else {
            return Ok(());
        };
        let Answered::Yes(GenesisPrepared::Ready { blobs, batch }) = answered else {
            turn.log(Level::Error, format_args!("genesis preparation failed: {answered:?}; falling back to booted"));
            return self.append_booted(started_millis, head, turn);
        };
        self.pending_blobs = blobs;
        self.genesis_batch = GenesisBatch::Prepared(batch);
        self.stage = Stage::StagingGenesis { started_millis, head, in_flight: 0 };
        self.pump_staging(turn)
    }

    /// Result of staging one genesis blob: continues the sliding window until all blobs are staged, then appends the
    /// atomic genesis batch.
    #[answer]
    fn staged(
        &mut self,
        (answered, Staging): (Answered<Staged>, Staging),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Stage::StagingGenesis { started_millis, head, in_flight } = self.stage else {
            return Ok(());
        };
        let next_in_flight = in_flight.saturating_sub(1);
        match answered {
            Answered::Yes(Staged::Stored { .. }) => {
                self.stage = Stage::StagingGenesis { started_millis, head, in_flight: next_in_flight };
                self.pump_staging(turn)
            }
            other => {
                turn.log(Level::Error, format_args!("genesis blob staging failed: {other:?}; falling back to booted"));
                self.pending_blobs.clear();
                self.genesis_batch = GenesisBatch::Empty;
                self.append_booted(started_millis, head, turn)
            }
        }
    }

    /// What became of the append: done once committed, retried when the journal's head moved, and given up on when
    /// refused or unanswered.
    #[answer]
    fn appended(
        &mut self,
        (answered, Appending): (Answered<Appended>, Appending),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match self.stage {
            Stage::Appending { started_millis } => match answered {
                Answered::Yes(Appended::Committed { first, head }) => {
                    turn.log(Level::Info, format_args!("booted appended seq={first:?}"));
                    if self.prewarm_desk {
                        self.append_prewarm(head, turn)?;
                    } else {
                        self.finish_or_open_bloom(turn)?;
                    }
                }
                Answered::Yes(Appended::HeadMoved { actual }) => self.append_booted(started_millis, actual, turn)?,
                refused => {
                    turn.log(Level::Error, format_args!("booted was not appended: {refused:?}"));
                    self.stage = Stage::Done;
                }
            },
            Stage::AppendingGenesis { started_millis } => match answered {
                Answered::Yes(Appended::Committed { first, head }) => {
                    turn.log(
                        Level::Info,
                        format_args!("genesis release and booted committed seq={first:?}..={head:?}"),
                    );
                    self.genesis_batch = GenesisBatch::Empty;
                    if self.prewarm_desk {
                        self.append_prewarm(head, turn)?;
                    } else {
                        self.finish_or_open_bloom(turn)?;
                    }
                }
                Answered::Yes(Appended::HeadMoved { .. }) => {
                    // Re-scan to make sure no concurrent boot seeded `RELEASE_HEAD` while we staged.
                    self.start_release_check(started_millis, Seq::ZERO, false, turn)?;
                }
                refused => {
                    turn.log(
                        Level::Error,
                        format_args!("genesis batch was not appended: {refused:?}; falling back to booted"),
                    );
                    self.genesis_batch = GenesisBatch::Empty;
                    self.append_booted(started_millis, Seq::ZERO, turn)?;
                }
            },
            Stage::Prewarming => match answered {
                Answered::Yes(Appended::Committed { first, .. }) => {
                    turn.log(Level::Info, format_args!("desk prewarm appended seq={first:?}"));
                    self.finish_or_open_bloom(turn)?;
                }
                Answered::Yes(Appended::HeadMoved { actual }) => self.append_prewarm(actual, turn)?,
                refused => {
                    turn.log(Level::Warn, format_args!("desk prewarm was not appended: {refused:?}"));
                    self.finish_or_open_bloom(turn)?;
                }
            },
            _ => {}
        }

        Ok(())
    }

    /// Logs the outcome of a startup `.bloom` bundle import (`--boot.open-bloom` / `bloomery open`).
    #[answer]
    fn bloom_opened(
        &mut self,
        (answered, OpeningBloom): (Answered<Called>, OpeningBloom),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match answered {
            Answered::Yes(Called::Output(_) | Called::Image { .. }) => {
                turn.log(Level::Info, format_args!("startup .bloom bundle imported and pinned"));
            }
            other => {
                turn.log(Level::Error, format_args!("startup .bloom bundle failed to import: {other:?}"));
            }
        }
        self.stage = Stage::Done;

        Ok(())
    }
}

impl<D: DefaultPins> Boot<D> {
    /// Imports any startup `.bloom` bundle via `import_bloom`, or marks boot complete when none was requested.
    fn finish_or_open_bloom(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if matches!(self.open_bloom, OpenBloomPlan::None) {
            self.stage = Stage::Done;
            return Ok(());
        }
        turn.to(path::<Tools>(())).ask(&ListTools, &Listing)?;
        self.stage = Stage::ListingToolsForBloom;

        Ok(())
    }

    /// Calls `import_bloom` once `Tools` reports its current revision.
    fn dispatch_open_bloom(&mut self, answered: Answered<Sheets>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let bundle_path = match mem::replace(&mut self.open_bloom, OpenBloomPlan::None) {
            OpenBloomPlan::Configured(path_str) => path_str,
            OpenBloomPlan::None => {
                self.stage = Stage::Done;
                return Ok(());
            }
        };
        let Answered::Yes(sheets) = answered else {
            turn.log(Level::Error, format_args!("startup .bloom import skipped: Tools did not list sheets"));
            self.stage = Stage::Done;
            return Ok(());
        };
        let encoded = to_bytes(&ImportBloom { path: bundle_path, activate: true })?;
        let Ok(input) = turn.put(encoded) else {
            turn.log(Level::Error, format_args!("startup .bloom import skipped: engine blob store full"));
            self.stage = Stage::Done;
            return Ok(());
        };
        turn.to(path::<Tools>(())).ask(
            &CallTool { tool: text!("import_bloom"), revision: sheets.revision, input, caller: Caller::Owner },
            &OpeningBloom,
        )?;
        self.stage = Stage::OpeningBloom;

        Ok(())
    }

    /// Requests the next page of entries from `Journal` to check for [`RELEASE_HEAD`].
    fn start_release_check(
        &mut self,
        started_millis: u64,
        since: Seq,
        has_release: bool,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        turn.to(path::<Journal>(())).ask(&ReadEntries { since, limit: SCAN_PAGE_ENTRIES }, &Reading)?;
        self.stage = Stage::CheckingRelease { started_millis, since, has_release };

        Ok(())
    }

    /// Sends up to [`MOST_STAGING_IN_FLIGHT`] blob stage asks, or appends the atomic genesis batch once all blobs have
    /// been staged.
    fn pump_staging(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Stage::StagingGenesis { started_millis, head, mut in_flight } = self.stage else {
            return Ok(());
        };
        while in_flight < MOST_STAGING_IN_FLIGHT {
            let Some(blob) = self.pending_blobs.pop() else {
                break;
            };
            turn.to(path::<Journal>(())).ask(&StageArtifact { payload: StagePayload::Bytes(blob) }, &Staging)?;
            in_flight += 1;
        }
        if in_flight == 0 && self.pending_blobs.is_empty() {
            let GenesisBatch::Prepared(batch) = self.genesis_batch.clone() else {
                return self.append_booted(started_millis, head, turn);
            };
            return self.append_genesis_batch(started_millis, head, batch, turn);
        }
        self.stage = Stage::StagingGenesis { started_millis, head, in_flight };

        Ok(())
    }

    /// Asks the journal to append the prepared genesis batch (including [`Booted`]) at `expect_head`.
    fn append_genesis_batch(
        &mut self,
        started_millis: u64,
        expect_head: Seq,
        batch: Bytes,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        turn.to(path::<Journal>(())).ask(&Append { expect_head, batch }, &Appending)?;
        self.stage = Stage::AppendingGenesis { started_millis };

        Ok(())
    }

    /// Asks the journal to append [`Booted`] of `started_millis` at `expect_head`.
    fn append_booted(&mut self, started_millis: u64, expect_head: Seq, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut batch = Batch::new();
        batch.event(&Booted { started_millis }, Cause::Seed)?;
        let Ok(batch) = turn.put(to_bytes(&batch)?) else {
            return Err(Fault::new(&Unput)?);
        };
        turn.to(path::<Journal>(())).ask(&Append { expect_head, batch }, &Appending)?;
        self.stage = Stage::Appending { started_millis };

        Ok(())
    }

    /// Appends [`DeskPrewarm`] for the default `desk` session so its ACP agent initializes in the background.
    fn append_prewarm(&mut self, expect_head: Seq, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut batch = Batch::new();
        let prewarm = DeskPrewarm { session: DeskSession::first(DeskId(Str::from_static("desk"))) };
        batch.event(&prewarm, Cause::Seed)?;
        let Ok(batch) = turn.put(to_bytes(&batch)?) else {
            self.stage = Stage::Done;
            return Ok(());
        };
        turn.to(path::<Journal>(())).ask(&Append { expect_head, batch }, &Appending)?;
        self.stage = Stage::Prewarming;

        Ok(())
    }
}

/// Whether any entry in `page` moves [`RELEASE_HEAD`].
fn page_sets_release_head(page: &[Entry]) -> bool {
    page.iter().any(|entry| {
        entry.kind_key == HeadMoved::KEY
            && from_bytes::<HeadMoved>(&entry.payload, &mut Budget::new(4096))
                .is_ok_and(|moved| moved.symbol == RELEASE_HEAD.symbol())
    })
}
