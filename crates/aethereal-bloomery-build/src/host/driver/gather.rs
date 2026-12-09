//! The driver gathers a build's inputs: the toolchain, base layer, graph, and sources its request names, read from the
//! journal until its plan can be made.

use super::{Active, BuildDriver, Building, Fetching, Gathering, Purpose};
use crate::{Artifact, Gathered, Plan, Ready, gather, unpack};
use aethereal_actor::{Answered, Fault, Level, Turn, path};
use aethereal_bloomery_journal::{ArtifactRead, Blob, Journal, ReadArtifact};
use aethereal_data::{Digest, KindId, Str, text};
use std::boxed::Box;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::mem;
use std::sync::Arc;
use std::vec::Vec;

impl BuildDriver {
    /// Starts the next build queued, when none is active.
    pub(super) fn start_next(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.active != Active::Idle {
            return Ok(());
        }
        let Some(queued) = self.queue.pop_front() else {
            return Ok(());
        };
        let gathering =
            Gathering { build: queued.build, request: queued.request, read: BTreeMap::new(), asked: BTreeSet::new() };
        self.active = Active::Gathering(Box::new(gathering));

        self.gather(turn)
    }

    /// Gathers what the active request names from what is read: asks for what is still needed, or makes the plan.
    fn gather(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Active::Gathering(gathering) = &mut self.active else {
            return Ok(());
        };
        let gathered = gather(&gathering.request, &gathering.read);
        let (build, target) = (gathering.build, gathering.request.target.clone());
        match gathered {
            Err(detail) => self.end_failed(build, target.clone(), target, detail, Str::default(), turn),
            Ok(Gathered::Need(need)) => {
                for digest in need {
                    if gathering.asked.insert(digest) {
                        turn.to(path::<Journal>(())).ask(&ReadArtifact { digest }, &Fetching { build, digest })?;
                    }
                }
                Ok(())
            }
            Ok(Gathered::Ready(ready)) => {
                let Ready { inputs, modules } = *ready;
                // Keep only the active toolchain's modules so switching toolchains releases old blobs before putting new ones.
                let needed: BTreeSet<Digest> = modules.iter().map(|wasm| Digest::of(wasm)).collect();
                self.modules.retain(|digest, _| needed.contains(digest));
                for wasm in modules {
                    let digest = Digest::of(&wasm);
                    if !self.modules.contains_key(&digest) {
                        let Ok(bytes) = turn.put(wasm) else {
                            let detail = text!("the engine had no room for a program of the toolchain");
                            return self.end_failed(build, target.clone(), target, detail, Str::default(), turn);
                        };
                        // Hashed once as it is put, so the engine keeps its hash with it, and no run of it, of all the
                        // toolchain's builds, hashes it again (ADR-0018).
                        turn.hash(&bytes);
                        self.modules.insert(digest, bytes);
                    }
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
                    cached_steps: 0,
                    ran_steps: 0,
                    handles: BTreeMap::new(),
                }));

                self.pump(turn)
            }
        }
    }

    /// An artifact a build asked for was read: handed to the gathering, or to what the building asked it for.
    pub(super) fn handle_fetched(
        &mut self,
        (answered, Fetching { build, digest }): (Answered<ArtifactRead>, Fetching),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let found = match answered {
            Answered::Yes(ArtifactRead::Found { kind_id, payload, .. }) => {
                Ok(Artifact { kind_id, payload: turn.read(&payload).to_vec() })
            }
            Answered::Yes(ArtifactRead::Missing) => Err(text!("the journal keeps no artifact {digest}")),
            Answered::Yes(ArtifactRead::Corrupt) => Err(text!("the journal's artifact {digest} is corrupt")),
            Answered::Yes(ArtifactRead::Failed) => Err(text!("the journal could not read the artifact {digest}")),
            Answered::No(unanswered) => Err(text!("the journal did not answer a read of {digest}: {unanswered:?}")),
        };

        match &mut self.active {
            Active::Gathering(gathering) if gathering.build == build => {
                gathering.asked.remove(&digest);
                match found {
                    Ok(artifact) => {
                        gathering.read.insert(digest, artifact);
                        self.gather(turn)
                    }
                    Err(detail) => {
                        let target = gathering.request.target.clone();
                        self.end_failed(build, target.clone(), target, detail, Str::default(), turn)
                    }
                }
            }
            Active::Building(building) if building.build == build => {
                let purposes = building.asked.remove(&digest).unwrap_or_default();
                let filled = found.and_then(|artifact| blob_bytes(&artifact, digest));
                let mut failed = None;
                match filled {
                    Ok(bytes) => {
                        let bytes: Arc<[u8]> = bytes.into();
                        for purpose in purposes {
                            let remembered = match purpose {
                                Purpose::Fill { sabi_digest } => Some(sabi_digest),
                                Purpose::Cached { .. } => None,
                            };
                            // Only what the store checked is kept for the builds over the base layer to come.
                            match building.fill(purpose, Arc::clone(&bytes)) {
                                Ok(()) => {
                                    if let Some(sabi_digest) = remembered {
                                        self.base.remember(sabi_digest, &bytes);
                                    }
                                }
                                Err(detail) => failed = Some(detail),
                            }
                        }
                    }
                    Err(detail) => failed = Some(detail),
                }
                if let Some(detail) = failed {
                    let failure = building.failure(None, detail);
                    return self.fail_building(failure, turn);
                }

                self.pump(turn)
            }
            Active::Idle | Active::Gathering(_) | Active::Building(_) => {
                turn.log(Level::Info, format_args!("a read for build {} came after it ended", build.value()));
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

/// The bytes of the journal's blob `artifact`, read as `digest`.
fn blob_bytes(artifact: &Artifact, digest: Digest) -> Result<Vec<u8>, Str> {
    if artifact.kind_id != KindId::of::<Blob>() {
        return Err(text!("the artifact {digest} is no blob"));
    }
    unpack::<Blob>(&artifact.payload).map(|Blob(bytes)| bytes).map_err(|error| text!("the blob {digest}: {error}"))
}
