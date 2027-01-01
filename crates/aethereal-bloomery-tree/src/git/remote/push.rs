//! `PushRun`: one push, from the journal's commits to the remote's report, running on a blocking actor off the step
//! barrier with batched journal reads (ADR-0068, §5, ADR-0072).

use super::root::{GitRemote, PushFinished};
use super::run::{GitDialing, GitReading, GitReadingBatch, GitRequesting, Halt};
use super::target::{check_reply, client_of, reply_of};
use super::{GitRemoteError, PushGit, PushedGit};
use crate::git::pack::{GitExportOptions, GitLinkPolicy, export_pack_range_with_options};
use crate::git::wire::{
    ReceivePackRequest, RefStatus, RefUpdate, ReportStatus, Service, UnpackStatus, encode_receive_pack_request,
    parse_receive_pack_response, parse_ref_advertisement,
};
use crate::git::{GitNames, GitOid, NamedCommit};
use crate::{BlobWrite, Commit, CommitWrite, LinkTarget, MemoryStore, Node, Tree, TreeWrite, commits_past};
use aethereal_actor::{ActorRef, Answered, Beginning, BlockingTurn, Bytes, Fault, actor, path};
use aethereal_bloomery_journal::{ArtifactRead, ArtifactsRead, BYTES_PER_WRITTEN, Blob, Journal, ReadArtifacts, Ref};
use aethereal_data::{Bound, Budget, Digest, Kind, KindId, Plain, Str, from_bytes, text, to_bytes};
use aethereal_http::{Client, Connect, Connected, Fetched, Http};
use aethereal_tcp::Shut;
use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::vec::Vec;
use core::mem;

/// The capability a remote advertises when it reports each ref's status after a push.
const REPORT_STATUS: &str = "report-status";
/// Maximum number of artifact digests requested in one batched `Journal::ReadArtifacts` ask.
const MOST_ARTIFACT_BATCH: usize = 64;
/// Maximum number of batched `Journal::ReadArtifacts` asks kept in flight at once, staying safely within
/// `MOST_BLOCKING_INBOX` (ADR-0072).
const MOST_CONCURRENT_BATCHES: u32 = 4;

/// What a [`PushRun`] is made from: its key beneath the root, and the push.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.git.push_run_config")]
pub struct PushRunConfig {
    /// Its key, which it tells the root its outcome under.
    pub key: u64,
    /// The push.
    pub push: PushGit,
}

/// What a push has read of the journal: each artifact asked for once in bounded batches, and what has come of it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Bound)]
struct Read {
    /// The digest of each artifact queued or asked for.
    asked: BTreeSet<Digest>,
    /// Artifacts queued for the next `ReadArtifacts` batch.
    pending: VecDeque<GitReading>,
    /// Number of batched `ReadArtifacts` asks currently unanswered.
    batches_in_flight: u32,
    commits: BTreeMap<Ref<Commit>, Commit>,
    trees: BTreeMap<Ref<Tree>, Tree>,
    blobs: BTreeMap<Ref<Blob>, Blob>,
}

impl Read {
    /// Whether any batched read is still queued or in flight.
    fn is_busy(&self) -> bool {
        let in_flight = self.batches_in_flight > 0;
        let queued = !self.pending.is_empty();

        in_flight || queued
    }
}

/// The pack a push sends, and the names Git gives its tip and each commit in it.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
struct Exported {
    new_oid: GitOid,
    pack: Vec<u8>,
    names: Bytes,
}

/// Where a push stands.
#[derive(Bound)]
enum Phase {
    /// The journal reads the commits of the tip's history, as far as those the remote holds.
    History(Read),
    /// The journal reads the trees and blobs of the commits pushed.
    Contents(Read),
    /// `Http` dials the remote.
    Dialing(Exported),
    /// The client fetches the remote's advertisement.
    Advertising { client: ActorRef<Client>, exported: Exported },
    /// The client posts the pack, the remote's ref to move from `old_oid`, its report multiplexed when `side_band`.
    Receiving { client: ActorRef<Client>, old_oid: GitOid, new_oid: GitOid, names: Bytes, side_band: bool },
    /// The root has been told the outcome: the run closes.
    Done,
}

