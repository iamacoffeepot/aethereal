//! [`SabiSeed`]: the root that lays Sabi's toolchain and a base layer of prebuilt crates down in the journal as a
//! launch begins, and points [`SABI_TOOLCHAIN`] and [`BASE_LAYER`] at them, so a build requested without naming either
//! is built with them (ADR-0071).
//!
//! Seeding is idempotent: what it lays down is content-addressed, so the same files come to the same toolchain and base
//! layer, and a launch whose heads already point at them appends nothing. Seeding new files keeps each blob the
//! journal does not hold yet, and moves the heads.
//!
//! ```text
//! SabiSeed ─ PrepareSabiSeed ─> compute ─> SabiSeed ─ ReadEntries ─> Journal   (heads already in place: done)
//!                                                   ─ Stage × blobs, Append { toolchain, base, head moves } ─> Journal
//! ```

mod abi;
mod freshness;
mod source;
#[cfg(test)]
pub mod tests;

pub use abi::{AbiDifference, AbiStamp};
pub use freshness::{BaseFreshness, FreshnessSource, check_base_freshness};

pub use source::{
    BaseSource, Bundle, MOST_UNPACKED_BYTES, Programs, ProgramsFile, SeedSource, Seeded, SetSource, ToolchainSource,
    gunzip, load, seeded,
};

use crate::splash::{self, UpdateBootSplash};
use aethereal_actor::{Answered, Beginning, BlockingTurn, Bytes, Fault, Held, Level, Reply, Top, Turn, actor, path};
use aethereal_bloomery_build::{BaseLayer, SabiToolchain};
use aethereal_bloomery_journal::{
    Append, Appended, EntriesRead, Entry, HeadMoved, Journal, ReadEntries, Ref, Seq, Stage as Keep, StagePayload,
    Staged,
};
use aethereal_bloomery_views::{BASE_LAYER, SABI_TOOLCHAIN};
use aethereal_data::{Bound, Budget, Plain, Str, from_bytes, text, to_bytes};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use std::collections::BTreeMap;
use std::path::Path;

/// How many entries each page of the log read while checking the heads holds.
const PAGE_ENTRIES: u32 = 256;

/// The most blobs kept in the journal at once while seeding.
const MOST_KEEPING_IN_FLIGHT: u32 = 16;

/// The target triple a base layer is compiled for unless `--sabi.triple` names another.
const DEFAULT_TRIPLE: &str = "wasm32-unknown-unknown";

/// The section `sabi`: where Sabi's toolchain and the base layer are seeded from. Each is empty unless given, and
/// nothing is seeded when every source is.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.sabi_seed.settings")]
#[settings]
pub struct SabiSeedSettings {
    /// Sabi's toolchain directory: its `programs` file and `store/`. Seeds the toolchain unless `programs_dir` names
    /// one, the base layer's sysroot from its `libraries=` set unless `sysroot_bundle` names one, and its prebuilt
    /// libraries from its `extra_libraries=` set, when it names one, unless `libraries_bundle` names one.
    #[flag]
    pub toolchain_dir: String,
    /// A directory holding `analyse.wasm`, `emit.wasm`, and `link.wasm`, each raw or gzipped as Sabi releases it
    /// (`analyse.wasm.gz`, read in its place when it is there): the toolchain.
    #[flag]
    pub programs_dir: String,
    /// A `WRB1` sysroot bundle, raw or gzipped (`sysroot.bundle.gz`): the base layer's standard library.
    #[flag]
    pub sysroot_bundle: String,
    /// A `WRB1` bundle of prebuilt third-party crates and procedural macros, raw or gzipped, as `cargo xtask
    /// pack-sabi-base` packs one: laid over the sysroot, which a source must name beside it.
    #[flag]
    pub libraries_bundle: String,
    /// The target triple the base layer was compiled for.
    #[flag]
    pub triple: String,
}

impl Default for SabiSeedSettings {
    fn default() -> Self {
        Self {
            toolchain_dir: String::new(),
            programs_dir: String::new(),
            sysroot_bundle: String::new(),
            libraries_bundle: String::new(),
            triple: String::from(DEFAULT_TRIPLE),
        }
    }
}

