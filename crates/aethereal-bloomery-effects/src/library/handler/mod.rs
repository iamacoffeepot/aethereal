//! The host's handler of publishing guest modules: it serves a sampled program's [`PublishModulesRequest`] by reading
//! each module's blob from the [`Journal`], and asking the engine's [`Library`] to publish them, as any actor of the
//! engine asks it (ADR-0054; ADR-0064, §7).
//!
//! [`LibraryEffects`] registers with the [`Driver`] for the request's kind as it begins. Each effect the driver relays
//! to it has every module's blob read from the journal at once; once all are read, each is put as a blob of the engine
//! and the group asked of `Library` as a [`PublishBytes`], and the effect answered with what `Library` answered. A
//! module the journal keeps no blob for, or whose bytes are not the blob it names, answers the effect at once, and the
//! reads still to come are let go.

#[cfg(test)]
mod tests;

use crate::handling;
use crate::library::{PublishHolder, PublishModulesRequest, PublishOutcome, PublishedModule};
use aethereal_actor::{Answered, Beginning, Bytes, Fault, Held, NativeActor, Reply, Turn, actor, path};
use aethereal_bloomery_journal::{ArtifactRead, Blob, Journal, ReadArtifact};
use aethereal_bloomery_program::{
    Driver, EffectDecodeError, EffectHandled, HandleEffect, ProgramRun, RegisterCapability, decode_effect_request,
    unpack,
};
use aethereal_data::{Bound, KindId, Plain, text};
use aethereal_library::{BytesPublished, Holder, Library, MadeModule, PublishBytes};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use std::collections::BTreeMap;
use std::mem;

/// What [`LibraryEffects`] is made from: nothing, as what bounds a publish is the library's and the engine's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.effects.library.effects_config")]
pub struct LibraryEffectsConfig;

/// What the handler keeps for a module's blob it asked the journal for: which effect it serves, and the module's place
/// in its request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.effects.library.reading")]
pub struct LibraryReading {
    number: u64,
    module: u32,
}

/// What the handler keeps for a publish it asked of `Library`: which effect it serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.effects.library.publishing")]
pub struct LibraryPublishing {
    number: u64,
}

/// Where an effect being served stands.
#[derive(Bound)]
enum Serving {
    /// Its modules' blobs being read from the journal: those read so far, each put as a blob of the engine, by its
    /// place in the request, and how many it names.
    Reading { held: Held<EffectHandled>, read: BTreeMap<u32, Bytes>, modules: u32 },
    /// Its modules asked of `Library` as one group.
    Publishing { held: Held<EffectHandled> },
}

/// The handler of a sampled program's [`PublishModulesRequest`] effect (ADR-0054; ADR-0064, §7): a singleton root at
/// its typed path, `path::<LibraryEffects>(())`, which registers with the [`Driver`] for the request's kind as it
/// begins.
///
/// Each effect is served by asks of its own, so effects of many runs are served at once, each answered with what its
/// own asks came to. An effect the journal or `Library` does not answer is failed, so no run waits on it for good.
#[derive(Bound)]
#[kind(name = "bloomery.effects.library.effects")]
pub struct LibraryEffects {
    /// Each effect being served, by its number.
    serving: BTreeMap<u64, Serving>,
    next: u64,
}

/// It stands up on every host that runs the journal and the library.
impl<H: Host> Bootstrap<H> for LibraryEffects {
    const SECTION: &'static str = "library_effects";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), LibraryEffectsConfig)?;

        Ok(())
    }
}

#[actor(depends(Journal, Library, Driver))]
impl LibraryEffects {
    /// Registers with the driver for the request's kind, taking the place of any handler registered for it before.
    fn begin(_: LibraryEffectsConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let handler = turn.me().protocol();
        let register = RegisterCapability { kind_id: KindId::of::<PublishModulesRequest>(), handler };
        turn.to(path::<Driver>(())).send(&register)?;

        Ok(Self { serving: BTreeMap::new(), next: 0 })
    }

    /// An effect the driver relays: each module's blob read from the journal, or the effect refused. Only the
    /// program's own driver is admitted: any other actor would otherwise publish the engine's code.
    #[request]
    fn handle_effect(
        &mut self,
        effect: HandleEffect,
        turn: &mut Turn<'_, Self, NativeActor<ProgramRun>>,
    ) -> Result<Reply<EffectHandled>, Fault> {
        let PublishModulesRequest { modules } =
            match decode_effect_request::<PublishModulesRequest>(turn.read(&effect.call)) {
                Ok(request) => request,
                Err(EffectDecodeError::WrongKind { .. }) => {
                    return Ok(handling::denied("the effect is not a publish of guest modules", turn));
                }
                Err(EffectDecodeError::Unreadable(_)) => {
                    return Ok(handling::failed("the effect's call does not read", turn));
                }
            };
        if modules.is_empty() {
            return handling::replied::<PublishModulesRequest, _, _>(&PublishOutcome::Nothing, turn);
        }
        let Ok(count) = u32::try_from(modules.len()) else {
            return handling::replied::<PublishModulesRequest, _, _>(
                &PublishOutcome::Failed(text!("too many modules")),
                turn,
            );
        };
        let number = self.next;
        self.next += 1;
        for (module, blob) in (0..).zip(&modules) {
            let read = ReadArtifact { digest: blob.digest() };
            turn.to(path::<Journal>(())).ask(&read, &LibraryReading { number, module })?;
        }
        let (held, later) = turn.hold();
        self.serving.insert(number, Serving::Reading { held, read: BTreeMap::new(), modules: count });

        Ok(Reply::Later(later))
    }

