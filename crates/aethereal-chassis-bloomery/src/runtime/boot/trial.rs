//! The trial of a deployed screen that stands in place of one the board pins by default, such as the desk, as a launch
//! restores it or as its session deploys it: one that does not last is not restored, as nothing else is left to work
//! with (Bloomery ADR-0003).

use super::deploys::{DeployedScreenTried, TrialOutcome};
use super::{Appending, Boot, BootTimer, PublishingStage, Reading, Unput};
use aethereal_actor::{Answered, Bytes, Fault, Guard, Level, Sleep, Turn, path};
use aethereal_bloomery_journal::{
    Append, Appended, Batch, Cause, EntriesRead, Entry, Journal, Listen, ReadEntries, Seq,
};
use aethereal_bloomery_views::BuildDeployed;
use aethereal_data::{Bound, Budget, KindName, Plain, from_bytes, to_bytes};
use aethereal_library::{BytesPublished, Library, PublishBytes};
use aethereal_ui::{BoardInspectReply, DefaultPins, InspectBoardScreen, Screens};
use core::mem;
use core::time::Duration;
use std::collections::{BTreeMap, BTreeSet};

/// How long a screen is given on its new code before it is looked at, and between looks.
const LOOK_MILLIS: u64 = 250;

/// The most looks at a screen that shows nothing yet.
const MOST_LOOKS: u32 = 40;

/// The most entries of the log read at once for the deploys among them.
const PAGE_ENTRIES: u32 = 64;

/// Context kept while the board inspects a screen on trial.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.looking_at_screen")]
pub struct LookingAtScreen {
    pub kind: KindName,
}

/// What follows once a trial's outcome is journaled.
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.boot.after_trial_journaled")]
enum Then {
    Nothing,
    Publish { modules: Vec<Bytes>, which: PublishingStage },
}

/// One batch of outcomes being appended.
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.boot.trial_append")]
struct TrialAppend {
    id: u32,
    batch: Bytes,
    then: Then,
}

/// A screen published and not yet seen to stand.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.watched_screen")]
struct WatchedScreen {
    kind: KindName,
    looks: u32,
}

/// How far the log is read for this session's deploys.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.deploys_read")]
enum DeploysRead {
    /// This launch is not in the log yet.
    #[default]
    Unbegun,
    /// Through `since`, and the journal said no more.
    Rested { since: Seq },
    /// Through `since`, with the next page asked for, and the log said to reach `head`.
    Asked { since: Seq, head: Seq },
}

/// The screens on trial in this launch.
#[derive(Debug, Clone, Default, Bound)]
#[kind(name = "bloomery.boot.screen_trials")]
pub struct ScreenTrials {
    next: u32,
    appends: Vec<TrialAppend>,
    /// Those being published.
    publishing: Vec<KindName>,
    watched: Vec<WatchedScreen>,
    /// Those that ended, which no deploy brings back before the next launch.
    gone: BTreeSet<KindName>,
    deploys: DeploysRead,
}

impl<D: DefaultPins> Boot<D> {
    /// Asks the library to publish `modules`, the code of `screens` among it. That they are tried is journaled first, so
    /// the next launch knows of it however this one ends.
    pub fn publish_on_trial(
        &mut self,
        modules: Vec<Bytes>,
        screens: &[KindName],
        which: PublishingStage,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if screens.is_empty() {
            turn.to(path::<Library>(())).ask(&PublishBytes { modules }, &which)?;
            return Ok(());
        }

        self.trials.publishing = screens.to_vec();
        self.journal_trials(screens, TrialOutcome::Begun, Then::Publish { modules, which }, turn)
    }

    /// Appends that `outcome` is how each of `kinds` fared, and then does what `then` says.
    fn journal_trials<S: Guard<Self>>(
        &mut self,
        kinds: &[KindName],
        outcome: TrialOutcome,
        then: Then,
        turn: &mut Turn<'_, Self, S>,
    ) -> Result<(), Fault> {
        let mut batch = Batch::new();
        for kind in kinds {
            batch.event(&DeployedScreenTried { kind: kind.clone(), outcome }, Cause::Seed)?;
        }
        let Ok(batch) = turn.put(to_bytes(&batch)?) else {
            return Err(Fault::new(&Unput)?);
        };

        let id = self.trials.next;
        self.trials.next = id.wrapping_add(1);
        let append = Append { expect_head: Seq::ZERO, batch: batch.clone() };
        turn.to(path::<Journal>(())).ask(&append, &Appending::Trial { id })?;
        self.trials.appends.push(TrialAppend { id, batch, then });

        Ok(())
    }