impl SabiSeedSettings {
    /// What the settings seed: none when they name no source.
    ///
    /// # Errors
    ///
    /// That they name a bundle of prebuilt libraries and no sysroot to lay it over.
    pub fn source(&self) -> Result<Option<SeedSource>, Str> {
        let toolchain = if !self.programs_dir.is_empty() {
            Some(ToolchainSource::Programs(Str::copy_str(&self.programs_dir)))
        } else if !self.toolchain_dir.is_empty() {
            Some(ToolchainSource::Sabi(Str::copy_str(&self.toolchain_dir)))
        } else {
            None
        };
        let sysroot = if !self.sysroot_bundle.is_empty() {
            Some(SetSource::Bundle(Str::copy_str(&self.sysroot_bundle)))
        } else if !self.toolchain_dir.is_empty() {
            Some(SetSource::Sabi(Str::copy_str(&self.toolchain_dir)))
        } else {
            None
        };
        let libraries = if !self.libraries_bundle.is_empty() {
            Some(SetSource::Bundle(Str::copy_str(&self.libraries_bundle)))
        } else if !self.toolchain_dir.is_empty() {
            Some(SetSource::Sabi(Str::copy_str(&self.toolchain_dir)))
        } else {
            None
        };
        let base = match (sysroot, libraries) {
            (Some(sysroot), libraries) => Some(BaseSource { sysroot, libraries }),
            (None, Some(_)) => {
                return Err(text!(
                    "--sabi.libraries-bundle is laid over a sysroot: name --sabi.sysroot-bundle or --sabi.toolchain-dir"
                ));
            }
            (None, None) => None,
        };
        let has_source = toolchain.is_some() || base.is_some();

        Ok(has_source.then(|| SeedSource { toolchain, base, triple: Str::copy_str(&self.triple) }))
    }
}

/// What [`SabiSeed`] begins with: what to seed, if anything.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.sabi_seed.config")]
pub struct SabiSeedConfig {
    /// What to seed; none when nothing is.
    pub source: Option<SeedSource>,
}

/// A seed laid out, its blobs in the engine's store: what is kept in the journal, and what its heads move to.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.sabi_seed.laid")]
pub struct Laid {
    /// Each raw blob to keep before the batch.
    pub blobs: Vec<Bytes>,
    /// The packed batch of the toolchain, the base layer, and the moves of their heads.
    pub batch: Bytes,
    /// The toolchain it seeds, when it seeds one.
    pub toolchain: Option<Ref<SabiToolchain>>,
    /// The base layer it seeds, when it seeds one.
    pub base: Option<Ref<BaseLayer>>,
}

/// Reads and lays out a seed from the disk, on the compute runner.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.sabi_seed.prepare")]
pub struct PrepareSabiSeed {
    /// What to seed.
    pub source: SeedSource,
}

/// What [`PrepareSabiSeed`] came to.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.sabi_seed.prepared")]
pub enum SabiSeedPrepared {
    /// Laid out.
    Ready(Laid),
    /// A file did not read, or did not read as its layout.
    Failed {
        /// Why.
        detail: Str,
    },
}

/// What a [`SabiSeedPreparer`] begins from: nothing.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.sabi_seed.preparer_config")]
pub struct SabiSeedPreparerConfig;

/// Asks [`SabiSeed`] to run a non-blocking freshness check of its configured libraries bundle against this binary's
/// guest ABI and `source`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.sabi_seed.check_freshness")]
pub struct CheckBaseFreshness {
    /// The local workspace sources to compare too, when the launch names any.
    pub source: FreshnessSource,
}

/// Configuration for [`BaseFreshnessChecker`]: the bundle file and what to compare it with.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.sabi_seed.freshness_checker_config")]
pub struct BaseFreshnessCheckerConfig {
    bundle_path: Str,
    source: FreshnessSource,
}

/// Trigger message sent to [`BaseFreshnessChecker`] so the check runs on its blocking turn off the step thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.sabi_seed.run_freshness_check")]
pub struct RunFreshnessCheck;

