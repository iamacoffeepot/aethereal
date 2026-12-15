//! Background pre-warming of the active Sabi toolchain: once the driver catches up to the live log (or when
//! `build/toolchain` moves while live), it reads the active [`SabiToolchain`] and its three program `.wasm` blobs from
//! the journal into [`ToolchainCache`](super::toolchain::ToolchainCache) and tells [`Wasi`] to compile or load each
//! module in the background, so the first build avoids cold journal reads, hashing, and Cranelift compilation.

use super::{BuildDriver, Fetching};
use crate::{Programs, SabiToolchain, unpack};
use aethereal_actor::{Answered, Fault, Level, Turn, path};
use aethereal_bloomery_journal::{ArtifactRead, Blob, Entry, HeadMoved, Journal, ReadArtifact, Symbol};
use aethereal_data::{Budget, Digest, Kind, KindId, Plain, from_bytes};
use aethereal_wasi::{WarmWasi, Wasi};
use std::collections::{BTreeMap, BTreeSet};
use std::mem;
use std::vec::Vec;

/// The journal head naming the active [`SabiToolchain`] (matches `aethereal_bloomery_views::SABI_TOOLCHAIN`).
const SABI_TOOLCHAIN_HEAD: Symbol = Symbol::new("build/toolchain");

/// Background pre-warming stage for the active [`SabiToolchain`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.warm_state")]
pub(super) enum WarmState {
    /// No pre-warm is currently reading from the journal.
    #[default]
    Idle,
    /// Reading the [`SabiToolchain`] artifact at `toolchain`.
    ReadingToolchain { toolchain: Digest },
    /// Reading the three program `.wasm` blobs named by `named`.
    ReadingPrograms { toolchain: Digest, named: SabiToolchain, blobs: BTreeMap<Digest, Vec<u8>> },
}

impl WarmState {
    /// Whether this pre-warm is already fetching `toolchain`.
    fn is_warming(&self, toolchain: Digest) -> bool {
        match self {
            Self::Idle => false,
            Self::ReadingToolchain { toolchain: active } | Self::ReadingPrograms { toolchain: active, .. } => {
                *active == toolchain
            }
        }
    }
}

impl BuildDriver {
    /// Tracks moves of `build/toolchain` as the log is folded. Returns true when the active toolchain changed.
    pub(super) fn observe_toolchain_head(&mut self, entry: &Entry) -> bool {
        if entry.kind_key != HeadMoved::KEY {
            return false;
        }
        let Ok(moved) = from_bytes::<HeadMoved>(&entry.payload, &mut Budget::new(size_of::<HeadMoved>())) else {
            return false;
        };
        if moved.symbol != SABI_TOOLCHAIN_HEAD {
            return false;
        }
        let Some(toolchain) = moved.to.typed::<SabiToolchain>() else {
            return false;
        };
        let digest = toolchain.digest();
        if self.latest_toolchain == Some(digest) {
            return false;
        }
        self.latest_toolchain = Some(digest);

        true
    }

    /// Starts pre-loading and pre-warming [`Self::latest_toolchain`] when it is not already cached or in flight.
    pub(super) fn maybe_warm_toolchain(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(toolchain) = self.latest_toolchain else {
            return Ok(());
        };
        if self.toolchain.programs(toolchain).is_some() || self.warming.is_warming(toolchain) {
            return Ok(());
        }
        self.warming = WarmState::ReadingToolchain { toolchain };
        turn.to(path::<Journal>(()))
            .ask(&ReadArtifact { digest: toolchain }, &Fetching::Warm { toolchain, digest: toolchain })?;

        Ok(())
    }

