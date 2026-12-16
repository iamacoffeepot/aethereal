//! The driver gathers a build's inputs: the toolchain, base layer, graph, and sources its request names, read from the
//! journal in bounded batches until its plan can be made.

use super::toolchain::ToolchainCache;
use super::{Active, BuildDriver, Building, FetchQueue, Fetching, Gathering, Purpose};
use crate::{Artifact, Gathered, Modules, Plan, Programs, Ready, gather, unpack};
use aethereal_actor::{Answered, BlockingTurn, Bytes, Fault, Level, path};
use aethereal_bloomery_journal::{ArtifactRead, ArtifactsRead, Blob, Journal, ReadArtifacts, Seq};
use aethereal_data::{Digest, KindId, Str, text};
use std::boxed::Box;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::mem;
use std::sync::Arc;
use std::vec::Vec;

/// Sends up to `MOST_CONCURRENT_BATCHES` batched `Journal::ReadArtifacts` asks from `fetches` for `build`.
pub(super) fn pump_fetches(
    build: Seq,
    fetches: &mut FetchQueue,
    turn: &mut BlockingTurn<'_, BuildDriver>,
) -> Result<(), Fault> {
    while let Some(digests) = fetches.next_batch() {
        turn.to(path::<Journal>(()))
            .ask(&ReadArtifacts { digests: digests.clone() }, &Fetching::Build { build, digests })?;
    }

    Ok(())
}

/// Decodes a batched `Journal::ReadArtifacts` answer into `(digest, Artifact)` pairs in request order.
pub(super) fn unpack_batch(
    answered: Answered<ArtifactsRead>,
    digests: Vec<Digest>,
    turn: &BlockingTurn<'_, BuildDriver>,
) -> Result<Vec<(Digest, Artifact)>, Str> {
    let items = match answered {
        Answered::Yes(ArtifactsRead::Read { items }) => items,
        Answered::Yes(ArtifactsRead::Failed) => {
            return Err(text!("the journal could not read a batch of {} artifacts", digests.len()));
        }
        Answered::No(unanswered) => {
            return Err(text!(
                "the journal did not answer a batch read of {} artifacts: {unanswered:?}",
                digests.len()
            ));
        }
    };
    if items.len() != digests.len() {
        return Err(text!("the journal answered {} artifacts for a batch of {}", items.len(), digests.len()));
    }

    let mut found = Vec::with_capacity(digests.len());
    for (digest, item) in digests.into_iter().zip(items) {
        let artifact = match item {
            ArtifactRead::Found { kind_id, payload, .. } => Artifact { kind_id, payload: turn.read(&payload).to_vec() },
            ArtifactRead::Missing => return Err(text!("the journal keeps no artifact {digest}")),
            ArtifactRead::Corrupt => return Err(text!("the journal's artifact {digest} is corrupt")),
            ArtifactRead::Failed => return Err(text!("the journal could not read the artifact {digest}")),
        };
        found.push((digest, artifact));
    }

    Ok(found)
}

impl BuildDriver {
    /// Starts the next build queued, when none is active.
    pub(super) fn start_next(&mut self, turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
        if self.active != Active::Idle {
            return Ok(());
        }
        let Some(queued) = self.queue.pop_front() else {
            return Ok(());
        };
        let gathering = Gathering {
            build: queued.build,
            request: queued.request,
            read: BTreeMap::new(),
            asked: BTreeSet::new(),
            fetches: FetchQueue::default(),
        };
        self.active = Active::Gathering(Box::new(gathering));

        self.gather(turn)
    }

    /// Gathers what the active request names from what is read: queues batched asks for what is still needed, or makes
    /// the plan.
    fn gather(&mut self, turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
        let Active::Gathering(gathering) = &mut self.active else {
            return Ok(());
        };
        let toolchain = gathering.request.toolchain.digest();
        let gathered = gather(&gathering.request, &gathering.read, self.toolchain.programs(toolchain));
        let (build, target) = (gathering.build, gathering.request.target.clone());
        match gathered {
            Err(detail) => self.end_failed(build, target.clone(), target, detail, Str::default(), turn),
            Ok(Gathered::Need(need)) => {
                for digest in need {
                    if gathering.asked.insert(digest) {
                        gathering.fetches.push(digest);
                    }
                }
                pump_fetches(build, &mut gathering.fetches, turn)
            }
            Ok(Gathered::Ready(ready)) => {
                let Ready { inputs, modules } = *ready;
                if let Modules::Read(wasm) = modules
                    && let Err(detail) = self.put_toolchain(toolchain, inputs.programs, wasm, turn)
                {
                    return self.end_failed(build, target.clone(), target, detail, Str::default(), turn);
                }
                let Active::Gathering(gathering) = mem::replace(&mut self.active, Active::Idle) else {
                    return Ok(());
                };
                // Keep only the active base layer's artifacts, as with the toolchain's modules.
                self.base.keep(gathering.request.base.digest(), &inputs.base.artifacts);
                let mut plan = match Plan::new(inputs) {
                    Ok(plan) => plan,
                    Err(failure) => {
                        let crate_name = failure.crate_name;
                        return self.end_failed(build, target, crate_name, failure.detail, failure.diagnostics, turn);
                    }
                };
                self.base.seed(plan.store_mut());
                self.active = Active::Building(Box::new(Building {
                    build,
                    request: gathering.request,
                    plan,
                    steps: BTreeMap::new(),
                    waiting: VecDeque::new(),
                    running: BTreeSet::new(),
                    ran: BTreeMap::new(),
                    asked: BTreeMap::new(),
                    fetches: FetchQueue::default(),
                    cached_steps: 0,
                    ran_steps: 0,
                    handles: BTreeMap::new(),
                }));

                self.pump(turn)
            }
        }
    }