/// Blocking child of [`SabiSeed`] that verifies the configured prebuilt base bundle against this binary's guest ABI and
/// `--boot.source-dir` off the step thread, and logs an error for another ABI or a warning if stale (ADR-0072).
#[derive(Debug, Plain)]
#[kind(name = "bloomery.sabi_seed.freshness_checker")]
pub struct BaseFreshnessChecker {
    bundle_path: Str,
    source: FreshnessSource,
}

#[actor(blocking, parent = SabiSeed)]
impl BaseFreshnessChecker {
    fn begin(config: BaseFreshnessCheckerConfig) -> Result<Self, Fault> {
        Ok(Self { bundle_path: config.bundle_path, source: config.source })
    }

    #[tell]
    fn run(&mut self, _: RunFreshnessCheck, turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
        turn.close();
        let bundle_path = Path::new(self.bundle_path.as_str());
        match check_base_freshness(bundle_path, self.source.directory()) {
            Some(BaseFreshness::AbiMismatch { bundle, host }) => {
                turn.log(Level::Error, abi_mismatch_detail(self.bundle_path.as_str(), &bundle, &host));
            }
            Some(BaseFreshness::MissingAbiMetadata) => turn.log(
                Level::Warn,
                format_args!(
                    "Sabi base bundle `{}` records no guest ABI (no whole guest_abi_hash under [abi] in its \
                     .sources.toml sidecar), so it cannot be checked against this bloomery binary; run `cargo xtask pack-sabi-base` to refresh",
                    self.bundle_path,
                ),
            ),
            Some(BaseFreshness::Stale { crates, via_sidecar }) => self.warn_stale(&crates, via_sidecar, turn),
            Some(BaseFreshness::Fresh) | None => {}
        }

        Ok(())
    }
}

impl BaseFreshnessChecker {
    /// Logs the workspace crates the bundle is stale for, the first few by name.
    fn warn_stale(&self, crates: &[String], via_sidecar: bool, turn: &mut BlockingTurn<'_, Self>) {
        let preview_limit = 8;
        let shown = crates.iter().take(preview_limit).cloned().collect::<Vec<_>>().join(", ");
        let suffix = if crates.len() > preview_limit {
            format!(", and {} more", crates.len() - preview_limit)
        } else {
            String::new()
        };

        let method = if via_sidecar {
            "digest mismatch against .sources.toml"
        } else {
            "workspace files newer than bundle (no crate digests in a .sources.toml sidecar)"
        };

        turn.log(
            Level::Warn,
            format_args!(
                "Sabi base bundle `{}` is stale relative to `{}` ({method}) for {} crate(s): {shown}{suffix}; run \
                 `cargo xtask pack-sabi-base` to refresh",
                self.bundle_path,
                self.source,
                crates.len(),
            ),
        );
    }
}

/// Blocking child of [`SabiSeed`] that reads and hashes the seed toolchain from disk off the step thread (ADR-0072).
#[derive(Debug, Plain)]
#[kind(name = "bloomery.sabi_seed.preparer")]
pub struct SabiSeedPreparer;

