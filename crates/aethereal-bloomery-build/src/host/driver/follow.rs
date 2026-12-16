//! Following the journal: reading history up to startup, recording unfinished builds as failed, and queueing live
//! build requests.

use super::base::BaseCache;
use super::record::{Commit, queue};
use super::toolchain::ToolchainCache;
use super::warm::WarmState;
use super::{Active, Booting, BuildDriver, Following, Page, Paging, Queued};
use crate::host::{BuildDriverSettings, Unfit};
use crate::{BuildFailed, BuildMemo, BuildProgress, BuildRequested, unpack};
use aethereal_actor::{Answered, Beginning, BlockingTurn, Fault, Level, path};
use aethereal_bloomery_journal::{
    Advanced, Batch, Cause, EntriesRead, Entry, GetHead, HeadIs, Journal, Lane, Listen, ReadEntries, Seq,
};
use aethereal_data::{Plain, text};
use std::collections::VecDeque;
use std::vec::Vec;

/// How many entries a page of the log asks for.
const PAGE_ENTRIES: u32 = 256;

/// Why the driver stopped: an entry of the log claims a build's kind and does not read as one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.unfolded")]
pub struct Unfolded {
    /// The entry's position.
    pub seq: Seq,
}

impl BuildDriver {
    pub(super) fn handle_begin(settings: BuildDriverSettings, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let settings = match settings.checked() {
            Ok(settings) => settings,
            Err(unfit) => return Err(Fault::new::<Unfit>(&unfit)?),
        };
        turn.to(path::<Journal>(())).send(&Listen)?;
        turn.to(path::<Journal>(())).ask(&GetHead, &Booting)?;

        Ok(Self {
            settings,
            following: Following::Booting,
            cursor: Seq::ZERO,
            page: Page::Idle,
            memo: BuildMemo::default(),
            progress: BuildProgress::default(),
            lane: Lane::default(),
            queue: VecDeque::new(),
            active: Active::Idle,
            toolchain: ToolchainCache::Unkept,
            base: BaseCache::Unkept,
            latest_toolchain: None,
            warming: WarmState::Idle,
        })
    }

    /// The log's head as the driver began: every entry up to it is history.
    pub(super) fn handle_head_is(
        &mut self,
        (answered, Booting): (Answered<HeadIs>, Booting),
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(HeadIs { head }) = answered else {
            turn.log(Level::Error, format_args!("the journal did not answer its head: {answered:?}"));
            return Ok(());
        };
        self.following = Following::CatchingUp { startup: head };
        self.lane.advanced(head);

        self.follow(turn)
    }

    /// The log moved on.
    pub(super) fn handle_advanced(
        &mut self,
        Advanced { head }: Advanced,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        self.lane.advanced(head);

        self.follow(turn)
    }

    /// A page of the log: each entry folded, and each build requested past the history queued.
    pub(super) fn handle_paged(
        &mut self,
        (answered, Paging): (Answered<EntriesRead>, Paging),
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        self.page = Page::Idle;
        let Answered::Yes(EntriesRead::Read { entries, head }) = answered else {
            turn.log(Level::Error, "the journal did not read its log for the build driver");
            return Ok(());
        };
        self.lane.advanced(head);
        let Ok(entries) = unpack::<Vec<Entry>>(turn.read(&entries)) else {
            turn.log(Level::Error, "a page of the log does not read");
            return Ok(());
        };
        for entry in entries {
            self.fold(&entry, turn)?;
            self.cursor = entry.seq;
            self.caught_up(turn)?;
        }

        self.follow(turn)
    }

    /// Folds `entry` into the memo and the builds' progress, and queues the build it requests once live.
    fn fold(&mut self, entry: &Entry, turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
        let folded = self.memo.fold(entry).and_then(|()| self.progress.fold(entry));
        if let Err(error) = folded {
            turn.log(Level::Error, format_args!("the build driver cannot fold entry {:?}: {error}", entry.seq));
            return Err(Fault::new(&Unfolded { seq: entry.seq })?);
        }

        let toolchain_moved = self.observe_toolchain_head(entry);
        let is_live = self.following == Following::Live;
        if is_live && toolchain_moved {
            self.maybe_warm_toolchain(turn)?;
        }

        // A build is recorded by the position of its request, so the entry requested one when it is recorded there.
        if is_live && let Some(record) = self.progress.build(entry.seq) {
            self.queue.push_back(Queued { build: entry.seq, request: record.request.clone() });
            self.start_next(turn)?;
        }

        Ok(())
    }

    /// Asks for the next page of the log when none is out and the log is ahead.
    pub(super) fn follow(&mut self, turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
        let is_started = self.following != Following::Booting;
        let is_behind = self.cursor < self.lane.head();
        let is_idle = self.page == Page::Idle;
        if is_started && is_behind && is_idle {
            turn.to(path::<Journal>(())).ask(&ReadEntries { since: self.cursor, limit: PAGE_ENTRIES }, &Paging)?;
            self.page = Page::Asked;
        }

        self.caught_up(turn)
    }

    /// Once the history is read, records each build it leaves unfinished as failed: the engine stopped as it ran, and
    /// a build is begun only by the driver that saw it requested.
    fn caught_up(&mut self, turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
        let Following::CatchingUp { startup } = self.following else {
            return Ok(());
        };
        if self.cursor < startup {
            return Ok(());
        }
        self.following = Following::Live;
        self.maybe_warm_toolchain(turn)?;
        let unfinished: Vec<(Seq, BuildRequested)> =
            self.progress.unfinished().map(|(build, record)| (build, record.request.clone())).collect();
        for (build, request) in unfinished {
            let failed = BuildFailed {
                build,
                target: request.target.clone(),
                failed_crate: request.target,
                detail: text!("the engine stopped while the build ran"),
                diagnostics: text!(""),
            };
            let mut batch = Batch::new();
            batch.event(&failed, Cause::Entry(build))?;
            queue(&mut self.lane, &batch, Commit::Recorded, turn)?;
        }

        self.pump_lane(turn)
    }
}
