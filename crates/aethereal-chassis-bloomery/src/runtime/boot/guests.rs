//! What [`Boot`] reads of the journal before it installs this binary's guests: what stands live, what a binary last
//! installed, and each module whose own word decides whether the user's guest runs here (Bloomery ADR-0003, §2.3).

use super::super::asked::Asked as _;
use super::super::release::{
    BundledGuests, Facts, GuestFacts, GuestSets, KeptGuests, LiveGuests, Meanwhile, Release, StaleGuest, undecided,
};
use super::scan::{BundledGuestsHead, JournalScanState, LiveHeads, ReleaseHead};
use super::{Boot, ReadingArtifact, Stage};
use aethereal_actor::{Answered, Fault, Level, Turn, path};
use aethereal_bloomery_agent::AgentSet;
use aethereal_bloomery_journal::{ArtifactRead, Blob, Journal, ReadArtifact, Ref, Seq};
use aethereal_bloomery_stage::{StageBus, StageSet, StageUpgradeNotice, StageUpgradeState};
use aethereal_data::{Digest, Plain, Str, text};
use aethereal_ui::DefaultPins;
use core::mem;

/// Whose guests an artifact holds: those standing live, or those a binary last installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.guests_of")]
pub enum GuestsOf {
    Live,
    /// Read from what stood as the last launch had installed its own, in a journal no launch recorded that in.
    LastLaunch,
}

/// One artifact [`Boot`] reads to tell the user's guests from the binary's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.guest_read")]
pub enum GuestRead {
    Release(GuestsOf),
    Reactors(GuestsOf),
    Stages(GuestsOf),
    Agents(GuestsOf),
    /// The [`BundledGuests`] the last binary recorded.
    Installed,
    /// One module of a live set.
    Module(Ref<Blob>),
}

/// What [`Boot`] has read so far, and how many reads it waits for.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.guest_reads")]
pub struct GuestReads {
    pub release: Option<Release>,
    pub live: LiveGuests,
    pub installed: BundledGuests,
    pub facts: Facts,
    waiting: u32,
}

impl GuestReads {
    /// Keeps the artifact `read` is of, or why it does not read.
    ///
    /// A live set in a layout this binary does not read holds nothing it could run, and is taken for empty. What was last
    /// installed is then nothing too, so every live guest is kept as the user's.
    fn keep<D>(
        &mut self,
        read: GuestRead,
        digest: Digest,
        answered: Answered<ArtifactRead>,
        turn: &Turn<'_, Boot<D>>,
    ) -> Result<(), Str> {
        match read {
            GuestRead::Release(whose) => {
                let release = turn.artifact::<Release>(digest, answered)?;
                let sets = self.sets_of(whose);
                sets.programs.clone_from(&release.programs);
                sets.screens.clone_from(&release.screens);
                if whose == GuestsOf::Live {
                    self.release = Some(release);
                }
            }
            GuestRead::Reactors(whose) => self.sets_of(whose).reactors = turn.artifact(digest, answered)?,
            GuestRead::Stages(whose) => {
                let StageSet { bundles } = turn.artifact(digest, answered)?;
                self.sets_of(whose).stages = bundles;
            }
            GuestRead::Agents(whose) => {
                let AgentSet { bundles } = turn.artifact(digest, answered)?;
                self.sets_of(whose).agents = bundles;
            }
            GuestRead::Installed => self.installed = turn.artifact(digest, answered)?,
            GuestRead::Module(module) => {
                let Blob(wasm) = turn.artifact(digest, answered)?;
                self.facts.insert(module, GuestFacts::of(&wasm));
            }
        }

        Ok(())
    }

    const fn sets_of(&mut self, whose: GuestsOf) -> &mut GuestSets {
        match whose {
            GuestsOf::Live => &mut self.live.sets,
            GuestsOf::LastLaunch => &mut self.installed.guests,
        }
    }
}

/// What is read first: the live release and sets, and what was last installed, as recorded or as the last launch left it.
fn first_reads(scan: &JournalScanState) -> Vec<(GuestRead, Digest)> {
    let mut reads = reads_of(GuestsOf::Live, &scan.heads);
    match scan.bundled_guests {
        BundledGuestsHead::At(installed) => reads.push((GuestRead::Installed, installed.digest())),
        BundledGuestsHead::Unset => reads.extend(reads_of(GuestsOf::LastLaunch, &scan.last_launch.heads)),
    }

    reads
}

fn reads_of(whose: GuestsOf, heads: &LiveHeads) -> Vec<(GuestRead, Digest)> {
    let release = match heads.release {
        ReleaseHead::At(release) => Some(release.digest()),
        ReleaseHead::Unset => None,
    };
    let reads = [
        (GuestRead::Release(whose), release),
        (GuestRead::Reactors(whose), heads.reactors.digest()),
        (GuestRead::Stages(whose), heads.stages.digest()),
        (GuestRead::Agents(whose), heads.agents.digest()),
    ];

    reads.into_iter().filter_map(|(read, digest)| Some((read, digest?))).collect()
}