#[actor(blocking, parent = SabiSeed)]
impl SabiSeedPreparer {
    fn begin(_: SabiSeedPreparerConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn prepare(&mut self, req: PrepareSabiSeed, turn: &mut BlockingTurn<'_, Self>) -> Result<SabiSeedPrepared, Fault> {
        if let Some(SetSource::Bundle(bundle_path)) = req.source.base.as_ref().and_then(|base| base.libraries.as_ref())
        {
            if let Some(BaseFreshness::AbiMismatch { bundle, host }) =
                check_base_freshness(Path::new(bundle_path.as_str()), None)
            {
                turn.close();
                return Ok(SabiSeedPrepared::Failed {
                    detail: abi_mismatch_detail(bundle_path.as_str(), &bundle, &host),
                });
            }
        }
        let Seeded { blobs, batch, toolchain, base } = match load(&req.source) {
            Ok(seeded) => seeded,
            Err(detail) => {
                turn.close();
                return Ok(SabiSeedPrepared::Failed { detail });
            }
        };
        let batch_bytes = match to_bytes(&batch) {
            Ok(bytes) => bytes,
            Err(error) => {
                turn.close();
                return Ok(SabiSeedPrepared::Failed { detail: text!("the seed's batch packs: {error}") });
            }
        };
        let Ok(batch) = turn.put(batch_bytes) else {
            turn.close();
            return Ok(SabiSeedPrepared::Failed { detail: text!("the seed's batch did not fit in the blob budget") });
        };
        let mut laid_blobs = Vec::with_capacity(blobs.len());
        for blob in blobs {
            let Ok(bytes) = turn.put(blob) else {
                turn.close();
                return Ok(SabiSeedPrepared::Failed { detail: text!("a seed blob did not fit in the blob budget") });
            };
            laid_blobs.push(bytes);
        }
        turn.close();

        Ok(SabiSeedPrepared::Ready(Laid { blobs: laid_blobs, batch, toolchain, base }))
    }
}

/// How a launch's seeding ended.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.sabi_seed.outcome")]
pub enum SeedOutcome {
    /// No source was given.
    Unconfigured,
    /// The heads already pointed at what the source lays down: nothing was appended.
    InPlace,
    /// The seed was appended, its first entry here.
    Seeded {
        /// The position of the first head move.
        first: Seq,
    },
    /// The seed was not laid down.
    Failed {
        /// Why.
        detail: Str,
    },
}

/// Where [`SabiSeed`] stands.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.sabi_seed.stage")]
pub enum SeedStage {
    /// The seed is read and laid out on the compute runner.
    Preparing,
    /// The log is read from `since` for where the heads point: each is current when it points at what the seed lays
    /// down, or the seed lays none of its kind.
    Checking {
        /// The seed.
        laid: Laid,
        /// The last entry read.
        since: Seq,
        /// Whether [`SABI_TOOLCHAIN`] points at the seed's toolchain.
        toolchain_current: bool,
        /// Whether [`BASE_LAYER`] points at the seed's base layer.
        base_current: bool,
    },
    /// The seed's blobs are kept, a bounded number at once, before its batch is appended at `head`.
    Keeping {
        /// The seed, its blobs those not yet asked to be kept.
        laid: Laid,
        /// The log's head the batch is appended against.
        head: Seq,
        /// How many keeps are out.
        in_flight: u32,
    },
    /// The seed's batch is appended.
    Appending {
        /// The seed.
        laid: Laid,
    },
    /// Nothing more is done this launch.
    Done(SeedOutcome),
}

/// What the seed keeps for a page of the log it asked for: nothing, as it asks one at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.sabi_seed.paging")]
pub struct Paging;

/// What the seed keeps for a blob it asked the journal to keep: nothing, as it counts them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.sabi_seed.keeping")]
pub struct Keeping;

/// What the seed keeps for its append: nothing, as it has one out at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.sabi_seed.appending")]
pub struct Appending;

/// What the seed keeps for its preparation: nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.sabi_seed.preparing")]
pub struct Preparing;

/// Asks [`SabiSeed`] to answer once startup seeding has settled (or immediately if it has already settled).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.sabi_seed.wait")]
pub struct WaitSabiSeed;

/// Settled startup outcome answered to [`WaitSabiSeed`], including the target toolchain and base layer references when
/// configured.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.sabi_seed.ready")]
pub struct SabiSeedReady {
    /// How startup seeding settled.
    pub outcome: SeedOutcome,
    /// Target toolchain reference laid down by the seed, if any.
    pub toolchain: Option<Ref<SabiToolchain>>,
    /// Target base layer reference laid down by the seed, if any.
    pub base: Option<Ref<BaseLayer>>,
}

/// Target toolchain and base layer references recorded once startup seeding settles.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.sabi_seed.settled_refs")]
enum SettledRefs {
    #[default]
    Unset,
    Recorded {
        toolchain: Option<Ref<SabiToolchain>>,
        base: Option<Ref<BaseLayer>>,
    },
}

impl SettledRefs {
    const fn refs(&self) -> (Option<Ref<SabiToolchain>>, Option<Ref<BaseLayer>>) {
        match self {
            Self::Unset => (None, None),
            Self::Recorded { toolchain, base } => (*toolchain, *base),
        }
    }
}

/// Prebuilt libraries bundle path retained by [`SabiSeed`] for non-blocking startup freshness checks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.sabi_seed.libraries_bundle")]
enum LibrariesBundle {
    #[default]
    Unconfigured,
    Path(Str),
}

/// Seeds Sabi's toolchain and a base layer in the journal as a launch begins, when `--sabi.…` names where from.
#[derive(Bound)]
#[kind(name = "bloomery.sabi_seed")]
pub struct SabiSeed {
    stage: SeedStage,
    settled: SettledRefs,
    waiters: Vec<Held<SabiSeedReady>>,
    libraries_bundle: LibrariesBundle,
}

impl SabiSeed {
    /// Where it stands.
    #[must_use]
    pub const fn stage(&self) -> &SeedStage {
        &self.stage
    }
}

/// It stands up on every host that lists the journal before it.
impl<H: Host> Bootstrap<H> for SabiSeed {
    const SECTION: &'static str = "sabi";
    type Settings = SabiSeedSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(settings: SabiSeedSettings, (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        let source = settings.source().map_err(|why| Unbuilt::Failed(why.as_str().into()))?;
        cx.begin(&(), SabiSeedConfig { source })?;

        Ok(())
    }
}

#[actor(parent = Top, depends(Journal), spawns(SabiSeedPreparer, BaseFreshnessChecker))]
impl SabiSeed {
    /// Reads and lays out the seed when one is named.
    fn begin(config: SabiSeedConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let Some(source) = config.source else {
            return Ok(Self {
                stage: SeedStage::Done(SeedOutcome::Unconfigured),
                settled: SettledRefs::Unset,
                waiters: Vec::new(),
                libraries_bundle: LibrariesBundle::Unconfigured,
            });
        };
        let libraries_bundle = match source.base.as_ref().and_then(|base| base.libraries.as_ref()) {
            Some(SetSource::Bundle(path)) => LibrariesBundle::Path(path.clone()),
            Some(SetSource::Sabi(_)) | None => LibrariesBundle::Unconfigured,
        };
        let Ok(preparer) = turn.spawn::<SabiSeedPreparer>(&(), SabiSeedPreparerConfig) else {
            return Ok(Self {
                stage: SeedStage::Done(SeedOutcome::Failed { detail: text!("the seed preparer could not start") }),
                settled: SettledRefs::Unset,
                waiters: Vec::new(),
                libraries_bundle,
            });
        };
        splash::notify_beginning(
            turn,
            &UpdateBootSplash::seeding_sabi(Str::from_static("Checking compiler toolchain and libraries"), None),
        )?;
        turn.to(preparer).ask(&PrepareSabiSeed { source }, &Preparing)?;

        Ok(Self { stage: SeedStage::Preparing, settled: SettledRefs::Unset, waiters: Vec::new(), libraries_bundle })
    }

