//! Prover-agnostic, policy-free per-`Ref<Tree>` Proof Ledger for Bloomery.
//!
//! Every proof claim is anchored to an immutable content-addressed [`Tree`](aethereal_bloomery_tree::Tree)
//! reference via [`ProofRecorded`] events in the journal. Neither this crate nor any view over it hardcodes
//! required checklists or crate tiers: deciders query [`TreeProofs`] for a tree and evaluate their own
//! requirements with [`TreeProofs::health`] or [`TreeProofs::satisfies`].

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod event;
mod health;
mod key;
mod ledger;

pub use event::{ProofClaim, ProofEvidence, ProofRecorded, ProofVerdict};
pub use health::{ProofEntry, ProofHealth, ProofSatisfaction, TreeProofs};
pub use key::{CrateRoot, ProofKey, ProofKind, ProofScope, ProverKind};
pub use ledger::ProofLedger;
