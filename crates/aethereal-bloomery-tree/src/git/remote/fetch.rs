//! `FetchRun`: one fetch, from the remote's advertisement to the journal's append, running on a blocking actor off
//! the step barrier (ADR-0068, §5, ADR-0072).

use super::root::{FetchFinished, GitRemote, GitRemoteConfig};
use super::run::{GitAppending, GitDialing, GitHeading, GitRequesting, GitStaging, Halt};
use super::target::{check_reply, client_of, reply_of};
use super::{FetchGit, FetchedGit, GitRemoteError, Naming};
use crate::git::pack::{decode_pack, import_pack_history};
use crate::git::wire::{
    RefAdvertisement, Service, UploadCapabilities, UploadPackRequest, encode_upload_pack_request,
    parse_ref_advertisement, parse_upload_pack_response,
};
use crate::git::{GitNames, GitOid, NamedCommit};
use crate::landing::{LandedBlob, Landing, land};
use crate::{Commit, MemoryStore};
use aethereal_actor::{ActorRef, Answered, Beginning, BlockingTurn, Fault, actor, path};
use aethereal_bloomery_journal::{
    Append, Appended, BYTES_PER_WRITTEN, Blob, GetHead, HeadIs, Journal, Ref, Seq, Stage, StagePayload, Staged,
};
use aethereal_data::{Bound, Budget, Plain, Str, from_bytes, text, to_bytes};
use aethereal_http::{Client, Connect, Connected, Fetched, Http};
use aethereal_tcp::Shut;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec::Vec;
use core::mem;

/// The capability a remote advertises when it sends no progress on request.
const NO_PROGRESS: &str = "no-progress";
/// The capability a remote advertises when it serves shallow fetches.
const SHALLOW: &str = "shallow";
/// The ref a remote's `HEAD` is advertised as, and named by.
const HEAD: &str = "HEAD";
/// Maximum number of `Journal::Stage` asks kept in flight at once, staying safely within `MOST_BLOCKING_INBOX`
/// (ADR-0072) and bounding in-flight blob memory on large fetches.
const MOST_CONCURRENT_STAGES: u32 = 64;

/// What a [`FetchRun`] is made from: its key beneath the root, the fetch, and the root's bounds.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.tree.git.fetch_run_config")]
pub struct FetchRunConfig {
    /// Its key, which it tells the root its outcome under.
    pub key: u64,
    /// The fetch.
    pub fetch: FetchGit,
    /// The root's bounds.
    pub config: GitRemoteConfig,
}

/// What a fetch has made of its commit, to answer once the journal has appended it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
struct Imported {
    git_oid: GitOid,
    commit: Ref<Commit>,
    names: Option<Ref<GitNames>>,
    /// The batch's plain bytes, put again for each append asked.
    batch: Vec<u8>,
}

/// One imported blob queued for staging in the journal.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
struct PendingBlob {
    reference: Ref<Blob>,
    bytes: Vec<u8>,
}

/// Where a fetch stands.
#[derive(Bound)]
enum Phase {
    /// `Http` dials the remote.
    Dialing,
    /// The client fetches the remote's advertisement.
    Advertising { client: ActorRef<Client> },
    /// The client fetches the pack of `want`, multiplexed over `side-band-64k` when `side_band`.
    Uploading { client: ActorRef<Client>, want: GitOid, side_band: bool },
    /// The journal stages the blobs: `pending` wait for a slot, and `in_flight` are unanswered.
    Staging { imported: Imported, pending: VecDeque<PendingBlob>, in_flight: u32 },
    /// The journal is asked its head.
    Heading { imported: Imported },
    /// The journal appends the batch, asked again `retries` times so far.
    Appending { imported: Imported, retries: u8 },
    /// The root has been told the outcome: the run closes.
    Done,
}

/// One fetch beneath [`GitRemote`] (ADR-0068, §5, ADR-0072): a blocking child that reads the remote's advertisement
/// and the pack of the ref it fetches on one connection, decodes and imports the pack off the step barrier, stages its
/// blobs with bounded concurrency, and appends its trees, its commits, and the head's move as one batch.
#[derive(Bound)]
#[kind(name = "bloomery.tree.git.fetch_run")]
pub struct FetchRun {
    key: u64,
    fetch: FetchGit,
    config: GitRemoteConfig,
    phase: Phase,
}