    /// Runs a lightweight non-blocking freshness check of the configured prebuilt libraries bundle against this binary's
    /// guest ABI and the check's `source` on a background blocking child.
    #[tell]
    fn check_freshness(&mut self, check: CheckBaseFreshness, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let LibrariesBundle::Path(bundle_path) = self.libraries_bundle.clone() else {
            return Ok(());
        };
        let config = BaseFreshnessCheckerConfig { bundle_path, source: check.source };
        if let Ok(checker) = turn.spawn::<BaseFreshnessChecker>(&(), config) {
            turn.to(checker).send(&RunFreshnessCheck)?;
        }

        Ok(())
    }

    /// Answers immediately once seeding has settled, or holds the caller until startup seeding completes.
    #[request]
    fn wait_ready(&mut self, _: WaitSabiSeed, turn: &mut Turn<'_, Self>) -> Result<Reply<SabiSeedReady>, Fault> {
        if let SeedStage::Done(outcome) = &self.stage {
            let (toolchain, base) = self.settled.refs();
            return Ok(Reply::Now(SabiSeedReady { outcome: outcome.clone(), toolchain, base }));
        }
        let (held, later) = turn.hold();
        self.waiters.push(held);

        Ok(Reply::Later(later))
    }

    /// The seed, laid out: the log is read for where its heads point.
    #[answer]
    fn prepared(
        &mut self,
        (answered, Preparing): (Answered<SabiSeedPrepared>, Preparing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.stage != SeedStage::Preparing {
            return Ok(());
        }
        let laid = match answered {
            Answered::Yes(SabiSeedPrepared::Ready(laid)) => laid,
            Answered::Yes(SabiSeedPrepared::Failed { detail }) => {
                self.fail(detail, turn);
                return Ok(());
            }
            Answered::No(why) => {
                self.fail(text!("the seed was not prepared: {why:?}"), turn);
                return Ok(());
            }
        };

        self.check(laid, turn)
    }

    /// A page of the log: each head move of the seed's heads read, then the next page, or the seed kept or left.
    #[answer]
    fn paged(
        &mut self,
        (answered, Paging): (Answered<EntriesRead>, Paging),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if !matches!(self.stage, SeedStage::Checking { .. }) {
            return Ok(());
        }
        let (entries, head) = match answered {
            Answered::Yes(EntriesRead::Read { entries, head }) => (entries, head),
            Answered::Yes(EntriesRead::Failed) => {
                self.fail(text!("the journal did not read its log"), turn);
                return Ok(());
            }
            Answered::No(why) => {
                self.fail(text!("the journal did not answer a read: {why:?}"), turn);
                return Ok(());
            }
        };
        let bytes = turn.read(&entries);
        let page = match from_bytes::<Vec<Entry>>(bytes, &mut Budget::new(bytes.len().saturating_mul(4).max(65_536))) {
            Ok(page) => page,
            Err(error) => {
                self.fail(text!("a page of the log does not read: {error}"), turn);
                return Ok(());
            }
        };
        let SeedStage::Checking { laid, since, toolchain_current, base_current } = &mut self.stage else {
            return Ok(());
        };
        for moved in page.iter().filter_map(head_move) {
            if moved.symbol == SABI_TOOLCHAIN.symbol() {
                if let Some(toolchain) = laid.toolchain {
                    *toolchain_current = moved.to.typed::<SabiToolchain>() == Some(toolchain);
                }
            } else if moved.symbol == BASE_LAYER.symbol() {
                if let Some(base) = laid.base {
                    *base_current = moved.to.typed::<BaseLayer>() == Some(base);
                }
            }
        }
        let read_to = page.last().map_or(*since, |entry| entry.seq);

        if read_to < head {
            *since = read_to;
            turn.to(path::<Journal>(())).ask(&ReadEntries { since: read_to, limit: PAGE_ENTRIES }, &Paging)?;
            return Ok(());
        }

        let is_in_place = *toolchain_current && *base_current;
        let laid = laid.clone();

        if is_in_place {
            turn.log(Level::Info, "sabi seed already in place");
            return self.finish(SeedOutcome::InPlace, laid.toolchain, laid.base, turn);
        }

        splash::notify(
            turn,
            &UpdateBootSplash::seeding_sabi(Str::from_static("Installing compiler toolchain and libraries"), None),
        )?;
        self.stage = SeedStage::Keeping { laid, head, in_flight: 0 };
        self.keep_next(turn)
    }

    /// A blob was kept, or not.
    #[answer]
    fn kept(
        &mut self,
        (answered, Keeping): (Answered<Staged>, Keeping),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let SeedStage::Keeping { in_flight, .. } = &mut self.stage else {
            return Ok(());
        };
        *in_flight = in_flight.saturating_sub(1);
        match answered {
            Answered::Yes(Staged::Stored { .. }) => self.keep_next(turn),
            other => {
                self.fail(text!("a blob of the seed was not kept: {other:?}"), turn);
                Ok(())
            }
        }
    }

    /// The seed's append: done once committed, checked again when the log moved on, and failed when refused.
    #[answer]
    fn appended(
        &mut self,
        (answered, Appending): (Answered<Appended>, Appending),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let SeedStage::Appending { laid } = &self.stage else {
            return Ok(());
        };
        match answered {
            Answered::Yes(Appended::Committed { first, .. }) => {
                let toolchain = laid.toolchain;
                let base = laid.base;
                turn.log(Level::Info, format_args!("sabi seed appended seq={first:?}"));
                self.finish(SeedOutcome::Seeded { first }, toolchain, base, turn)
            }
            // Another writer moved the log: the heads are read again, as it may have moved them.
            Answered::Yes(Appended::HeadMoved { .. }) => {
                let laid = laid.clone();
                self.check(laid, turn)
            }
            refused => {
                self.fail(text!("the seed was not appended: {refused:?}"), turn);
                Ok(())
            }
        }
    }
}

impl SabiSeed {
    /// Reads the log from its first entry for where the seed's heads point.
    fn check(&mut self, laid: Laid, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path::<Journal>(())).ask(&ReadEntries { since: Seq::ZERO, limit: PAGE_ENTRIES }, &Paging)?;
        let toolchain_current = laid.toolchain.is_none();
        let base_current = laid.base.is_none();
        self.stage = SeedStage::Checking { laid, since: Seq::ZERO, toolchain_current, base_current };