    /// What became of the append of a trial's outcome, made again when the log moved.
    pub fn handle_trial_appended(
        &mut self,
        id: u32,
        answered: Answered<Appended>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(at) = self.trials.appends.iter().position(|append| append.id == id) else {
            return Ok(());
        };
        if let Answered::Yes(Appended::HeadMoved { actual }) = answered {
            let append = Append { expect_head: actual, batch: self.trials.appends[at].batch.clone() };
            turn.to(path::<Journal>(())).ask(&append, &Appending::Trial { id })?;
            return Ok(());
        }

        let TrialAppend { then, .. } = self.trials.appends.remove(at);
        let is_journaled = matches!(answered, Answered::Yes(Appended::Committed { .. }));
        if !is_journaled {
            turn.log(Level::Error, format_args!("a screen's trial was not journaled: {answered:?}"));
        }

        self.after_trial_journaled(is_journaled, then, turn)
    }

    /// Publishes what waited on the journal. Unless it `is_journaled` that the screens are tried they are not, as the
    /// next launch would not know it if they did not stand.
    fn after_trial_journaled(
        &mut self,
        is_journaled: bool,
        then: Then,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Then::Publish { modules, which } = then else {
            return Ok(());
        };
        if is_journaled {
            turn.to(path::<Library>(())).ask(&PublishBytes { modules }, &which)?;
            return Ok(());
        }

        self.trials.publishing.clear();
        self.handle_stage_published(Answered::Yes(BytesPublished::Nothing), which, turn)
    }

    /// The library answered a publish: the screens it made code for are watched, and those it did not never ran.
    pub fn judge_published(
        &mut self,
        answered: &Answered<BytesPublished>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let screens = mem::take(&mut self.trials.publishing);
        if screens.is_empty() {
            return Ok(());
        }
        if !matches!(answered, Answered::Yes(BytesPublished::Published { .. })) {
            return self.journal_trials(&screens, TrialOutcome::Unpublished, Then::Nothing, turn);
        }

        for kind in screens {
            self.watch(kind, turn);
        }

        Ok(())
    }

    /// Looks at the screen of `kind` from now on, until it stands on the code it was just given.
    fn watch(&mut self, kind: KindName, turn: &mut Turn<'_, Self>) {
        if let Some(watched) = self.trials.watched.iter_mut().find(|watched| watched.kind == kind) {
            watched.looks = 0;
            return;
        }

        self.trials.watched.push(WatchedScreen { kind: kind.clone(), looks: 0 });
        Self::look_later(kind, turn);
    }

    /// Reads the log from `head`, where this launch is in it, for what its session deploys: not when it is not in it.
    pub fn follow_deploys(&mut self, head: Seq, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if head == Seq::ZERO {
            return Ok(());
        }
        self.trials.deploys = DeploysRead::Rested { since: head };
        turn.to(path::<Journal>(())).send(&Listen)?;

        Ok(())
    }

    /// The log reaches `to`: what it holds past what was read is asked for, unless a page is already.
    pub fn read_deploys(&mut self, to: Seq, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match self.trials.deploys {
            DeploysRead::Rested { since } if to > since => {
                turn.to(path::<Journal>(()))
                    .ask(&ReadEntries { since, limit: PAGE_ENTRIES }, &Reading::SessionDeploys)?;
                self.trials.deploys = DeploysRead::Asked { since, head: to };
            }
            DeploysRead::Asked { since, head } => {
                self.trials.deploys = DeploysRead::Asked { since, head: head.max(to) };
            }
            DeploysRead::Unbegun | DeploysRead::Rested { .. } => {}
        }

        Ok(())
    }

