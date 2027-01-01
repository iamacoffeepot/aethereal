//! [`HeadNames`]: the Git names a head's syncs gave its commits, folded from the journal (ADR-0068, §5).

use aethereal_bloomery_journal::Ref;
use aethereal_bloomery_stage::{GitSyncDirection, GitSynced, SyncedNames};
use aethereal_bloomery_tree::Commit;
use aethereal_bloomery_tree::git::remote::Naming;
use aethereal_bloomery_tree::git::{GitNames, GitOid, NamedCommit};
use aethereal_data::Plain;

/// What one sync named.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
enum Told {
    /// These.
    Names(Vec<NamedCommit>),
    /// Those the journal keeps as this, which is not read yet.
    Unread(Ref<GitNames>),
}

/// Which of the commits the remote held at the last sync are named.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
enum Reach {
    /// Every one, so a commit that is not named is not there.
    #[default]
    Whole,
    /// Those each sync ended at, as the journal kept no others: one behind them may be there though it is not named.
    Tips,
}

/// The Git names of a head's commits, in the order its syncs gave them: a commit pulled is named by the one it was read
/// from, and one pushed by the one it was written as.
///
/// A name holds whatever becomes of the remote, as a Git name is its commit's digest, so it is kept when the remote is
/// configured anew or removed. One commit may have two, as one sent again does, and its last is what the remote then
/// holds. One name may be of two commits, as one pushed was read back as another before names were kept, and the first
/// is the one pushed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.git_bridge.head_names")]
pub struct HeadNames {
    told: Vec<Told>,
    reach: Reach,
}

impl HeadNames {
    /// Each commit and its Git name, in the order they were told.
    pub fn iter(&self) -> impl Iterator<Item = NamedCommit> + '_ {
        let names = self.told.iter().map(|told| match told {
            Told::Names(names) => names.as_slice(),
            Told::Unread(_) => &[],
        });

        names.flatten().copied()
    }

    /// Each commit `oid` names.
    pub fn named(&self, oid: GitOid) -> impl Iterator<Item = Ref<Commit>> + '_ {
        self.iter().filter(move |named| named.oid == oid).map(|named| named.commit)
    }

    /// Whether a commit the remote held at the last sync may not be named.
    pub const fn may_miss(&self) -> bool {
        matches!(self.reach, Reach::Tips)
    }

    /// What a fetch names: every commit, when some it read before are not named yet.
    pub const fn naming(&self) -> Naming {
        match self.reach {
            Reach::Whole => Naming::New,
            Reach::Tips => Naming::Whole,
        }
    }

    /// Records a sync folded from the journal, `fetched` the commit the head that tracks the remote then pointed at.
    /// Answers the names it cites, to be read.
    ///
    /// One told before names were kept names only what it ended at, and a pull may name it wrong: one that found nothing
    /// new, or merged, told the head's own commit, which the remote never had. What it fetched is named instead. A push
    /// from such an event sent nothing and told a name known already, so that is passed over too.
    pub fn synced(&mut self, synced: &GitSynced, fetched: Option<Ref<Commit>>) -> Option<Ref<GitNames>> {
        let GitSynced { direction, remote_oid: oid, bloomery_commit: commit, .. } = *synced;
        let named = match (synced.names, direction) {
            (SyncedNames::Untold, GitSyncDirection::Pull) => fetched,
            (SyncedNames::Untold, GitSyncDirection::Push) => self.named(oid).next().is_none().then_some(commit),
            (SyncedNames::Known | SyncedNames::New(_), _) => Some(commit),
        };
        if let Some(commit) = named.filter(|commit| !self.named(oid).any(|known| known == *commit)) {
            self.told.push(Told::Names(vec![NamedCommit { commit, oid }]));
        }
        self.reached(synced);

        let SyncedNames::New(names) = synced.names else {
            return None;
        };
        self.told.push(Told::Unread(names));

        Some(names)
    }

    /// The journal read `names`, or did not: what it cites is then missed.
    pub fn read(&mut self, names: Ref<GitNames>, read: Option<GitNames>) {
        if read.is_none() {
            self.reach = Reach::Tips;
        }
        let commits = read.map(|GitNames { commits }| commits).unwrap_or_default();
        if let Some(told) = self.told.iter_mut().find(|told| **told == Told::Unread(names)) {
            *told = Told::Names(commits);
        }
    }

    /// What `synced` leaves named: a pull names all the remote holds, and a push adds what it sent.
    const fn reached(&mut self, synced: &GitSynced) {
        match (synced.names, synced.direction) {
            (SyncedNames::Untold, _) => self.reach = Reach::Tips,
            (_, GitSyncDirection::Pull) => self.reach = Reach::Whole,
            (_, GitSyncDirection::Push) => {}
        }
    }
}
