//! Which deploys stand: what the journal's [`BuildDeployed`]s published, less those rolled back, and which of them a
//! launch restores (ADR-0071, Bloomery ADR-0003).

use aethereal_bloomery_journal::{Blob, Ref, Seq};
use aethereal_bloomery_tree::Commit;
use aethereal_bloomery_views::BuildDeployed;
use aethereal_data::{KindName, Migrate, Plain};
use std::collections::{BTreeMap, BTreeSet};

/// Journaled by the first launch that restores every deploy standing. Each launch before it put back the release's own
/// screens over all but the last deploy, so a deploy it did not restore is not brought back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.deploys_kept")]
pub struct DeploysKept;

/// How a screen that the board pins by default fared on a deploy's code.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.deployed_screen_tried")]
pub struct DeployedScreenTried {
    pub kind: KindName,
    pub outcome: TrialOutcome,
}

/// Where the trial of a screen stands. What a launch makes of one is [`Fared`]'s to say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.deployed_screen_trial")]
pub enum TrialOutcome {
    /// A launch is about to publish it.
    Begun,
    /// It stood, with something to show.
    Ready,
    /// The library did not publish it, so it never ran.
    Unpublished,
    /// It faulted, in the launch that restored it or the session that deployed it.
    Faulted,
}

/// How a screen has fared on one deploy's code. One that faults before it stood is left by the next launch. One that
/// faulted after it had stood, or whose launch ended before it was seen to stand, as by a quit or a power cut, is tried
/// once more, and left when two launches in a row end so.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.fared")]
enum Fared {
    /// Nothing counts against it: the last launch to run it ended well, or none has.
    Well,
    /// The last launch to run it did not see it stand, or it faulted after it had stood.
    Doubted,
    /// This session deployed it, and has not seen it stand.
    Deployed,
    /// This launch runs it, and has not seen it stand.
    Trying,
    /// As [`Trying`](Self::Trying), when it was doubted.
    TryingAgain,
    /// It stood, in this launch.
    Standing,
    /// As [`Standing`](Self::Standing), when it was doubted.
    StandingAgain,
    /// It did not last, in this launch: the next leaves it, and says so.
    Failed,
    /// A launch has left it.
    Left,
}

impl Fared {
    /// What the next launch makes of it, when this one ends here.
    const fn at_next_launch(self) -> Self {
        match self {
            Self::Well | Self::Deployed | Self::Standing | Self::StandingAgain => Self::Well,
            Self::Doubted | Self::Trying => Self::Doubted,
            Self::TryingAgain | Self::Failed | Self::Left => Self::Left,
        }
    }

    /// What it is once its trial stands at `outcome`. One that is not running is not judged by the fault of the screen
    /// Bloomery ships, which stands there then.
    const fn after(self, outcome: TrialOutcome) -> Self {
        match (outcome, self) {
            (TrialOutcome::Begun, Self::Well | Self::Deployed | Self::Standing) => Self::Trying,
            (TrialOutcome::Begun, Self::Doubted | Self::StandingAgain) => Self::TryingAgain,
            (TrialOutcome::Ready, Self::Deployed | Self::Trying) => Self::Standing,
            (TrialOutcome::Ready, Self::TryingAgain) => Self::StandingAgain,
            (TrialOutcome::Unpublished, Self::Trying) => Self::Well,
            (TrialOutcome::Unpublished, Self::TryingAgain) | (TrialOutcome::Faulted, Self::Standing) => Self::Doubted,
            (TrialOutcome::Faulted, Self::Deployed | Self::Trying | Self::TryingAgain | Self::StandingAgain) => {
                Self::Failed
            }
            (_, same) => same,
        }
    }
}

/// One deploy, as the library last published it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.deploy")]
pub struct Deploy {
    commit: Ref<Commit>,
    builds: Vec<Seq>,
    /// The module each of its builds linked.
    pub modules: Vec<Ref<Blob>>,
    /// Each kind the modules make.
    pub kinds: Vec<KindName>,
    /// Where its modules were last published: its [`BuildDeployed`], or the last that made it again.
    pub live_since: Seq,
    /// How each kind's screen has fared.
    fared: BTreeMap<KindName, Fared>,
}

impl Deploy {
    /// Its modules were published in this session, at `seq`.
    fn went_live(&mut self, seq: Seq) {
        self.live_since = seq;
        self.fared = self.kinds.iter().map(|kind| (kind.clone(), Fared::Deployed)).collect();
    }

    fn is_left(&self) -> bool {
        self.fared.values().any(|fared| fared.at_next_launch() == Fared::Left)
    }
}

/// The deploys of a journal that stand, in order.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.deploys")]
pub struct Deploys {
    /// Each not rolled back since, by the position of its [`BuildDeployed`].
    standing: BTreeMap<Seq, Deploy>,
    /// The deploy that last made each kind, whose module is its head in the library.
    live_kinds: BTreeMap<KindName, Seq>,
    /// Whether a launch journaled [`DeploysKept`].
    is_keeping: bool,
    /// The last launch before that, and the one deploy it restored that no project is pinned by.
    kept_since: Seq,
    restored_then: BTreeSet<Seq>,
}