        Ok(())
    }

    /// Asks the journal to keep blobs of the seed up to [`MOST_KEEPING_IN_FLIGHT`] at once, and appends its batch once
    /// every one is kept.
    fn keep_next(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let SeedStage::Keeping { laid, head, in_flight } = &mut self.stage else {
            return Ok(());
        };
        while *in_flight < MOST_KEEPING_IN_FLIGHT {
            let Some(blob) = laid.blobs.pop() else {
                break;
            };
            turn.to(path::<Journal>(())).ask(&Keep { payload: StagePayload::Bytes(blob) }, &Keeping)?;
            *in_flight += 1;
        }
        let is_kept = *in_flight == 0 && laid.blobs.is_empty();

        if is_kept {
            turn.to(path::<Journal>(())).ask(&Append { expect_head: *head, batch: laid.batch.clone() }, &Appending)?;
            let laid = laid.clone();
            self.stage = SeedStage::Appending { laid };
        }

        Ok(())
    }

    /// Transitions seeding to `Done` and answers every parked [`WaitSabiSeed`] caller.
    fn finish(
        &mut self,
        outcome: SeedOutcome,
        toolchain: Option<Ref<SabiToolchain>>,
        base: Option<Ref<BaseLayer>>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.settled = SettledRefs::Recorded { toolchain, base };
        self.stage = SeedStage::Done(outcome.clone());
        let reply = SabiSeedReady { outcome, toolchain, base };
        for held in self.waiters.drain(..) {
            turn.answer(held, &reply)?;
        }

        Ok(())
    }

    /// Ends the launch's seeding as failed, saying why.
    fn fail(&mut self, detail: Str, turn: &mut Turn<'_, Self>) {
        turn.log(Level::Error, format_args!("sabi seed failed: {detail}"));
        let outcome = SeedOutcome::Failed { detail };
        self.stage = SeedStage::Done(outcome.clone());
        let reply = SabiSeedReady { outcome, toolchain: None, base: None };
        for held in self.waiters.drain(..) {
            let _ = turn.answer(held, &reply);
        }
    }
}

/// Actionable error message naming a mismatched Sabi base bundle, both guest ABI hashes, and the repack command.
fn abi_mismatch_detail(bundle_path: &str, bundle: &AbiStamp, host: &AbiStamp) -> Str {
    text!(
        "Sabi base bundle `{bundle_path}` was built with another guest ABI than this bloomery binary: {}; guests built          over it will not load; run `cargo xtask pack-sabi-base` from this binary's commit to rebuild it",
        AbiDifference { bundle, host },
    )
}

/// The head move `entry` records, when it is one.
fn head_move(entry: &Entry) -> Option<HeadMoved> {
    let empty = BTreeMap::new();
    entry.dispatch(&empty).on(|moved: HeadMoved| moved).finish().into_handled()
}
