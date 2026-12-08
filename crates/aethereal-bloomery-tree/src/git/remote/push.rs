//! `PushRun`: one push, from the journal's commits to the remote's report (ADR-0068, §5).

use super::root::{GitRemote, PushFinished};
use super::run::{GitDialing, GitReading, GitRequesting, Halt};
use super::target::{check_reply, client_of, reply_of};
use super::{GitRemoteError, PushGit, PushedGit};
use crate::git::GitOid;
use crate::git::pack::export_pack_range;
use crate::git::wire::{
    ReceivePackRequest, RefStatus, RefUpdate, ReportStatus, Service, UnpackStatus, encode_receive_pack_request,
    parse_receive_pack_response, parse_ref_advertisement,
};
use crate::{BlobWrite, Commit, CommitWrite, MemoryStore, Tree, TreeWrite, commit_range};
use aethereal_actor::{ActorRef, Answered, Beginning, Fault, Turn, actor, path};
use aethereal_bloomery_journal::framing::BYTES_PER_WRITTEN;
use aethereal_bloomery_journal::{ArtifactRead, Blob, Journal, ReadArtifact, Ref};
use aethereal_data::{Bound, Budget, Digest, Kind, KindId, Plain, Str, from_bytes, text};
use aethereal_http::{Client, Connect, Connected, Fetched, Http};
use aethereal_tcp::Shut;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use core::mem;

/// The capability a remote advertises when it reports each ref's status after a push.
const REPORT_STATUS: &str = "report-status";

/// What a [`PushRun`] is made from: its key beneath the root, and the push.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.git.push_run_config")]
pub struct PushRunConfig {
    /// Its key, which it tells the root its outcome under.
    pub key: u64,
    /// The push.
    pub push: PushGit,
}

/// What a push has read of the journal: each artifact asked for once, and what has come of it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Plain)]
struct Read {
    /// The digest of each artifact asked for.
    asked: BTreeSet<Digest>,
    /// How many reads are unanswered.
    waiting: u32,
    commits: BTreeMap<Ref<Commit>, Commit>,
    trees: BTreeMap<Ref<Tree>, Tree>,
    blobs: BTreeMap<Ref<Blob>, Blob>,
}

/// The pack a push sends, and the name Git gives its tip.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
struct Exported {
    new_oid: GitOid,
    pack: Vec<u8>,
}

/// Where a push stands.
#[derive(Bound)]
enum Phase {
    /// The journal reads the commits of the tip's history, and the base's.
    History(Read),
    /// The journal reads the trees and blobs of the commits pushed.
    Contents(Read),
    /// `Http` dials the remote.
    Dialing(Exported),
    /// The client fetches the remote's advertisement.
    Advertising { client: ActorRef<Client>, exported: Exported },
    /// The client posts the pack, the remote's ref to move from `old_oid`, its report multiplexed when `side_band`.
    Receiving { client: ActorRef<Client>, old_oid: GitOid, new_oid: GitOid, side_band: bool },
    /// The root has been told the outcome: the run closes.
    Done,
}

/// One push beneath [`GitRemote`] (ADR-0068, §5): it reads the commits to push, their trees, and their blobs from the
/// journal, each once, writes them as one pack, reads the remote's advertisement and posts the pack on one
/// connection, and tells the root what the remote reported.
#[derive(Bound)]
#[kind(name = "bloomery.tree.git.push_run")]
pub struct PushRun {
    key: u64,
    push: PushGit,
    phase: Phase,
}

#[actor(key = u64, parent = GitRemote, depends(Http, Journal))]
impl PushRun {
    /// Asks the journal for the tip.
    fn begin(config: PushRunConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let PushRunConfig { key, push } = config;
        let mut read = Read::default();
        read.asked.insert(push.tip.digest());
        read.waiting = 1;
        turn.to(path::<Journal>(())).ask(&ReadArtifact { digest: push.tip.digest() }, &GitReading::Commit(push.tip))?;

        Ok(Self { key, push, phase: Phase::History(read) })
    }

