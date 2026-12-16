//! Background pre-warming of the active Sabi toolchain: once the driver catches up to the live log (or when
//! `build/toolchain` moves while live), it reads the active [`SabiToolchain`] and its three program `.wasm` blobs from
//! the journal into [`ToolchainCache`](super::toolchain::ToolchainCache) and tells [`Wasi`] to compile or load each
//! module in the background, so the first build avoids cold journal reads, hashing, and Cranelift compilation.

use super::gather::unpack_batch;
use super::{BuildDriver, Fetching};
use crate::{Programs, SabiToolchain, unpack};
use aethereal_actor::{Answered, BlockingTurn, Fault, Level, path};
use aethereal_bloomery_journal::{ArtifactsRead, Blob, Entry, HeadMoved, Journal, ReadArtifacts, Symbol};
use aethereal_data::{Budget, Digest, Kind, KindId, Plain, from_bytes};
use aethereal_wasi::{WarmWasi, Wasi};
use std::collections::{BTreeMap, BTreeSet};
use std::mem;
use std::vec;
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
    ReadingPrograms { toolchain: Digest, named: SabiToolchain },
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
    pub(super) fn maybe_warm_toolchain(&mut self, turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
        let Some(toolchain) = self.latest_toolchain else {
            return Ok(());
        };
        let cached = self.toolchain.programs(toolchain).is_some();
        let warming = self.warming.is_warming(toolchain);
        if cached || warming {
            return Ok(());
        }
        self.warming = WarmState::ReadingToolchain { toolchain };
        let digests = vec![toolchain];
        turn.to(path::<Journal>(()))
            .ask(&ReadArtifacts { digests: digests.clone() }, &Fetching::Warm { toolchain, digests })?;

        Ok(())
    }

    /// Handles one batched artifact read for background toolchain pre-warming.
    pub(super) fn handle_warmed(
        &mut self,
        answered: Answered<ArtifactsRead>,
        toolchain: Digest,
        digests: Vec<Digest>,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        if !self.warming.is_warming(toolchain) {
            return Ok(());
        }
        if self.toolchain.programs(toolchain).is_some() {
            self.warming = WarmState::Idle;
            return Ok(());
        }
        let found = match unpack_batch(answered, digests, turn) {
            Ok(found) => found,
            Err(detail) => {
                turn.log(Level::Warn, format_args!("toolchain pre-warm read failed: {detail}"));
                self.warming = WarmState::Idle;
                return Ok(());
            }
        };

        match mem::take(&mut self.warming) {
            WarmState::Idle => Ok(()),
            WarmState::ReadingToolchain { toolchain } => {
                let Some((digest, artifact)) = found.into_iter().next() else {
                    return Ok(());
                };
                let wrong_digest = digest != toolchain;
                let wrong_kind = artifact.kind_id != KindId::of::<SabiToolchain>();
                if wrong_digest || wrong_kind {
                    turn.log(
                        Level::Warn,
                        format_args!("toolchain pre-warm artifact {toolchain} is not a SabiToolchain"),
                    );
                    return Ok(());
                }
                let Ok(named) = unpack::<SabiToolchain>(&artifact.payload) else {
                    turn.log(Level::Warn, format_args!("toolchain pre-warm artifact {toolchain} did not decode"));
                    return Ok(());
                };
                let unique: Vec<Digest> =
                    BTreeSet::from([named.analyse.digest(), named.emit.digest(), named.link.digest()])
                        .into_iter()
                        .collect();
                self.warming = WarmState::ReadingPrograms { toolchain, named };
                turn.to(path::<Journal>(()))
                    .ask(&ReadArtifacts { digests: unique.clone() }, &Fetching::Warm { toolchain, digests: unique })?;

                Ok(())
            }
            WarmState::ReadingPrograms { toolchain, named } => {
                let mut blobs = BTreeMap::new();
                for (digest, artifact) in found {
                    if artifact.kind_id != KindId::of::<Blob>() {
                        turn.log(Level::Warn, format_args!("toolchain pre-warm program {digest} is not a Blob"));
                        return Ok(());
                    }
                    let Ok(Blob(bytes)) = unpack::<Blob>(&artifact.payload) else {
                        turn.log(Level::Warn, format_args!("toolchain pre-warm program {digest} did not decode"));
                        return Ok(());
                    };
                    blobs.insert(digest, bytes);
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