#[actor(blocking, key = u64, parent = GitRemote, depends(Http, Journal))]
impl FetchRun {
    /// Dials the remote.
    fn begin(config: FetchRunConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let FetchRunConfig { key, fetch, config } = config;
        turn.to(path::<Http>(())).ask(&Connect { peer: fetch.remote.peer.clone() }, &GitDialing)?;

        Ok(Self { key, fetch, config, phase: Phase::Dialing })
    }

    /// `Http` answered the connect: the advertisement is asked on the client.
    #[answer]
    fn connected(
        &mut self,
        (answered, GitDialing): (Answered<Connected>, GitDialing),
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        if !matches!(self.phase, Phase::Dialing) {
            return Ok(());
        }

        let stepped = client_of(answered).map_err(Halt::from).and_then(|client| {
            let advertised = self.advertise(client, turn);
            if advertised.is_err() {
                turn.to(client).send(&Shut)?;
            }
            advertised
        });
        self.step(stepped, turn)
    }

    /// The client answered a request: the advertisement, whose ref's pack is asked next, or the pack, which is
    /// imported and staged. The client is shut once the pack is in, or the fetch fails.
    #[answer]
    fn fetched(
        &mut self,
        (answered, GitRequesting): (Answered<Fetched>, GitRequesting),
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        let stepped = match mem::replace(&mut self.phase, Phase::Done) {
            Phase::Advertising { client } => {
                let uploading = self.upload(client, answered, turn);
                if uploading.is_err() {
                    turn.to(client).send(&Shut)?;
                }
                uploading
            }
            Phase::Uploading { client, want, side_band } => {
                turn.to(client).send(&Shut)?;
                self.import(want, side_band, answered, turn)
            }
            phase => Ok(phase),
        };

        self.step(stepped, turn)
    }

    /// The journal answered a blob's stage: pumps the next queued blob, and once every blob is kept, asks the
    /// journal's head.
    #[answer]
    fn staged(
        &mut self,
        (answered, GitStaging { blob }): (Answered<Staged>, GitStaging),
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        let stepped = match mem::replace(&mut self.phase, Phase::Done) {
            Phase::Staging { imported, pending, in_flight } => match answered {
                Answered::Yes(staged) => Self::stage_answered(imported, pending, in_flight, blob, staged, turn),
                Answered::No(_) => Err(Halt::Failed(GitRemoteError::JournalUnanswered)),
            },
            phase => Ok(phase),
        };

        self.step(stepped, turn)
    }

    /// The journal answered its head: the batch is appended after it.
    #[answer]
    fn headed(
        &mut self,
        (answered, GitHeading): (Answered<HeadIs>, GitHeading),
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        let stepped = match mem::replace(&mut self.phase, Phase::Done) {
            Phase::Heading { imported } => match answered {
                Answered::Yes(HeadIs { head }) => Self::append(imported, head, 0, turn),
                Answered::No(_) => Err(Halt::Failed(GitRemoteError::JournalUnanswered)),
            },
            phase => Ok(phase),
        };

        self.step(stepped, turn)
    }

    /// The journal answered the append: the fetch is done, or the batch is appended again after the head the journal
    /// moved to, while retries are left.
    #[answer]
    fn appended(
        &mut self,
        (answered, GitAppending): (Answered<Appended>, GitAppending),
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        let Phase::Appending { imported, retries } = mem::replace(&mut self.phase, Phase::Done) else {
            return Ok(());
        };

        let appended = match answered {
            Answered::Yes(appended) => appended,
            Answered::No(_) => return self.finish(FetchedGit::Err(GitRemoteError::JournalUnanswered), turn),
        };
        match appended {
            Appended::Committed { head, .. } => {
                let Imported { git_oid, commit, names, .. } = imported;
                self.finish(FetchedGit::Ok { git_oid, commit, journal_head: head, names }, turn)
            }
            Appended::HeadMoved { actual } if retries < self.config.max_append_retries => {
                let stepped = Self::append(imported, actual, retries + 1, turn);
                self.step(stepped, turn)
            }
            refused => self.finish(FetchedGit::Err(GitRemoteError::Append(refused)), turn),
        }
    }
}

impl FetchRun {
    /// Whether it waits on the journal's head, every blob staged: the last ask before its append.
    #[cfg(test)]
    pub(super) const fn awaits_head(&self) -> bool {
        matches!(self.phase, Phase::Heading { .. })
    }

