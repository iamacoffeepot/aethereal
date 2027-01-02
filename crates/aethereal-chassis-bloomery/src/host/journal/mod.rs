//! The native host's vault: the journal kept in a `SQLite` database beside a directory of artifacts, its disk worked on
//! threads of its own (ADR-0063).

mod blobs;
mod reader;
mod tables;
#[cfg(test)]
mod tests;
mod writer;

use aethereal_actor::Service;
use aethereal_bloomery_journal::{
    Journal, JournalSettings, KindSchema, Seq, StagedArtifact, StagedEvent, Unkept, Vault, VaultAppending,
    VaultDescribing, VaultFetching, VaultFetchingMany, VaultFuture, VaultKeeping, VaultOpening, VaultPaging,
    VaultReadingStats, VaultStating, VaultStatingMany, VaultTracing,
};
use aethereal_chassis_headless::{BlockingPool, Oneshot};
use aethereal_data::{Digest, KindId};
use aethereal_substrate::{Boot, Bootstrapping, Serves, Unbuilt};
use reader::{ReadWork, Reader};
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use writer::{WriteWork, Writer};

/// The threads that read the journal at once, each through a connection of its own.
const READERS: NonZeroUsize = match NonZeroUsize::new(4) {
    Some(readers) => readers,
    None => NonZeroUsize::MIN,
};

/// The native host's vault (ADR-0063): the journal's directory, `journal.lock`, locked while the vault is open so a
/// second refuses the directory, `journal.sqlite`, the log, the artifacts' records and what each cites, and the kinds'
/// schemas in WAL mode synced in full, and `blobs/<2-hex>/<64-hex>`, each artifact's framed bytes named by their
/// digest.
///
/// Each thread owns what it works with. One writer thread holds the lock, the one connection that writes, and the
/// artifacts it writes, and opens, stages, and appends in the order asked, as `SQLite` writes one transaction at a
/// time anyway; an append writes its artifacts' files before the one transaction that records them with its entries,
/// so a crash leaves at most a file nothing records. Reader threads each hold a read-only connection of their own and
/// read the log, artifacts, and schemas beside it, as WAL lets them, never waiting on a write. The disk never blocks
/// the thread that polls the vault, which is woken once its work is done.
pub struct JournalDirectory {
    /// The reader threads. Declared before the writer, so as the vault drops they are joined and their connections
    /// closed first: the writer's connection, closing last, checkpoints the WAL into the database with no reader
    /// holding it, and only then lets the lock go, so a journal that reopens the directory finds it whole.
    readers: BlockingPool<ReadWork>,
    /// The writer thread.
    writer: BlockingPool<WriteWork>,
}

impl JournalDirectory {
    /// The vault keeping the journal in the directory `settings` names, opened, and the directory made, as the journal
    /// begins.
    #[must_use]
    pub fn new(settings: &JournalSettings) -> Self {
        let root = PathBuf::from(&settings.root);
        let sync = settings.sync;
        // Whether the writer has opened the journal. An atomic, as it crosses from the writer's thread to the readers'
        // and no mail connects them: the writer stores it `Release` once it holds the lock and has set up WAL and the
        // tables, and a reader loads it `Acquire` before it opens a connection, so a read asked before the journal is
        // open is refused rather than reading, or making, a database no lock guards.
        let opened = Arc::new(AtomicBool::new(false));
        let readers = {
            let (root, opened) = (root.clone(), Arc::clone(&opened));
            BlockingPool::with_state(
                "aethereal-bloomery-journal-reader",
                READERS,
                move || Reader::new(&root, Arc::clone(&opened)),
                Reader::run,
            )
        };
        let writer = BlockingPool::with_state(
            "aethereal-bloomery-journal-writer",
            NonZeroUsize::MIN,
            move || Writer::new(root.clone(), sync, Arc::clone(&opened)),
            Writer::run,
        );

        Self { readers, writer }
    }
}

/// What `asked` delivers, once it does: refused when its thread stopped without delivering.
fn answered<T: Send + 'static>(asked: Oneshot<Result<T, Unkept>>) -> VaultFuture<'static, Result<T, Unkept>> {
    VaultFuture::pending(async move { asked.await.unwrap_or(Err(Unkept)) })
}