impl<D: DefaultPins> Boot<D> {
    /// Reads what tells the user's guests from the binary's, ahead of [`PrepareBundledRefresh`].
    ///
    /// [`PrepareBundledRefresh`]: super::super::release::PrepareBundledRefresh
    pub fn read_guests(&mut self, started_millis: u64, head: Seq, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let (deployed, built) = (self.scan.deployed_crates(), self.scan.built_modules());
        let live = LiveGuests { deployed, built, head, ..LiveGuests::default() };
        let installed = BundledGuests { since: self.scan.last_launch.at, ..BundledGuests::default() };
        self.guest_reads = GuestReads { live, installed, ..GuestReads::default() };
        self.stage = Stage::ReadingGuests { started_millis, head };

        self.ask_guests(first_reads(&self.scan), turn)
    }

    fn ask_guests(&mut self, reads: Vec<(GuestRead, Digest)>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        for (read, digest) in reads {
            turn.to(path::<Journal>(())).ask(&ReadArtifact { digest }, &ReadingArtifact::Guests { read, digest })?;
            self.guest_reads.waiting += 1;
        }

        Ok(())
    }

    /// One artifact of [`Self::read_guests`] was read: once all are, the modules whose own word is needed are read, and
    /// once those are, the refresh is prepared. A journal that fails to read leaves every guest as it stands.
    pub fn handle_guest_read(
        &mut self,
        read: GuestRead,
        digest: Digest,
        answered: Answered<ArtifactRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Stage::ReadingGuests { started_millis, head } = self.stage else {
            return Ok(());
        };
        if matches!(answered, Answered::No(_) | Answered::Yes(ArtifactRead::Failed)) {
            turn.log(
                Level::Error,
                format_args!("bundled guests are left as they stand: the journal did not read {read:?}"),
            );
            return self.append_booted(started_millis, head, turn);
        }
        if let Err(why) = self.guest_reads.keep(read, digest, answered, turn) {
            turn.log(Level::Warn, format_args!("{read:?} does not read for the bundled guests' refresh: {why}"));
        }

        self.guest_reads.waiting = self.guest_reads.waiting.saturating_sub(1);
        if self.guest_reads.waiting > 0 {
            return Ok(());
        }
        if !matches!(read, GuestRead::Module(_)) {
            let modules = undecided(&self.guest_reads.live.sets, &self.guest_reads.installed.guests);
            let reads = modules.into_iter().map(|module| (GuestRead::Module(module), module.digest())).collect();
            self.ask_guests(reads, turn)?;
            if self.guest_reads.waiting > 0 {
                return Ok(());
            }
        }

        let reads = mem::take(&mut self.guest_reads);
        self.spawn_bundled_refresh(started_millis, head, reads, turn)
    }

    /// Tells what became of the user's guests: those this binary ships another version of, those a shipped one stands in
    /// for, and those to be rebuilt, which are restored as any deployed stage is.
    pub fn tell_kept_guests(&mut self, kept: KeptGuests, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let KeptGuests { updates, replaced, stale } = kept;
        if !updates.is_empty() {
            let names = joined(&updates);
            turn.log(
                Level::Info,
                format_args!("this version of Bloomery ships other versions of {names}, and yours are kept over them"),
            );
            let state = StageUpgradeState::Kept { guests: updates };
            turn.to(path::<StageBus>(())).send(&StageUpgradeNotice { state })?;
        }
        if !replaced.is_empty() {
            let names = joined(&replaced);
            Self::report_restore_warning(
                text!(
                    "this version of Bloomery cannot run your {names}, and runs its own in their place: bring yours up to date and deploy them again"
                ),
                turn,
            );
        }

        for guest in stale {
            self.rebuild_stale_guest(guest, turn);
        }

        Ok(())
    }

    /// Queues the rebuild of `guest` for this binary from the tree it was deployed of, as a stale project stage's, or
    /// says that it cannot be. What stands in for it until then is not published over by a restore.
    fn rebuild_stale_guest(&mut self, guest: StaleGuest, turn: &mut Turn<'_, Self>) {
        let StaleGuest { name, module, meanwhile } = guest;
        if meanwhile == Meanwhile::Shipped {
            for group in self.pending_restores.iter_mut().chain(self.shelved_restores.values_mut()) {
                group.leave_out(module);
            }
        }
        let group = self.scan.restored_group(&[module], Vec::new(), Vec::new());
        let detail = text!("`{name}` was deployed on another version of Bloomery");
        if self.try_queue_stage_rebuild(&group, Vec::new(), detail, turn) {
            return;
        }

        let runs = match meanwhile {
            Meanwhile::Shipped => "this one's own runs in its place",
            Meanwhile::Stale => "it runs as it was built, and may miss input or messages that have changed since",
        };
        Self::report_restore_warning(
            text!(
                "your `{name}` was built for another version of Bloomery and cannot be rebuilt for this one here, so {runs}: deploy a new build of it"
            ),
            turn,
        );
    }
}

fn joined(names: &[Str]) -> Str {
    Str::from_owned(names.iter().map(Str::as_str).collect::<Vec<_>>().join(", "))
}