    /// Handles one artifact read for background toolchain pre-warming.
    pub(super) fn handle_warmed(
        &mut self,
        answered: Answered<ArtifactRead>,
        toolchain: Digest,
        digest: Digest,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if !self.warming.is_warming(toolchain) {
            return Ok(());
        }
        if self.toolchain.programs(toolchain).is_some() {
            self.warming = WarmState::Idle;
            return Ok(());
        }
        let (kind_id, payload) = match answered {
            Answered::Yes(ArtifactRead::Found { kind_id, payload, .. }) => (kind_id, turn.read(&payload).to_vec()),
            Answered::Yes(ArtifactRead::Missing) => {
                turn.log(Level::Warn, format_args!("toolchain pre-warm artifact {digest} is missing"));
                self.warming = WarmState::Idle;
                return Ok(());
            }
            Answered::Yes(ArtifactRead::Corrupt) => {
                turn.log(Level::Warn, format_args!("toolchain pre-warm artifact {digest} is corrupt"));
                self.warming = WarmState::Idle;
                return Ok(());
            }
            Answered::Yes(ArtifactRead::Failed) => {
                turn.log(Level::Warn, format_args!("toolchain pre-warm read {digest} failed"));
                self.warming = WarmState::Idle;
                return Ok(());
            }
            Answered::No(unanswered) => {
                turn.log(Level::Warn, format_args!("toolchain pre-warm read {digest} unanswered: {unanswered:?}"));
                self.warming = WarmState::Idle;
                return Ok(());
            }
        };

        match mem::take(&mut self.warming) {
            WarmState::Idle => Ok(()),
            WarmState::ReadingToolchain { toolchain } => {
                if digest != toolchain || kind_id != KindId::of::<SabiToolchain>() {
                    turn.log(
                        Level::Warn,
                        format_args!("toolchain pre-warm artifact {toolchain} is not a SabiToolchain"),
                    );
                    return Ok(());
                }
                let Ok(named) = unpack::<SabiToolchain>(&payload) else {
                    turn.log(Level::Warn, format_args!("toolchain pre-warm artifact {toolchain} did not decode"));
                    return Ok(());
                };
                let unique: BTreeSet<Digest> =
                    [named.analyse.digest(), named.emit.digest(), named.link.digest()].into();
                self.warming = WarmState::ReadingPrograms { toolchain, named, blobs: BTreeMap::new() };
                for program_digest in unique {
                    turn.to(path::<Journal>(())).ask(
                        &ReadArtifact { digest: program_digest },
                        &Fetching::Warm { toolchain, digest: program_digest },
                    )?;
                }
                Ok(())
            }
            WarmState::ReadingPrograms { toolchain, named, mut blobs } => {
                if kind_id != KindId::of::<Blob>() {
                    turn.log(Level::Warn, format_args!("toolchain pre-warm program {digest} is not a Blob"));
                    return Ok(());
                }
                let Ok(Blob(bytes)) = unpack::<Blob>(&payload) else {
                    turn.log(Level::Warn, format_args!("toolchain pre-warm program {digest} did not decode"));
                    return Ok(());
                };
                blobs.insert(digest, bytes);

                let needed = [named.analyse.digest(), named.emit.digest(), named.link.digest()];
                if !needed.iter().all(|program_digest| blobs.contains_key(program_digest)) {
                    self.warming = WarmState::ReadingPrograms { toolchain, named, blobs };
                    return Ok(());
                }

                let Some(analyse) = blobs.get(&named.analyse.digest()).cloned() else {
                    return Ok(());
                };
                let Some(emit) = blobs.get(&named.emit.digest()).cloned() else {
                    return Ok(());
                };
                let Some(link) = blobs.get(&named.link.digest()).cloned() else {
                    return Ok(());
                };
                let programs =
                    Programs { analyse: Digest::of(&analyse), emit: Digest::of(&emit), link: Digest::of(&link) };
                if let Err(detail) = self.put_toolchain(toolchain, programs, [analyse, emit, link], turn) {
                    turn.log(Level::Warn, format_args!("toolchain pre-warm cache skipped: {detail}"));
                    return Ok(());
                }

                turn.log(Level::Info, format_args!("pre-warming Sabi toolchain {toolchain}"));
                let mut dispatched = BTreeSet::new();
                for program_digest in [programs.analyse, programs.emit, programs.link] {
                    if dispatched.insert(program_digest)
                        && let Some(module) = self.toolchain.module(program_digest).cloned()
                    {
                        turn.to(path::<Wasi>(())).send(&WarmWasi { module })?;
                    }
                }

                Ok(())
            }
        }
    }
}
