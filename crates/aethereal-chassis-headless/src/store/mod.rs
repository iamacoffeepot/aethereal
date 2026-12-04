//! The native host's stockroom: the store kept in a directory, its disk worked on a thread of its own (ADR-0039).

mod disk;

use crate::Headless;
use crate::blocking::{BlockingPool, Errand};
use aethereal_actor::Service;
use aethereal_data::Digest;
use aethereal_data::Str;
use aethereal_store::{
    Copying, DropName, Keeping, LaunchCopy, Launching, RecordFile, Recounting, Stockroom, Store, StoreSettings,
    Uncopied, Unkept,
};
use aethereal_substrate::{Bootstrap, Bootstrapping, Unbuilt};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// The native host's stockroom (ADR-0039, ADR-0040): the store's directory, `entries/` holding each entry's bytes as
/// `<hash>` and its record as `<hash>.entry`, beside the `names` file, `running/`, which holds the launch copies, each
/// marked executable where the host marks files so, `code/`, which holds each launch's `Code`, `code/<n>`, the
/// directory the engine it runs reads its guest modules from (ADR-0054), and `drops/`, which holds each session's drop
/// box, `drops/<n>`, the
/// one directory of this machine its container is given (ADR-0057). A session's container runs as the user the hub
/// does, so it writes its box, and the hub reads what it put there. What it is asked is done on a thread of its own, in the order
/// asked, so the disk never blocks the thread that polls it, and woken once done. One thread is enough: the store asks
/// one thing at a time. Dropping it stops its thread once it has finished what it was doing.
pub struct StoreDirectory {
    /// The store's directory.
    root: PathBuf,
    errands: BlockingPool<Errand>,
    /// The number the next copy's file is written under, until it is renamed to its hash. An atomic, as the store's
    /// jobs ask from the runners' threads, whichever polls them; a copy from a run before that crashed is removed by the
    /// recount, so the numbers need not outlive the process.
    next_copy: AtomicU64,
}

impl StoreDirectory {
    /// The stockroom keeping the store in the directory `settings` names, made as it is first used.
    ///
    /// # Panics
    ///
    /// Panics when the host cannot make a thread.
    #[must_use]
    pub fn new(settings: &StoreSettings) -> Self {
        Self {
            root: PathBuf::from(&settings.root),
            errands: BlockingPool::errands("aethereal-store", NonZeroUsize::MIN),
            next_copy: AtomicU64::new(0),
        }
    }
}

impl Stockroom for StoreDirectory {
    fn copy(&self, path: Str, most_bytes: u64) -> Copying<'_> {
        let root = self.root.clone();
        let number = self.next_copy.fetch_add(1, Ordering::Relaxed);
        let copying = self.errands.ask(move || disk::copy(&root, Path::new(path.as_str()), most_bytes, number));

        Box::pin(async move { copying.await.unwrap_or(Err(Uncopied::Failed)) })
    }

    fn copy_dropped(&self, session: u32, file: DropName, most_bytes: u64) -> Copying<'_> {
        let root = self.root.clone();
        let number = self.next_copy.fetch_add(1, Ordering::Relaxed);
        let copying = self.errands.ask(move || {
            let Some(file) = file.as_plain() else {
                return Err(Uncopied::Missing);
            };
            disk::copy_dropped(&root, session, file, most_bytes, number)
        });

        Box::pin(async move { copying.await.unwrap_or(Err(Uncopied::Failed)) })
    }

    fn drop_box(&self, session: u32) -> Launching<'_> {
        let root = self.root.clone();
        let making = self.errands.ask(move || disk::drop_box(&root, session));

        Box::pin(async move { making.await.unwrap_or(Err(Unkept)) })
    }

    fn count(&self) -> Recounting<'_> {
        let root = self.root.clone();
        let counting = self.errands.ask(move || disk::count(&root));

        Box::pin(async move { counting.await.unwrap_or(Err(Unkept)) })
    }

    fn write(&self, records: Vec<RecordFile>, names: Vec<u8>) -> Keeping<'_> {
        let root = self.root.clone();
        let writing = self.errands.ask(move || disk::write(&root, &records, &names));

        Box::pin(async move { writing.await.unwrap_or(Err(Unkept)) })
    }

    fn prune(&self, hashes: Vec<Digest>) -> Keeping<'_> {
        let root = self.root.clone();
        let pruning = self.errands.ask(move || disk::prune(&root, &hashes));

        Box::pin(async move { pruning.await.unwrap_or(Err(Unkept)) })
    }

    fn launch(&self, hash: Digest, copy: LaunchCopy) -> Launching<'_> {
        let root = self.root.clone();
        let launching = self.errands.ask(move || disk::launch(&root, hash, copy.as_str()));

        Box::pin(async move { launching.await.unwrap_or(Err(Unkept)) })
    }

    fn open_code(&self, launch: u64) -> Launching<'_> {
        let root = self.root.clone();
        let opening = self.errands.ask(move || disk::open_code(&root, launch));

        Box::pin(async move { opening.await.unwrap_or(Err(Unkept)) })
    }

    fn place(&self, launch: u64, hashes: Vec<Digest>) -> Keeping<'_> {
        let root = self.root.clone();
        let placing = self.errands.ask(move || disk::place(&root, launch, &hashes));

        Box::pin(async move { placing.await.unwrap_or(Err(Unkept)) })
    }

    fn unlaunch(&self, copies: Vec<LaunchCopy>, codes: Vec<u64>) -> Keeping<'_> {
        let root = self.root.clone();
        let unlaunching = self.errands.ask(move || disk::unlaunch(&root, &copies, &codes));

        Box::pin(async move { unlaunching.await.unwrap_or(Err(Unkept)) })
    }
}

/// The store on the native host: its stockroom the directory its settings name, served to the host for its runners
/// (ADR-0039).
impl Bootstrap<Headless> for Store {
    const SECTION: &'static str = "store";
    type Settings = StoreSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: StoreSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Headless, Self>,
    ) -> Result<(), Unbuilt> {
        cx.serve(Service::<dyn Stockroom>::of(Arc::new(StoreDirectory::new(&settings))));
        cx.begin(&(), settings.config())?;

        Ok(())
    }
}
