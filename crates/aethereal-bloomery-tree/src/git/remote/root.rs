//! `GitRemote`: the root that fetches from and pushes to Git remotes, each fetch or push a run of its own (ADR-0068,
//! §5).

use super::fetch::{FetchRun, FetchRunConfig};
use super::push::{PushRun, PushRunConfig};
use super::target::check_ref;
use super::{FetchGit, FetchedGit, GitRemoteError, PushGit, PushedGit};
use crate::git::pack::PackLimits;
use aethereal_actor::{ActorRef, Beginning, Ended, ErasedActorRef, Fault, Held, NativeActor, Reply, Turn, actor};
use aethereal_bloomery_journal::Journal;
use aethereal_data::{Bound, Plain};
use aethereal_http::Http;
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use alloc::collections::BTreeMap;

/// What [`GitRemote`] is made from: the bounds a fetched pack is read within, and how often a fetch's append is
/// retried once the journal's head has moved past the one it was built against.
///
/// The pack's bounds are [`PackLimits`]'s, counted in `u64` so they cross mail: [`Self::limits`] reads them back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.git.remote_config")]
pub struct GitRemoteConfig {
    /// The most objects a fetched pack may hold.
    pub max_objects: u32,
    /// The most bytes one object of it may hold.
    pub max_object_bytes: u64,
    /// The most bytes its objects may hold together, inflated and resolved.
    pub max_total_bytes: u64,
    /// The most deltas a chain of it may hold.
    pub max_delta_depth: u32,
    /// How many times a fetch's append is asked again after the journal answers that its head moved.
    pub max_append_retries: u8,
}

impl GitRemoteConfig {
    /// The bounds a fetched pack is read within: one past what `usize` counts is bounded at its most.
    #[must_use]
    pub fn limits(&self) -> PackLimits {
        PackLimits {
            max_objects: self.max_objects,
            max_object_bytes: usize::try_from(self.max_object_bytes).unwrap_or(usize::MAX),
            max_total_bytes: usize::try_from(self.max_total_bytes).unwrap_or(usize::MAX),
            max_delta_depth: self.max_delta_depth,
        }
    }
}

/// [`PackLimits::default`]'s bounds, and three retries of an append.
impl Default for GitRemoteConfig {
    fn default() -> Self {
        let limits = PackLimits::default();
        Self {
            max_objects: limits.max_objects,
            max_object_bytes: u64::try_from(limits.max_object_bytes).unwrap_or(u64::MAX),
            max_total_bytes: u64::try_from(limits.max_total_bytes).unwrap_or(u64::MAX),
            max_delta_depth: limits.max_delta_depth,
            max_append_retries: 3,
        }
    }
}

/// Told by a [`FetchRun`] to its root: what the fetch it ran came to.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.git.fetch_finished")]
pub struct FetchFinished {
    /// The run's key.
    pub key: u64,
    /// What the fetch came to.
    pub outcome: FetchedGit,
}

/// Told by a [`PushRun`] to its root: what the push it ran came to.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.tree.git.push_finished")]
pub struct PushFinished {
    /// The run's key.
    pub key: u64,
    /// What the push came to.
    pub outcome: PushedGit,
}

/// A fetch or push in flight: the request it answers, and the run that serves it.
#[derive(Bound)]
pub(super) enum Running {
    /// A fetch.
    Fetch { held: Held<FetchedGit>, run: ActorRef<FetchRun> },
    /// A push.
    Push { held: Held<PushedGit>, run: ActorRef<PushRun> },
}

impl Running {
    /// Whether `actor` is the run serving it.
    fn is_run(&self, actor: ErasedActorRef) -> bool {
        match self {
            Self::Fetch { run, .. } => run.erase() == actor,
            Self::Push { run, .. } => run.erase() == actor,
        }
    }
}

/// The Git remote (ADR-0068, §5): a singleton root at its typed path, `path::<GitRemote>(())`, that fetches a remote's
/// ref into the journal ([`FetchGit`]) and pushes the journal's commits to a remote's ref ([`PushGit`]) over Git's
/// Smart HTTP, through the HTTP capability's client.
///
/// A request whose remote or ref is refused is answered so before anything is dialed. Every other is served by a run
/// of its own beneath the root, a [`FetchRun`] or a [`PushRun`], on a connection of its own, so many are served at
/// once; the run tells the root what it came to, and the root answers the request. A run that ends before it does
/// has its request answered [`GitRemoteError::RunEnded`].
#[derive(Bound)]
#[kind(name = "bloomery.tree.git.remote")]
pub struct GitRemote {
    config: GitRemoteConfig,
    /// Each fetch or push in flight, by its run's key.
    pub(super) running: BTreeMap<u64, Running>,
    next: u64,
}