    /// The journal answered a read: what it cites is read in turn, and once every read is answered, the trees of
    /// the commits pushed are read, or the pack written and the remote dialed.
    #[answer]
    fn read(
        &mut self,
        (answered, reading): (Answered<ArtifactRead>, GitReading),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let stepped = match mem::replace(&mut self.phase, Phase::Done) {
            Phase::History(read) => self.history(read, reading, answered, turn),
            Phase::Contents(read) => self.contents(read, reading, answered, turn),
            phase => Ok(phase),
        };

        self.step(stepped, turn)
    }

    /// `Http` answered the connect: the advertisement is asked on the client.
    #[answer]
    fn connected(
        &mut self,
        (answered, GitDialing): (Answered<Connected>, GitDialing),
        turn: &mut Turn<'_, Self>,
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
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match mem::replace(&mut self.phase, Phase::Done) {
            Phase::Advertising { client, exported } => {
                let received = self.receive(client, exported, answered, turn);
                if !matches!(received, Ok(Phase::Receiving { .. })) {
                    turn.to(client).send(&Shut)?;
                }
                self.step(received, turn)
            }
            Phase::Receiving { client, old_oid, new_oid, side_band } => {
                turn.to(client).send(&Shut)?;
                let reported = self.report(side_band, answered, turn);
                let outcome = match reported {
                    Ok(()) => PushedGit::Ok { old_oid, new_oid },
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
    /// A commit of the history read: its parents are read in turn, and once every commit is, the trees of those the
    /// push sends.
    fn history(
        &self,
        mut read: Read,
        reading: GitReading,
        answered: Answered<ArtifactRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Phase, Halt> {
        read.waiting -= 1;
        if let GitReading::Commit(reference) = reading {
            let commit: Commit = artifact(reference.digest(), answered, turn)?;
            for parent in &commit.parents {
                ask(&mut read, parent.digest(), GitReading::Commit(*parent), turn)?;
            }
            read.commits.insert(reference, commit);
        }

        if read.waiting > 0 {
            return Ok(Phase::History(read));
        }
        self.read_contents(read, turn)
    }

    /// Asks for the tree of each commit the push sends: those of the tip's history that the base's does not hold.
    fn read_contents(&self, mut read: Read, turn: &mut Turn<'_, Self>) -> Result<Phase, Halt> {
        let mut store = MemoryStore::new();
        for commit in read.commits.values() {
            store.write_commit(commit).map_err(|error| GitRemoteError::Convert { detail: text!("{error}") })?;
        }
        let range = commit_range(&store, self.push.base, self.push.tip)
            .map_err(|error| GitRemoteError::Convert { detail: text!("{error}") })?;
        let trees: Vec<Ref<Tree>> =
            range.iter().filter_map(|commit| read.commits.get(commit)).map(|commit| commit.tree).collect();
        for tree in trees {
            ask(&mut read, tree.digest(), GitReading::Tree(tree), turn)?;
        }

        if read.waiting > 0 {
            return Ok(Phase::Contents(read));
        }
        self.export(&read, turn)
    }

    /// A tree or blob read: what a tree holds is read in turn, and once everything is, the pack is written.
    fn contents(
        &self,
        mut read: Read,
        reading: GitReading,
        answered: Answered<ArtifactRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Phase, Halt> {
        read.waiting -= 1;
        match reading {
            GitReading::Tree(reference) => {
                let tree: Tree = artifact(reference.digest(), answered, turn)?;
                for node in tree.entries.values() {
                    if let Some(subtree) = node.directory() {
                        ask(&mut read, subtree.digest(), GitReading::Tree(subtree), turn)?;
                    }
                    if let Some(blob) = node.blob() {
                        ask(&mut read, blob.digest(), GitReading::Blob(blob), turn)?;
                    }
                }
                read.trees.insert(reference, tree);
            }
            GitReading::Blob(reference) => {
                let blob: Blob = artifact(reference.digest(), answered, turn)?;
                read.blobs.insert(reference, blob);
            }
            GitReading::Commit(_) => {}
        }

        if read.waiting > 0 {
            return Ok(Phase::Contents(read));
        }
        self.export(&read, turn)
    }

    /// Writes the pack of the commits pushed from what was read, and dials the remote.
    fn export(&self, read: &Read, turn: &mut Turn<'_, Self>) -> Result<Phase, Halt> {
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
        let PushGit { base, tip, git_base_oid, recorded_at_millis, .. } = self.push;
        let exported = export_pack_range(base, tip, git_base_oid, recorded_at_millis, &store)
            .map_err(|error| GitRemoteError::convert(&error))?;
        turn.to(path::<Http>(())).ask(&Connect { peer: self.push.remote.peer.clone() }, &GitDialing)?;

        Ok(Phase::Dialing(Exported { new_oid: exported.tip_oid, pack: exported.pack }))
    }

    /// Asks `client` for the remote's advertisement of `git-receive-pack`.
    fn advertise(
        &self,
        client: ActorRef<Client>,
        exported: Exported,
        turn: &mut Turn<'_, Self>,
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
        turn: &mut Turn<'_, Self>,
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
        let Exported { new_oid, pack } = exported;
        let expected = self.push.git_base_oid.unwrap_or(GitOid::ZERO);

        // Unless forced, the push moves the ref only from the base it was built on, as a fast-forward does.
        if !self.push.force && old_oid != expected {
            return Err(Halt::Failed(GitRemoteError::NonFastForward {
                remote_ref: self.push.remote_ref.clone(),
                expected,
                actual: old_oid,
            }));
        }

        if old_oid == new_oid {
            self.finish(PushedGit::Ok { old_oid, new_oid }, turn)?;
            return Ok(Phase::Done);
        }

        let side_band = advertised.side_band_64k();
        let update = RefUpdate { old_oid, new_oid, ref_name: self.push.remote_ref.clone() };
        let request =
            ReceivePackRequest { updates: Vec::from([update]), pack, side_band_64k: side_band, atomic: false };
        let body = encode_receive_pack_request(&request).map_err(|error| GitRemoteError::wire(&error))?;
        let body = turn.put(body).map_err(|_| GitRemoteError::NoRoom)?;
        turn.to(client).ask(&self.push.remote.service(Service::ReceivePack, body), &GitRequesting)?;

        Ok(Phase::Receiving { client, old_oid, new_oid, side_band })
    }

    /// Reads the remote's report `answered` holds: the push is done when the pack was unpacked and the ref moved.
    fn report(&self, side_band: bool, answered: Answered<Fetched>, turn: &mut Turn<'_, Self>) -> Result<(), Halt> {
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
    fn step(&mut self, stepped: Result<Phase, Halt>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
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
    fn finish(&mut self, outcome: PushedGit, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.phase = Phase::Done;
        turn.to(turn.parent()).send(&PushFinished { key: self.key, outcome })?;
        turn.close();

        Ok(())
    }
}

/// Asks the journal for the artifact `digest` names, as `reading` says, unless it has been asked for.
fn ask(read: &mut Read, digest: Digest, reading: GitReading, turn: &mut Turn<'_, PushRun>) -> Result<(), Halt> {
    if read.asked.insert(digest) {
        turn.to(path::<Journal>(())).ask(&ReadArtifact { digest }, &reading)?;
        read.waiting += 1;
    }

    Ok(())
}

/// The artifact of kind `K` the read of `digest` answered: refused when the journal keeps none, keeps it as another
/// kind, or in bytes that do not read as one.
fn artifact<K: Kind + Plain>(
    digest: Digest,
    answered: Answered<ArtifactRead>,
    turn: &Turn<'_, PushRun>,
) -> Result<K, GitRemoteError> {
    let unreadable = GitRemoteError::ArtifactUnreadable { digest };
    let (kind_key, kind_id, payload) = match answered {
        Answered::Yes(ArtifactRead::Found { kind_key, kind_id, payload }) => (kind_key, kind_id, payload),
        Answered::Yes(ArtifactRead::Missing) => return Err(GitRemoteError::ArtifactMissing { digest }),
        Answered::Yes(ArtifactRead::Corrupt | ArtifactRead::Failed) => return Err(unreadable),
        Answered::No(_) => return Err(GitRemoteError::JournalUnanswered),
    };

    let is_key = kind_key == K::KEY;
    let is_layout = kind_id == KindId::of::<K>();
    if !(is_key && is_layout) {
        return Err(unreadable);
    }

    let bytes = turn.read(&payload);
    from_bytes::<K>(bytes, &mut Budget::new(bytes.len().saturating_mul(BYTES_PER_WRITTEN))).map_err(|_| unreadable)
}