    /// The journal answered a read of a module's blob: once every module's is read, the group is asked of `Library`.
    /// One the journal keeps no blob for, whose bytes are not one, or that it did not read, answers the effect at once.
    #[answer]
    fn artifact_read(
        &mut self,
        (answered, LibraryReading { number, module }): (Answered<ArtifactRead>, LibraryReading),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(Serving::Reading { read, modules, .. }) = self.serving.get_mut(&number) else {
            return Ok(());
        };
        let put = Self::blob(answered, module, turn).and_then(|bytes| {
            turn.put(bytes).map_err(|_| PublishOutcome::Failed(text!("the engine had no room to hold a module")))
        });
        let blob = match put {
            Ok(blob) => blob,
            Err(outcome) => {
                let Some(Serving::Reading { held, .. }) = self.serving.remove(&number) else {
                    return Ok(());
                };
                return handling::answer::<PublishModulesRequest, _>(held, &outcome, turn);
            }
        };
        read.insert(module, blob);
        let is_read = u32::try_from(read.len()).is_ok_and(|len| len == *modules);
        if !is_read {
            return Ok(());
        }
        let modules: Vec<Bytes> = mem::take(read).into_values().collect();
        turn.to(path::<Library>(())).ask(&PublishBytes { modules }, &LibraryPublishing { number })?;
        let Some(Serving::Reading { held, .. }) = self.serving.remove(&number) else {
            return Ok(());
        };
        self.serving.insert(number, Serving::Publishing { held });

        Ok(())
    }

    /// `Library` answered a publish: the effect is answered with what it came to, the blobs of its answer read out,
    /// or failed when it did not answer.
    #[answer]
    fn bytes_published(
        &mut self,
        (answered, LibraryPublishing { number }): (Answered<BytesPublished>, LibraryPublishing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(Serving::Publishing { held }) = self.serving.remove(&number) else {
            return Ok(());
        };
        let Answered::Yes(published) = answered else {
            return handling::fail(held, "the library did not answer the publish", turn);
        };
        let Some(outcome) = Self::outcome(published, turn) else {
            return handling::fail(held, "the library's answer does not read", turn);
        };

        handling::answer::<PublishModulesRequest, _>(held, &outcome, turn)
    }
}

impl LibraryEffects {
    /// The bytes of the blob of the module at `module` in its request, as the journal's answer, `answered`, reads: or
    /// what the effect is answered with when it is no blob.
    fn blob(
        answered: Answered<ArtifactRead>,
        module: u32,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Vec<u8>, PublishOutcome> {
        let (kind_id, payload) = match answered {
            Answered::Yes(ArtifactRead::Found { kind_id, payload, .. }) => (kind_id, payload),
            Answered::Yes(ArtifactRead::Missing) => return Err(PublishOutcome::BlobMissing { module }),
            Answered::Yes(ArtifactRead::Corrupt) => return Err(PublishOutcome::BlobCorrupt { module }),
            Answered::Yes(ArtifactRead::Failed) => {
                return Err(PublishOutcome::Failed(text!("the journal could not read module {module}")));
            }
            Answered::No(_) => return Err(PublishOutcome::Failed(text!("the journal did not answer module {module}"))),
        };

        // A reference names a blob only as it was written: an artifact of another kind under its digest is no blob.
        if kind_id != KindId::of::<Blob>() {
            return Err(PublishOutcome::BlobMissing { module });
        }
        let Ok(Blob(bytes)) = unpack::<Blob>(turn.read(&payload)) else {
            return Err(PublishOutcome::BlobCorrupt { module });
        };

        Ok(bytes)
    }

    /// What `published` comes to, as the program reads it, its blobs read out: none when one does not read.
    fn outcome(published: BytesPublished, turn: &mut Turn<'_, Self>) -> Option<PublishOutcome> {
        let outcome = match published {
            BytesPublished::Published { publish, made } => {
                let made: Vec<MadeModule> = unpack(turn.read(&made)).ok()?;
                let made = made.into_iter().map(|MadeModule { module, kinds }| PublishedModule { module, kinds });
                PublishOutcome::Published { publish, made: made.collect() }
            }
            BytesPublished::Dependents { holders } => {
                let holders: Vec<Holder> = unpack(turn.read(&holders)).ok()?;
                let holders = holders.into_iter().map(|Holder { path, kinds }| PublishHolder { path, kinds });
                PublishOutcome::Dependents { holders: holders.collect() }
            }
            BytesPublished::Unfit { module } => PublishOutcome::Unfit { module },
            BytesPublished::MakesNothing { module } => PublishOutcome::MakesNothing { module },
            BytesPublished::Twice { kind } => PublishOutcome::Twice { kind },
            BytesPublished::Refused => PublishOutcome::Refused,
            BytesPublished::Nothing => PublishOutcome::Nothing,
            BytesPublished::Unopened => PublishOutcome::Unopened,
        };

        Some(outcome)
    }
}