#[actor(depends(Http, Journal), spawns(FetchRun, PushRun))]
impl GitRemote {
    fn begin(config: GitRemoteConfig, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self { config, running: BTreeMap::new(), next: 0 })
    }

    /// A fetch: refused when its remote, ref, or depth is, and otherwise served by a run of its own.
    #[request]
    fn fetch(&mut self, fetch: FetchGit, turn: &mut Turn<'_, Self>) -> Result<Reply<FetchedGit>, Fault> {
        if let Err(error) = check_fetch(&fetch) {
            return Ok(Reply::Now(FetchedGit::Err(error)));
        }

        let key = self.key();
        let Ok(run) = turn.spawn::<FetchRun>(&key, FetchRunConfig { key, fetch, config: self.config }) else {
            return Ok(Reply::Now(FetchedGit::Err(GitRemoteError::Unspawned)));
        };
        turn.watch(run);
        let (held, later) = turn.hold();
        self.running.insert(key, Running::Fetch { held, run });

        Ok(Reply::Later(later))
    }

    /// A push: refused when its remote, ref, or base is, and otherwise served by a run of its own.
    #[request]
    fn push(&mut self, push: PushGit, turn: &mut Turn<'_, Self>) -> Result<Reply<PushedGit>, Fault> {
        if let Err(error) = check_push(&push) {
            return Ok(Reply::Now(PushedGit::Err(error)));
        }

        let key = self.key();
        let Ok(run) = turn.spawn::<PushRun>(&key, PushRunConfig { key, push }) else {
            return Ok(Reply::Now(PushedGit::Err(GitRemoteError::Unspawned)));
        };
        turn.watch(run);
        let (held, later) = turn.hold();
        self.running.insert(key, Running::Push { held, run });

        Ok(Reply::Later(later))
    }

    /// A fetch run's outcome, answered to its request. Only the run itself is heard: any other actor that names its
    /// key would otherwise answer a fetch it did not serve.
    #[tell]
    fn fetch_finished(
        &mut self,
        FetchFinished { key, outcome }: FetchFinished,
        turn: &mut Turn<'_, Self, NativeActor<FetchRun>>,
    ) -> Result<(), Fault> {
        let sender = turn.sender();
        let is_own = self.running.get(&key).is_some_and(|running| running.is_run(sender));
        if !is_own {
            return Ok(());
        }

        if let Some(Running::Fetch { held, .. }) = self.running.remove(&key) {
            turn.answer(held, &outcome)?;
        }

        Ok(())
    }

    /// A push run's outcome, answered to its request, heard from the run itself alone.
    #[tell]
    fn push_finished(
        &mut self,
        PushFinished { key, outcome }: PushFinished,
        turn: &mut Turn<'_, Self, NativeActor<PushRun>>,
    ) -> Result<(), Fault> {
        let sender = turn.sender();
        let is_own = self.running.get(&key).is_some_and(|running| running.is_run(sender));
        if !is_own {
            return Ok(());
        }

        if let Some(Running::Push { held, .. }) = self.running.remove(&key) {
            turn.answer(held, &outcome)?;
        }

        Ok(())
    }

    /// A run ended: a request it had not answered is answered that it ended first.
    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(key) = self.running.iter().find_map(|(key, running)| running.is_run(ended.actor()).then_some(*key))
        else {
            return Ok(());
        };

        match self.running.remove(&key) {
            Some(Running::Fetch { held, .. }) => turn.answer(held, &FetchedGit::Err(GitRemoteError::RunEnded))?,
            Some(Running::Push { held, .. }) => turn.answer(held, &PushedGit::Err(GitRemoteError::RunEnded))?,
            None => {}
        }

        Ok(())
    }
}

impl GitRemote {
    /// The key of the next run.
    fn key(&mut self) -> u64 {
        let key = self.next;
        self.next += 1;

        key
    }
}

impl<H: Host> Bootstrap<H> for GitRemote {
    const SECTION: &'static str = "git_remote";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), GitRemoteConfig::default())?;
        Ok(())
    }
}

/// Refuses a fetch whose remote or ref is refused, or which deepens by no commit.
fn check_fetch(fetch: &FetchGit) -> Result<(), GitRemoteError> {
    fetch.remote.check()?;
    check_ref(&fetch.reference)?;

    if fetch.deepen == Some(0) {
        return Err(GitRemoteError::ZeroDepth);
    }

    Ok(())
}

/// Refuses a push whose remote or ref is refused, or whose base is given without its Git name or the other way round.
fn check_push(push: &PushGit) -> Result<(), GitRemoteError> {
    push.remote.check()?;
    check_ref(&push.remote_ref)?;

    if push.base.is_some() != push.git_base_oid.is_some() {
        return Err(GitRemoteError::BaseMismatch);
    }

    Ok(())
}