/// One push beneath [`GitRemote`] (ADR-0068, §5, ADR-0072): a blocking child that reads the commits to push, their
/// trees, and their blobs from the journal in bounded batches, encodes them as one pack off the step barrier, reads
/// the remote's advertisement and posts the pack on one connection, and tells the root what the remote reported.
#[derive(Bound)]
#[kind(name = "bloomery.tree.git.push_run")]
pub struct PushRun {
    key: u64,
    push: PushGit,
    phase: Phase,
}

#[actor(blocking, key = u64, parent = GitRemote, depends(Http, Journal))]
impl PushRun {
    /// Asks the journal for the tip.
    fn begin(config: PushRunConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let PushRunConfig { key, push } = config;
        let tip = GitReading::Commit(push.tip);
        let mut read = Read::default();
        read.asked.insert(tip.digest());
        read.batches_in_flight = 1;
        turn.to(path::<Journal>(()))
            .ask(&ReadArtifacts { digests: Vec::from([tip.digest()]) }, &GitReadingBatch { items: Vec::from([tip]) })?;

        Ok(Self { key, push, phase: Phase::History(read) })
    }

    /// The journal answered a batched read: what it cites is queued in turn, and once every read is answered, the
    /// trees of the commits pushed are read, or the pack written and the remote dialed.
    #[answer]
    fn read(
        &mut self,
        (answered, batch): (Answered<ArtifactsRead>, GitReadingBatch),
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        let stepped = match mem::replace(&mut self.phase, Phase::Done) {
            Phase::History(read) => self.history(read, batch, answered, turn),
            Phase::Contents(read) => self.contents(read, batch, answered, turn),
            phase => Ok(phase),
        };

        self.step(stepped, turn)
    }

    /// `Http` answered the connect: the advertisement is asked on the client.
    #[answer]
    fn connected(
        &mut self,
        (answered, GitDialing): (Answered<Connected>, GitDialing),
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        let Phase::Dialing(exported) = mem::replace(&mut self.phase, Phase::Done) else {
            return Ok(());
        };

        let stepped = client_of(answered).map_err(Halt::from).and_then(|client| {
            let advertised = self.advertise(client, exported, turn);
            if advertised.is_err() {
                turn.to(client).send(&Shut)?;
            }
            advertised
        });
        self.step(stepped, turn)
    }

    /// The client answered a request: the advertisement, against which the pack is posted, or the remote's report.
    #[answer]
    fn fetched(
        &mut self,
        (answered, GitRequesting): (Answered<Fetched>, GitRequesting),
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        match mem::replace(&mut self.phase, Phase::Done) {
            Phase::Advertising { client, exported } => {
                let received = self.receive(client, exported, answered, turn);
                if !matches!(received, Ok(Phase::Receiving { .. })) {
                    turn.to(client).send(&Shut)?;
                }
                self.step(received, turn)
            }
            Phase::Receiving { client, old_oid, new_oid, names, side_band } => {
                turn.to(client).send(&Shut)?;
                let reported = self.report(side_band, answered, turn);
                let outcome = match reported {
                    Ok(()) => PushedGit::Ok { old_oid, new_oid, names },
                    Err(Halt::Failed(error)) => PushedGit::Err(error),
                    Err(Halt::Fault(fault)) => return Err(fault),
                };
                self.finish(outcome, turn)
            }
            phase => {
                self.phase = phase;
                Ok(())
            }
        }
    }
}

impl PushRun {
    /// The commits the remote holds, which the push stops at.
    fn held(&self) -> BTreeSet<Ref<Commit>> {
        self.push.names.iter().map(|named| named.commit).chain(self.push.base).collect()
    }