    /// Asks `client` for the remote's advertisement of `git-upload-pack`.
    fn advertise(&self, client: ActorRef<Client>, turn: &mut BlockingTurn<'_, Self>) -> Result<Phase, Halt> {
        let body = turn.put(Vec::new()).map_err(|_| GitRemoteError::NoRoom)?;
        turn.to(client).ask(&self.fetch.remote.advertisement(Service::UploadPack, body), &GitRequesting)?;

        Ok(Phase::Advertising { client })
    }

    /// Reads the advertisement `answered` holds, and asks `client` for the pack of the ref fetched, with the
    /// capabilities the remote advertised that the fetch reads.
    fn upload(
        &self,
        client: ActorRef<Client>,
        answered: Answered<Fetched>,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<Phase, Halt> {
        let reply = reply_of(answered)?;
        check_reply(&reply, Service::UploadPack.advertisement_content_type())?;
        let advertisement = parse_ref_advertisement(turn.read(&reply.body), Service::UploadPack)
            .map_err(|error| GitRemoteError::wire(&error))?;
        let want = resolve(&advertisement, &self.fetch.reference)
            .ok_or_else(|| GitRemoteError::RefNotFound { reference: self.fetch.reference.clone() })?;
        let advertised = &advertisement.capabilities;

        let is_shallow = self.fetch.deepen.is_some();
        let serves_shallow = advertised.has(SHALLOW);
        if is_shallow && !serves_shallow {
            return Err(Halt::Failed(GitRemoteError::Unsupported { capability: Str::from_static(SHALLOW) }));
        }

        let capabilities = UploadCapabilities {
            side_band_64k: advertised.side_band_64k(),
            ofs_delta: advertised.ofs_delta(),
            no_progress: advertised.has(NO_PROGRESS),
        };
        let request =
            UploadPackRequest { wants: Vec::from([want]), haves: Vec::new(), deepen: self.fetch.deepen, capabilities };
        let body = encode_upload_pack_request(&request).map_err(|error| GitRemoteError::wire(&error))?;
        let body = turn.put(body).map_err(|_| GitRemoteError::NoRoom)?;
        turn.to(client).ask(&self.fetch.remote.service(Service::UploadPack, body), &GitRequesting)?;

        Ok(Phase::Uploading { client, want, side_band: capabilities.side_band_64k })
    }

    /// Reads the pack `answered` holds within the root's bounds, imports `want`'s history from it as far as the commits
    /// whose names are known, and stages each blob its trees cite with bounded concurrency: the journal's head is asked at
    /// once when they cite none.
    ///
    /// To name the whole history, what is behind the commits known is imported as if none were. It is staged as well,
    /// since a commit pushed from here is read back as another, which the journal may not hold, and a name cites it.
    fn import(
        &self,
        want: GitOid,
        side_band: bool,
        answered: Answered<Fetched>,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<Phase, Halt> {
        let reply = reply_of(answered)?;
        check_reply(&reply, Service::UploadPack.result_content_type())?;
        let response = parse_upload_pack_response(turn.read(&reply.body), side_band)
            .map_err(|error| GitRemoteError::wire(&error))?;
        let pack = decode_pack(&response.pack, &self.config.limits()).map_err(|error| GitRemoteError::pack(&error))?;
        let mut store = MemoryStore::new();
        let mut known = BTreeMap::new();
        for named in read_names(turn.read(&self.fetch.names))?.commits {
            known.entry(named.oid).or_insert(named.commit);
        }
        let history =
            import_pack_history(&pack, want, &known, &mut store).map_err(|error| GitRemoteError::convert(&error))?;
        let mut commits = history.commits;
        let mut behind = Vec::new();
        if self.fetch.naming == Naming::Whole {
            let whole = import_pack_history(&pack, want, &BTreeMap::new(), &mut store)
                .map_err(|error| GitRemoteError::convert(&error))?;
            for (oid, commit) in whole.commits {
                let is_named = known.contains_key(&oid) || commits.contains_key(&oid);
                if !is_named {
                    commits.insert(oid, commit);
                    behind.push(commit);
                }
            }
        }
        let Landing { blobs, mut batch } = land(&store, history.tip, &behind, self.fetch.head, self.fetch.cause)
            .map_err(|error| GitRemoteError::Convert { detail: text!("{error}") })?;
        let names: Vec<NamedCommit> = commits.into_iter().map(|(oid, commit)| NamedCommit { commit, oid }).collect();
        let names = if names.is_empty() {
            None
        } else {
            Some(batch.stage(&GitNames { commits: names })?)
        };
        let imported = Imported { git_oid: want, commit: history.tip, names, batch: to_bytes(&batch)? };

        if blobs.is_empty() {
            return Self::head(imported, turn);
        }

        let mut pending: VecDeque<PendingBlob> =
            blobs.into_iter().map(|LandedBlob { reference, bytes }| PendingBlob { reference, bytes }).collect();
        let mut in_flight = 0;
        Self::pump_stages(&mut pending, &mut in_flight, turn)?;

        Ok(Phase::Staging { imported, pending, in_flight })
    }

    /// Sends `Journal::Stage` asks up to [`MOST_CONCURRENT_STAGES`].
    fn pump_stages(
        pending: &mut VecDeque<PendingBlob>,
        in_flight: &mut u32,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Halt> {
        while *in_flight < MOST_CONCURRENT_STAGES {
            let Some(PendingBlob { reference: blob, bytes }) = pending.pop_front() else {
                break;
            };
            let bytes = turn.put(bytes).map_err(|_| GitRemoteError::NoRoom)?;
            turn.to(path::<Journal>(())).ask(&Stage { payload: StagePayload::Bytes(bytes) }, &GitStaging { blob })?;
            *in_flight = in_flight.saturating_add(1);
        }

        Ok(())
    }

    /// A blob's stage answered: refused unless the journal kept it under the reference the import named it by.
    fn stage_answered(
        imported: Imported,
        mut pending: VecDeque<PendingBlob>,
        in_flight: u32,
        blob: Ref<Blob>,
        staged: Staged,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<Phase, Halt> {
        let is_kept = matches!(staged, Staged::Stored { reference, .. } if reference == blob.erase());
        if !is_kept {
            return Err(Halt::Failed(GitRemoteError::Stage(staged)));
        }

        let mut in_flight = in_flight.saturating_sub(1);
        Self::pump_stages(&mut pending, &mut in_flight, turn)?;
        let done = in_flight == 0 && pending.is_empty();
        if !done {
            return Ok(Phase::Staging { imported, pending, in_flight });
        }
        Self::head(imported, turn)
    }

    /// Asks the journal its head, every blob staged.
    fn head(imported: Imported, turn: &mut BlockingTurn<'_, Self>) -> Result<Phase, Halt> {
        turn.to(path::<Journal>(())).ask(&GetHead, &GitHeading)?;

        Ok(Phase::Heading { imported })
    }

    /// Asks the journal to append the batch after `expect_head`, asked again `retries` times so far.
    fn append(
        imported: Imported,
        expect_head: Seq,
        retries: u8,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<Phase, Halt> {
        let batch = turn.put(imported.batch.clone()).map_err(|_| GitRemoteError::NoRoom)?;
        turn.to(path::<Journal>(())).ask(&Append { expect_head, batch }, &GitAppending)?;

        Ok(Phase::Appending { imported, retries })
    }

    /// Goes on to the phase a step came to, or tells the root why the fetch failed.
    fn step(&mut self, stepped: Result<Phase, Halt>, turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
        match stepped {
            Ok(phase) => {
                self.phase = phase;
                Ok(())
            }
            Err(Halt::Failed(error)) => self.finish(FetchedGit::Err(error), turn),
            Err(Halt::Fault(fault)) => Err(fault),
        }
    }

    /// Tells the root what the fetch came to, and closes.
    fn finish(&mut self, outcome: FetchedGit, turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
        self.phase = Phase::Done;
        turn.to(turn.parent()).send(&FetchFinished { key: self.key, outcome })?;
        turn.close();

        Ok(())
    }
}

/// The object the ref `reference` names in `advertisement`: `HEAD` is the ref the remote's `HEAD` points to, when it
/// names one, and `HEAD` as advertised otherwise.
fn resolve(advertisement: &RefAdvertisement, reference: &str) -> Option<GitOid> {
    let target = match reference {
        HEAD => advertisement.head_target().and_then(|target| advertisement.find(target)),
        _ => None,
    };

    target.or_else(|| advertisement.find(reference))
}

/// The names `bytes` holds.
fn read_names(bytes: &[u8]) -> Result<GitNames, GitRemoteError> {
    from_bytes::<GitNames>(bytes, &mut Budget::new(bytes.len().saturating_mul(BYTES_PER_WRITTEN)))
        .map_err(|error| GitRemoteError::Convert { detail: text!("the names known do not read: {error}") })
}