impl Vault for JournalDirectory {
    fn open(&self) -> VaultOpening<'_> {
        let (done, asked) = Oneshot::pair();
        self.writer.submit(WriteWork::Open { done });
        answered(asked)
    }

    fn stage(&self, schema: KindSchema, payload: Vec<u8>, recorded_at_millis: u64) -> VaultKeeping<'_> {
        let (done, asked) = Oneshot::pair();
        self.writer.submit(WriteWork::Stage { schema, payload, recorded_at_millis, done });
        answered(asked)
    }

    fn append(
        &self,
        expect_head: Seq,
        recorded_at_millis: u64,
        events: Vec<StagedEvent>,
        artifacts: Vec<StagedArtifact>,
        schemas: Vec<KindSchema>,
    ) -> VaultAppending<'_> {
        let (done, asked) = Oneshot::pair();
        self.writer.submit(WriteWork::Append { expect_head, recorded_at_millis, events, artifacts, schemas, done });
        answered(asked)
    }

    fn read_entries(&self, since: Seq, limit: u32) -> VaultPaging<'_> {
        let (done, asked) = Oneshot::pair();
        self.readers.submit(ReadWork::Entries { since, limit, done });
        answered(asked)
    }

    fn read_artifact(&self, digest: Digest) -> VaultFetching<'_> {
        let (done, asked) = Oneshot::pair();
        self.readers.submit(ReadWork::Artifact { digest, done });
        answered(asked)
    }

    fn read_artifacts(&self, digests: Vec<Digest>) -> VaultFetchingMany<'_> {
        let (done, asked) = Oneshot::pair();
        self.readers.submit(ReadWork::Artifacts { digests, done });
        answered(asked)
    }

    fn stat_artifact(&self, digest: Digest) -> VaultStating<'_> {
        let (done, asked) = Oneshot::pair();
        self.readers.submit(ReadWork::Stat { digest, done });
        answered(asked)
    }

    fn stat_artifacts(&self, digests: Vec<Digest>) -> VaultStatingMany<'_> {
        let (done, asked) = Oneshot::pair();
        self.readers.submit(ReadWork::StatMany { digests, done });
        answered(asked)
    }

    fn read_artifact_citations(&self, digest: Digest) -> VaultTracing<'_> {
        let (done, asked) = Oneshot::pair();
        self.readers.submit(ReadWork::Citations { digest, done });
        answered(asked)
    }

    fn read_schema(&self, kind_id: KindId) -> VaultDescribing<'_> {
        let (done, asked) = Oneshot::pair();
        self.readers.submit(ReadWork::Schema { kind_id, done });
        answered(asked)
    }

    fn read_stats(&self) -> VaultReadingStats<'_> {
        let (done, asked) = Oneshot::pair();
        self.readers.submit(ReadWork::Stats { done });
        answered(asked)
    }
}

/// Cloneable bootstrap provision exposing the host's single durable [`Vault`] to sibling host roots (such as
/// `BloomeryEnvironments` for read-only tree seeding and snapshot-isolated `OverlayVault`s, ADR-0077 Phase C).
#[derive(Clone)]
pub struct ParentVault {
    vault: Arc<dyn Vault>,
}

impl ParentVault {
    /// Wraps the host's durable [`Vault`].
    #[must_use]
    pub fn new(vault: Arc<dyn Vault>) -> Self {
        Self { vault }
    }

    /// Cloned handle to the host's durable [`Vault`].
    #[must_use]
    pub fn vault(&self) -> Arc<dyn Vault> {
        Arc::clone(&self.vault)
    }
}

/// Native bootstrapper for [`Journal`] on any host serving [`Vault`] (ADR-0029, ADR-0063).
pub struct NativeJournal;

impl<H> Boot<H> for NativeJournal
where
    H: Serves<Service<dyn Vault>>,
{
    type Root = Journal;
    const SECTION: &'static str = "journal";
    type Settings = JournalSettings;
    type Needs = ();
    type Provides = (ParentVault,);

    async fn bootstrap(
        settings: JournalSettings,
        (): (),
        cx: &mut Bootstrapping<'_, H, Journal>,
    ) -> Result<(ParentVault,), Unbuilt> {
        Ok((bootstrap_journal(&settings, cx)?,))
    }
}

/// The journal's bootstrap on a native host, whichever it is: its vault the [`JournalDirectory`] its settings name,
/// served to the host for its runners, and the root begun (ADR-0029, ADR-0063). The headless host's bootstrap is this,
/// and the desktop's.
///
/// # Errors
///
/// [`Unbuilt::Refused`] when the root was refused as it began.
pub fn bootstrap_journal<H>(
    settings: &JournalSettings,
    cx: &mut Bootstrapping<'_, H, Journal>,
) -> Result<ParentVault, Unbuilt>
where
    H: Serves<Service<dyn Vault>>,
{
    let vault: Arc<dyn Vault> = Arc::new(JournalDirectory::new(settings));
    cx.serve(Service::<dyn Vault>::of(Arc::clone(&vault)));
    cx.begin(&(), settings.config())?;

    Ok(ParentVault::new(vault))
}