    /// Puts the programs `[analyse, emit, link]` of the toolchain `toolchain`, the journal's digest of it, which hash to
    /// `programs`, in the engine, and keeps them for every build over it. A program the toolchain kept already shares
    /// is taken as it was put; the rest of that toolchain is let go of before the new programs are put.
    pub(super) fn put_toolchain(
        &mut self,
        toolchain: Digest,
        programs: Programs,
        [analyse, emit, link]: [Vec<u8>; 3],
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Str> {
        let [kept_analyse, kept_emit, kept_link] =
            [programs.analyse, programs.emit, programs.link].map(|digest| self.toolchain.module(digest).cloned());
        self.toolchain = ToolchainCache::Unkept;
        let modules = [
            put_program(turn, analyse, kept_analyse)?,
            put_program(turn, emit, kept_emit)?,
            put_program(turn, link, kept_link)?,
        ];
        self.toolchain.keep(toolchain, programs, modules);

        Ok(())
    }

    /// A batch of artifacts a build asked for was read: handed to the gathering, or to what the building asked it for.
    pub(super) fn handle_fetched(
        &mut self,
        answered: Answered<ArtifactsRead>,
        build: Seq,
        digests: Vec<Digest>,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        let digest_keys = digests.clone();
        let batch = unpack_batch(answered, digests, turn);

        match &mut self.active {
            Active::Gathering(gathering) if gathering.build == build => {
                gathering.fetches.finished_batch();
                for digest in &digest_keys {
                    gathering.asked.remove(digest);
                }
                match batch {
                    Ok(found) => {
                        for (digest, artifact) in found {
                            gathering.read.insert(digest, artifact);
                        }
                        self.gather(turn)
                    }
                    Err(detail) => {
                        let target = gathering.request.target.clone();
                        self.end_failed(build, target.clone(), target, detail, Str::default(), turn)
                    }
                }
            }
            Active::Building(building) if building.build == build => {
                building.fetches.finished_batch();
                let mut failed = None;
                match batch {
                    Ok(found) => {
                        for (digest, artifact) in found {
                            let purposes = building.asked.remove(&digest).unwrap_or_default();
                            match blob_bytes(&artifact, digest) {
                                Ok(bytes) => {
                                    let bytes: Arc<[u8]> = bytes.into();
                                    for purpose in purposes {
                                        let remembered = match purpose {
                                            Purpose::Fill { sabi_digest } => Some(sabi_digest),
                                            Purpose::Cached { .. } => None,
                                        };
                                        // Only what the store checked is kept for the builds over the base layer to
                                        // come, as the store holds it, with what it cites read once.
                                        match building.fill(purpose, Arc::clone(&bytes)) {
                                            Ok(()) => {
                                                let held = remembered.and_then(|sabi_digest| {
                                                    building
                                                        .plan
                                                        .store()
                                                        .framed(sabi_digest)
                                                        .map(|framed| (sabi_digest, framed))
                                                });
                                                if let Some((sabi_digest, framed)) = held {
                                                    self.base.remember(sabi_digest, framed);
                                                }
                                            }
                                            Err(detail) => failed = Some(detail),
                                        }
                                    }
                                }
                                Err(detail) => failed = Some(detail),
                            }
                        }
                    }
                    Err(detail) => {
                        for digest in &digest_keys {
                            building.asked.remove(digest);
                        }
                        failed = Some(detail);
                    }
                }
                if let Some(detail) = failed {
                    let failure = building.failure(None, detail);
                    return self.fail_building(failure, turn);
                }
                pump_fetches(build, &mut building.fetches, turn)?;

                self.pump(turn)
            }
            _ => {
                turn.log(Level::Info, format_args!("a batch read for build {} came after it ended", build.value()));
                Ok(())
            }
        }
    }
}

impl Building {
    /// Hands `bytes`, read for `purpose`, to the plan.
    fn fill(&mut self, purpose: Purpose, bytes: Arc<[u8]>) -> Result<(), Str> {
        match purpose {
            Purpose::Fill { sabi_digest } => self.plan.store_mut().fill(sabi_digest, bytes),
            Purpose::Cached { step, staged } => {
                let store = self.plan.store_mut();
                let result = store.put(bytes);
                for blob in staged {
                    store.know(blob);
                }
                self.cached_steps += 1;
                self.plan.answered(step, result)
            }
        }
    }
}

/// The bytes of a `Blob` artifact, or why `artifact` at `digest` is not one.
fn blob_bytes(artifact: &Artifact, digest: Digest) -> Result<Vec<u8>, Str> {
    if artifact.kind_id != KindId::of::<Blob>() {
        return Err(text!("artifact {digest} is not a Blob"));
    }
    let Blob(bytes) = unpack::<Blob>(&artifact.payload).map_err(|_| text!("artifact {digest} did not decode"))?;

    Ok(bytes)
}

/// Puts one program of a toolchain in the engine and hashes it once so no run hashes it again (ADR-0018), reusing
/// `kept` when it is already there.
fn put_program(turn: &mut BlockingTurn<'_, BuildDriver>, wasm: Vec<u8>, kept: Option<Bytes>) -> Result<Bytes, Str> {
    if let Some(kept) = kept {
        return Ok(kept);
    }
    let bytes = turn.put(wasm).map_err(|_| text!("the engine had no room for a program of the toolchain"))?;
    turn.hash(&bytes);

    Ok(bytes)
}