    /// Commits of the history read: their parents the remote does not hold are queued in turn, and once every commit is
    /// read, the trees of those the push sends.
    fn history(
        &self,
        mut read: Read,
        batch: GitReadingBatch,
        answered: Answered<ArtifactsRead>,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<Phase, Halt> {
        read.batches_in_flight = read.batches_in_flight.saturating_sub(1);
        let held = self.held();
        let pairs = unpack_batch(batch.items, answered)?;
        for (reading, item) in pairs {
            if let GitReading::Commit(reference) = reading {
                let commit: Commit = artifact_item(reference.digest(), item, turn)?;
                for parent in commit.parents.iter().filter(|parent| !held.contains(parent)) {
                    enqueue(&mut read, GitReading::Commit(*parent));
                }
                read.commits.insert(reference, commit);
            }
        }
        pump_reads(&mut read, turn)?;

        if read.is_busy() {
            return Ok(Phase::History(read));
        }
        self.read_contents(read, turn)
    }

    /// Asks for the tree of each commit the push sends.
    fn read_contents(&self, mut read: Read, turn: &mut BlockingTurn<'_, Self>) -> Result<Phase, Halt> {
        let mut store = MemoryStore::new();
        for commit in read.commits.values() {
            store.write_commit(commit).map_err(|error| GitRemoteError::Convert { detail: text!("{error}") })?;
        }
        let range = commits_past(&store, self.held(), &[self.push.tip])
            .map_err(|error| GitRemoteError::Convert { detail: text!("{error}") })?;
        let trees: Vec<Ref<Tree>> =
            range.iter().filter_map(|commit| read.commits.get(commit)).map(|commit| commit.tree).collect();
        for tree in trees {
            enqueue(&mut read, GitReading::Tree(tree));
        }
        pump_reads(&mut read, turn)?;

        if read.is_busy() {
            return Ok(Phase::Contents(read));
        }
        self.export(&read, turn)
    }

    /// Trees and blobs read: what each tree holds is queued in turn, and once everything is read, the pack is written.
    fn contents(
        &self,
        mut read: Read,
        batch: GitReadingBatch,
        answered: Answered<ArtifactsRead>,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<Phase, Halt> {
        read.batches_in_flight = read.batches_in_flight.saturating_sub(1);
        let pairs = unpack_batch(batch.items, answered)?;
        for (reading, item) in pairs {
            match reading {
                GitReading::Tree(reference) => {
                    let tree: Tree = artifact_item(reference.digest(), item, turn)?;
                    for node in tree.entries.values() {
                        if let Some(subtree) = node.directory() {
                            enqueue(&mut read, GitReading::Tree(subtree));
                        }
                        if let Some(blob) = node.blob() {
                            enqueue(&mut read, GitReading::Blob(blob));
                        }
                        if self.push.link_policy == GitLinkPolicy::Materialize {
                            if let Node::Link(link) = node {
                                match link.target {
                                    LinkTarget::Tree(subtree) => enqueue(&mut read, GitReading::Tree(subtree)),
                                    LinkTarget::Blob(blob) => enqueue(&mut read, GitReading::Blob(blob)),
                                }
                            }
                        }
                    }
                    read.trees.insert(reference, tree);
                }
                GitReading::Blob(reference) => {
                    let blob: Blob = artifact_item(reference.digest(), item, turn)?;
                    read.blobs.insert(reference, blob);
                }
                GitReading::Commit(_) => {}
            }
        }
        pump_reads(&mut read, turn)?;

        if read.is_busy() {
            return Ok(Phase::Contents(read));
        }
        self.export(&read, turn)
    }

    /// Writes the pack of the commits pushed from what was read, and dials the remote.
    fn export(&self, read: &Read, turn: &mut BlockingTurn<'_, Self>) -> Result<Phase, Halt> {
        let convert = |error: crate::MemoryError| GitRemoteError::Convert { detail: text!("{error}") };
        let mut store = MemoryStore::new();
        for commit in read.commits.values() {
            store.write_commit(commit).map_err(convert)?;
        }
        for tree in read.trees.values() {
            store.write_tree(tree).map_err(convert)?;
        }
        for blob in read.blobs.values() {
            store.write_blob(blob).map_err(convert)?;
        }
        let PushGit { base, tip, git_base_oid, recorded_at_millis, link_policy, .. } = self.push;
        let (identity_override, names) = (self.push.identity_override.clone(), self.push.names.clone());
        let options = GitExportOptions { link_policy, identity_override, names };
        let exported = export_pack_range_with_options(base, tip, git_base_oid, recorded_at_millis, &store, &options)
            .map_err(|error| GitRemoteError::convert(&error))?;
        let commits = exported.commits.into_iter().map(|(commit, oid)| NamedCommit { commit, oid }).collect();
        let names = turn.put(to_bytes(&GitNames { commits })?).map_err(|_| GitRemoteError::NoRoom)?;
        turn.to(path::<Http>(())).ask(&Connect { peer: self.push.remote.peer.clone() }, &GitDialing)?;

        Ok(Phase::Dialing(Exported { new_oid: exported.tip_oid, pack: exported.pack, names }))
    }

    /// Asks `client` for the remote's advertisement of `git-receive-pack`.
    fn advertise(
        &self,
        client: ActorRef<Client>,
        exported: Exported,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<Phase, Halt> {
        let body = turn.put(Vec::new()).map_err(|_| GitRemoteError::NoRoom)?;
        turn.to(client).ask(&self.push.remote.advertisement(Service::ReceivePack, body), &GitRequesting)?;

        Ok(Phase::Advertising { client, exported })
    }

    /// Reads the advertisement `answered` holds, refuses a push that is not forced past a ref that moved, and posts
    /// the pack: or ends the push when the ref already names its tip, sending nothing.
    fn receive(
        &mut self,
        client: ActorRef<Client>,
        exported: Exported,
        answered: Answered<Fetched>,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<Phase, Halt> {
        let reply = reply_of(answered)?;
        check_reply(&reply, Service::ReceivePack.advertisement_content_type())?;
        let advertisement = parse_ref_advertisement(turn.read(&reply.body), Service::ReceivePack)
            .map_err(|error| GitRemoteError::wire(&error))?;
        let advertised = &advertisement.capabilities;

        if !advertised.has(REPORT_STATUS) {
            return Err(Halt::Failed(GitRemoteError::Unsupported { capability: Str::from_static(REPORT_STATUS) }));
        }

        let old_oid = advertisement.find(&self.push.remote_ref).unwrap_or(GitOid::ZERO);
        let Exported { new_oid, pack, names } = exported;
        let expected = self.push.git_base_oid.unwrap_or(GitOid::ZERO);

        // Unless forced, the push moves the ref only from the base it was built on, as a fast-forward does.
        let non_fast_forward = !self.push.force && old_oid != expected;
        if non_fast_forward {
            return Err(Halt::Failed(GitRemoteError::NonFastForward {
                remote_ref: self.push.remote_ref.clone(),
                expected,
                actual: old_oid,
            }));
        }

        if old_oid == new_oid {
            self.finish(PushedGit::Ok { old_oid, new_oid, names }, turn)?;
            return Ok(Phase::Done);
        }

        let side_band = advertised.side_band_64k();
        let update = RefUpdate { old_oid, new_oid, ref_name: self.push.remote_ref.clone() };
        let request =
            ReceivePackRequest { updates: Vec::from([update]), pack, side_band_64k: side_band, atomic: false };
        let body = encode_receive_pack_request(&request).map_err(|error| GitRemoteError::wire(&error))?;
        let body = turn.put(body).map_err(|_| GitRemoteError::NoRoom)?;
        turn.to(client).ask(&self.push.remote.service(Service::ReceivePack, body), &GitRequesting)?;

        Ok(Phase::Receiving { client, old_oid, new_oid, names, side_band })
    }

    /// Reads the remote's report `answered` holds: the push is done when the pack was unpacked and the ref moved.
    fn report(
        &self,
        side_band: bool,
        answered: Answered<Fetched>,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Halt> {
        let reply = reply_of(answered)?;
        check_reply(&reply, Service::ReceivePack.result_content_type())?;
        let ReportStatus { unpack, refs, .. } = parse_receive_pack_response(turn.read(&reply.body), side_band)
            .map_err(|error| GitRemoteError::wire(&error))?;

        if let UnpackStatus::Failed(reason) = unpack {
            return Err(Halt::Failed(GitRemoteError::UnpackFailed { reason }));
        }

        let remote_ref = self.push.remote_ref.clone();
        match refs.into_iter().find(|status| status.ref_name() == remote_ref.as_str()) {
            Some(RefStatus::Accepted { .. }) => Ok(()),
            Some(RefStatus::Rejected { reason, .. }) => {
                Err(Halt::Failed(GitRemoteError::Rejected { remote_ref, reason }))
            }
            None => Err(Halt::Failed(GitRemoteError::Unreported { remote_ref })),
        }
    }

    /// Goes on to the phase a step came to, or tells the root why the push failed.
    fn step(&mut self, stepped: Result<Phase, Halt>, turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
        match stepped {
            Ok(Phase::Done) => Ok(()),
            Ok(phase) => {
                self.phase = phase;
                Ok(())
            }
            Err(Halt::Failed(error)) => self.finish(PushedGit::Err(error), turn),
            Err(Halt::Fault(fault)) => Err(fault),
        }
    }

    /// Tells the root what the push came to, and closes.
    fn finish(&mut self, outcome: PushedGit, turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
        self.phase = Phase::Done;
        turn.to(turn.parent()).send(&PushFinished { key: self.key, outcome })?;
        turn.close();

        Ok(())
    }
}

/// Queues `reading` for the next batched read unless its digest has already been queued or asked.
fn enqueue(read: &mut Read, reading: GitReading) {
    if read.asked.insert(reading.digest()) {
        read.pending.push_back(reading);
    }
}

/// Sends up to [`MOST_CONCURRENT_BATCHES`] batched `Journal::ReadArtifacts` asks from `read.pending`.
fn pump_reads(read: &mut Read, turn: &mut BlockingTurn<'_, PushRun>) -> Result<(), Halt> {
    while read.batches_in_flight < MOST_CONCURRENT_BATCHES {
        if read.pending.is_empty() {
            break;
        }
        let count = read.pending.len().min(MOST_ARTIFACT_BATCH);
        let items: Vec<GitReading> = read.pending.drain(..count).collect();
        let digests: Vec<Digest> = items.iter().map(GitReading::digest).collect();
        turn.to(path::<Journal>(())).ask(&ReadArtifacts { digests }, &GitReadingBatch { items })?;
        read.batches_in_flight = read.batches_in_flight.saturating_add(1);
    }

    Ok(())
}

/// Pairs each requested [`GitReading`] with its corresponding [`ArtifactRead`] from a batched journal answer.
fn unpack_batch(
    requested: Vec<GitReading>,
    answered: Answered<ArtifactsRead>,
) -> Result<Vec<(GitReading, ArtifactRead)>, GitRemoteError> {
    let first_digest = requested.first().map_or_else(|| Digest::of(&[]), GitReading::digest);
    let answers = match answered {
        Answered::Yes(ArtifactsRead::Read { items }) => items,
        Answered::Yes(ArtifactsRead::Failed) => {
            return Err(GitRemoteError::ArtifactUnreadable { digest: first_digest });
        }
        Answered::No(_) => return Err(GitRemoteError::JournalUnanswered),
    };
    if answers.len() != requested.len() {
        return Err(GitRemoteError::ArtifactUnreadable { digest: first_digest });
    }

    Ok(requested.into_iter().zip(answers).collect())
}

/// The artifact of kind `K` read for `digest`: refused when the journal keeps none, keeps it as another kind, or in
/// bytes that do not read as one.
fn artifact_item<K: Kind + Plain>(
    digest: Digest,
    item: ArtifactRead,
    turn: &BlockingTurn<'_, PushRun>,
) -> Result<K, GitRemoteError> {
    let unreadable = GitRemoteError::ArtifactUnreadable { digest };
    let (kind_key, kind_id, payload) = match item {
        ArtifactRead::Found { kind_key, kind_id, payload } => (kind_key, kind_id, payload),
        ArtifactRead::Missing => return Err(GitRemoteError::ArtifactMissing { digest }),
        ArtifactRead::Corrupt | ArtifactRead::Failed => return Err(unreadable),
    };

    let is_key = kind_key == K::KEY;
    let is_layout = kind_id == KindId::of::<K>();
    if !(is_key && is_layout) {
        return Err(unreadable);
    }

    let bytes = turn.read(&payload);
    from_bytes::<K>(bytes, &mut Budget::new(bytes.len().saturating_mul(BYTES_PER_WRITTEN))).map_err(|_| unreadable)
}