    /// A page of the log: each default screen a deploy in it made code for is watched. A page that does not read is
    /// passed over, which leaves a screen it deployed as one not seen to stand.
    pub fn handle_deploys_read(
        &mut self,
        answered: Answered<EntriesRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let DeploysRead::Asked { head, .. } = self.trials.deploys else {
            return Ok(());
        };
        let page = match answered {
            Answered::Yes(EntriesRead::Read { entries, .. }) => {
                let bytes = turn.read(&entries);
                let mut budget = Budget::new(bytes.len().saturating_mul(4).max(65_536));
                from_bytes::<Vec<Entry>>(bytes, &mut budget).unwrap_or_default()
            }
            Answered::Yes(EntriesRead::Failed) | Answered::No(_) => Vec::new(),
        };
        let Some(since) = page.last().map(|entry| entry.seq) else {
            turn.log(Level::Error, format_args!("the log was not read for deploys through {head:?}"));
            self.trials.deploys = DeploysRead::Rested { since: head };
            return Ok(());
        };

        let schemas = BTreeMap::new();
        let mut deployed = BTreeSet::new();
        for entry in &page {
            let _ = entry.dispatch(&schemas).on(|made: BuildDeployed| deployed.extend(made.kinds));
        }
        for kind in deployed {
            let is_default = self.default_screens.iter().any(|screen| screen.kind == kind);
            if is_default && !self.trials.gone.contains(&kind) {
                self.watch(kind, turn);
            }
        }

        self.trials.deploys = DeploysRead::Rested { since };
        self.read_deploys(head, turn)
    }

    fn look_later(kind: KindName, turn: &mut Turn<'_, Self>) {
        let until = turn.now() + Duration::from_millis(LOOK_MILLIS);
        if let Err(refused) = turn.run(&Sleep { until }, &BootTimer::LookAtScreen { kind }) {
            turn.log(Level::Error, format_args!("a screen on trial cannot be looked at: {refused:?}"));
        }
    }

    /// Asks the board what a screen on trial shows, unless it has ended. A host with no timer answers at once, and looks
    /// then.
    pub fn handle_look_due(&mut self, kind: KindName, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let is_watched = self.trials.watched.iter().any(|watched| watched.kind == kind);
        let pinned = self.default_screens.iter().find(|screen| screen.kind == kind).filter(|_| is_watched);
        let Some(screen) = pinned else {
            return Ok(());
        };
        let inspect =
            InspectBoardScreen { name: screen.name.clone(), focus_path: None, include_non_interactive: Some(true) };
        turn.to(path::<Screens<D>>(())).ask(&inspect, &LookingAtScreen { kind })?;

        Ok(())
    }

    /// What a screen on trial shows: it stands once it shows anything, or once it has stood through every look when it
    /// is one the board cannot inspect.
    pub fn handle_screen_looked_at(
        &mut self,
        kind: KindName,
        answered: &Answered<BoardInspectReply>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(at) = self.trials.watched.iter().position(|watched| watched.kind == kind) else {
            return Ok(());
        };
        self.trials.watched[at].looks += 1;
        let was_last = self.trials.watched[at].looks >= MOST_LOOKS;
        let stands = match answered {
            Answered::Yes(BoardInspectReply::Inspected(shown)) => shown.node_count > 0,
            Answered::Yes(BoardInspectReply::Refused(_)) => was_last,
            Answered::No(_) => false,
        };
        if stands {
            self.trials.watched.remove(at);
            return self.journal_trials(&[kind], TrialOutcome::Ready, Then::Nothing, turn);
        }
        if was_last {
            self.trials.watched.remove(at);
            turn.log(
                Level::Error,
                format_args!("the deployed screen {kind} shows nothing, so it is not seen to stand"),
            );
            return Ok(());
        }
        Self::look_later(kind, turn);

        Ok(())
    }

    /// A screen the board pinned by default ended: one that faulted is journaled, whoever published its code, for
    /// the next launch to judge the deploy that made it.
    pub fn default_screen_ended<S: Guard<Self>>(
        &mut self,
        kind: KindName,
        faulted: bool,
        turn: &mut Turn<'_, Self, S>,
    ) -> Result<(), Fault> {
        self.trials.watched.retain(|watched| watched.kind != kind);
        self.trials.gone.insert(kind.clone());
        if !faulted {
            return Ok(());
        }
        turn.log(Level::Error, format_args!("the screen {kind} faulted"));

        self.journal_trials(&[kind], TrialOutcome::Faulted, Then::Nothing, turn)
    }
}