impl Default for Deploys {
    fn default() -> Self {
        Self {
            standing: BTreeMap::new(),
            live_kinds: BTreeMap::new(),
            is_keeping: false,
            kept_since: Seq::ZERO,
            restored_then: BTreeSet::new(),
        }
    }
}

impl Deploys {
    /// Each deploy standing, in the order they went live.
    pub fn iter(&self) -> impl Iterator<Item = (Seq, &Deploy)> {
        self.standing.iter().map(|(&seq, deploy)| (seq, deploy))
    }

    /// The last deploy.
    #[must_use]
    pub fn last(&self) -> Option<Seq> {
        self.standing.keys().next_back().copied()
    }

    /// The deploy whose module is the head of `kind`.
    #[must_use]
    pub fn that_makes(&self, kind: &KindName) -> Option<Seq> {
        self.live_kinds.get(kind).copied()
    }

    /// Whether a launch has journaled [`DeploysKept`].
    #[must_use]
    pub const fn is_keeping(&self) -> bool {
        self.is_keeping
    }

    /// Whether the deploy at `seq` is restored though no project is pinned by it: not when a launch that kept none had
    /// put it back, nor when its screen did not last.
    #[must_use]
    pub fn is_kept(&self, seq: Seq) -> bool {
        let was_put_back = seq <= self.kept_since && !self.restored_then.contains(&seq);
        let is_left = self.standing.get(&seq).is_some_and(Deploy::is_left);

        !(was_put_back || is_left)
    }

    /// The screens that the launch now starting is the first to leave.
    #[must_use]
    pub fn newly_left(&self) -> BTreeSet<KindName> {
        let is_newly_left = |fared: Fared| fared != Fared::Left && fared.at_next_launch() == Fared::Left;
        let live = self.live_kinds.iter().filter_map(|(kind, seq)| Some((kind, self.standing.get(seq)?)));
        let left = live.filter(|(kind, deploy)| deploy.fared.get(*kind).copied().is_some_and(is_newly_left));

        left.map(|(kind, _)| kind.clone()).collect()
    }

    /// The modules of `deployed` are live: each kind they make is theirs now. One naming no build rolled back to the
    /// release, so nothing deployed before it stands; and an earlier deploy made again, as a preview left puts back the
    /// one it was entered from, rolls back to it. Either way its screens are given a new trial.
    pub fn deployed(&mut self, seq: Seq, deployed: &BuildDeployed) {
        let BuildDeployed { commit, builds, modules, kinds, .. } = deployed;
        let again = self.standing.iter().find(|(_, deploy)| deploy.commit == *commit && deploy.builds == *builds);
        let again = again.map(|(&earlier, _)| earlier);
        if builds.is_empty() {
            self.roll_back_past(Seq::ZERO);
            return;
        }
        if let Some(earlier) = again {
            self.roll_back_past(earlier);
            if let Some(deploy) = self.standing.get_mut(&earlier) {
                deploy.went_live(seq);
            }
            return;
        }

        for kind in kinds {
            self.live_kinds.insert(kind.clone(), seq);
        }
        let (commit, builds, modules, kinds) = (*commit, builds.clone(), modules.clone(), kinds.clone());
        let mut deploy = Deploy { commit, builds, modules, kinds, live_since: seq, fared: BTreeMap::new() };
        deploy.went_live(seq);
        self.standing.insert(seq, deploy);
    }

    fn roll_back_past(&mut self, last: Seq) {
        self.standing.retain(|seq, _| *seq <= last);
        self.live_kinds.clear();
        for (seq, deploy) in &self.standing {
            self.live_kinds.extend(deploy.kinds.iter().map(|kind| (kind.clone(), *seq)));
        }
    }

    /// From here on a launch restores every deploy standing.
    pub const fn keep(&mut self) {
        self.is_keeping = true;
    }

    /// A launch began at `seq`. One of a binary that kept no deploy restored only `restored`, if any.
    pub fn booted(&mut self, seq: Seq, restored: Option<Seq>) {
        for fared in self.standing.values_mut().flat_map(|deploy| deploy.fared.values_mut()) {
            *fared = fared.at_next_launch();
        }
        if !self.is_keeping {
            self.kept_since = seq;
            self.restored_then = restored.into_iter().collect();
        }
    }

    /// The screen of the deploy that makes its kind was tried.
    pub fn tried(&mut self, tried: &DeployedScreenTried) {
        let DeployedScreenTried { kind, outcome } = tried;
        let live = self.that_makes(kind).and_then(|seq| self.standing.get_mut(&seq));
        if let Some(fared) = live.and_then(|deploy| deploy.fared.get_mut(kind)) {
            *fared = fared.after(*outcome);
        }
    }
}
