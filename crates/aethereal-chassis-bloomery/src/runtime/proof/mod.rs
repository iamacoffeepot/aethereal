//! [`ProofTools`]: Bloomery's `record_proof` and `query_proofs` tools served over `Journal`, `ProofView`, and
//! `BranchView`.
//!
//! `record_proof` validates that at least one [`ProofClaim`](aethereal_bloomery_proof::ProofClaim) is provided,
//! appends an immutable [`ProofRecorded`] event to `Journal`, each in its turn on the actor's [`Lane`], and answers the
//! committed [`Seq`](aethereal_bloomery_journal::Seq). `query_proofs` queries `ProofView` for a content-addressed
//! `Ref<Tree>` (or resolves a typed [`HeadRef`] through `BranchView` first) and evaluates
//! [`TreeProofs::satisfies`](aethereal_bloomery_proof::TreeProofs::satisfies) when `required` keys are supplied.

#[cfg(test)]
mod tests;

use crate::runtime::asked::Asked;
use aethereal_actor::{Answered, Anywhere, Beginning, Fault, Held, Reply, Turn, actor, path};
use aethereal_bloomery_journal::{Advanced, Appended, Batch, Cause, HeadRef, Journal, Landed, Lane, Listen, Ref};
use aethereal_bloomery_proof::{ProofKey, ProofRecorded};
use aethereal_bloomery_reactor::{QueryView, Reactors, View, ViewQueried, to_bare};
use aethereal_bloomery_tree::Tree;
use aethereal_bloomery_views::{BranchQuery, BranchView, ProofQuery, ProofView};
pub use aethereal_bloomery_views::{
    ProofCommitted, ProofQueryOutput, ProofRequirementCheck, ProofTarget, QueryProofs, RecordProof,
};
use aethereal_data::{Bound, Plain, Str, text, to_bytes};
use aethereal_tools::{Called, tools};
use std::collections::BTreeMap;

/// Maximum input bytes decoded for a proof tool call.
const INPUT_BYTES: usize = 1 << 20;

/// Configuration for [`ProofTools`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.proof_tools.config")]
pub struct ProofToolsConfig;

/// Ask context for `Journal::Append` from `record_proof`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.proof_tools.appending")]
pub struct Appending;

/// Ask context for `Reactors::QueryView` from `query_proofs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.proof_tools.querying")]
pub enum Querying {
    /// Querying `BranchView` to resolve a [`HeadRef`] to its tip `Ref<Tree>`.
    Branch { call: u64 },
    /// Querying `ProofView` for a resolved `Ref<Tree>`.
    Proofs { call: u64 },
}

/// In-flight call state held by [`ProofTools`].
#[derive(Bound)]
enum Pending {
    ResolvingHead { held: Held<Called>, head: HeadRef, required: Vec<ProofKey> },
    QueryingProofs { held: Held<Called>, required: Vec<ProofKey> },
}

/// Companion [`Toolbox`](aethereal_tools::Toolbox) worker serving `record_proof` and `query_proofs` over `Journal`
/// and `Reactors` (`ProofView` and `BranchView`).
#[derive(Bound)]
#[kind(name = "bloomery.proof_tools")]
pub struct ProofTools {
    calls: BTreeMap<u64, Pending>,
    next: u64,
    /// The proofs on their way into the journal, each with the call it answers once it lands.
    lane: Lane<Held<Called>>,
}

#[tools(host, async)]
#[actor(parent = Anywhere, depends(Journal, Reactors))]
impl ProofTools {
    fn begin(_: ProofToolsConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<Journal>(())).send(&Listen)?;

        Ok(Self { calls: BTreeMap::new(), next: 0, lane: Lane::default() })
    }

    #[tell]
    fn advanced(&mut self, Advanced { head }: Advanced) -> Result<(), Fault> {
        self.lane.advanced(head);

        Ok(())
    }

    #[answer]
    fn appended(
        &mut self,
        (answered, Appending): (Answered<Appended>, Appending),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let appended = match answered {
            Answered::Yes(appended) => appended,
            Answered::No(_) => Appended::Failed,
        };
        match self.lane.landed(appended) {
            Landed::Committed { commit: held, first } => {
                let called = Called::output(turn, to_bytes(&ProofCommitted { seq: first })?);
                turn.answer(held, &called)?;
            }
            Landed::Refused { commit: held, appended } => {
                let why = text!("the journal did not append ProofRecorded: {appended:?}");
                turn.answer(held, &Called::Refused(why))?;
            }
            Landed::Retried | Landed::Unasked => {}
        }

        self.pump(turn)
    }

    #[answer]
    fn queried(
        &mut self,
        (answered, querying): (Answered<ViewQueried>, Querying),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match querying {
            Querying::Branch { call } => self.handle_branch_answer(call, answered, turn),
            Querying::Proofs { call } => self.handle_proofs_answer(call, answered, turn),
        }
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn record_proof(&mut self, input: RecordProof, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        if input.claims.is_empty() {
            return Ok(Reply::Now(Called::Refused(Str::from_static("record_proof requires at least one proof claim"))));
        }

        let batch_bytes = match build_record_batch(input) {
            Ok(bytes) => bytes,
            Err(why) => return Ok(Reply::Now(Called::Refused(why))),
        };
        let Ok(batch) = turn.put(batch_bytes) else {
            return Ok(Reply::Now(Called::Refused(Str::from_static(
                "the engine had no room to hold the ProofRecorded batch",
            ))));
        };

        let (held, later) = turn.hold();
        self.lane.push(batch, held);
        self.pump(turn)?;

        Ok(Reply::Later(later))
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn query_proofs(&mut self, input: QueryProofs, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let QueryProofs { target, required } = input;
        match target {
            ProofTarget::Tree(tree) => self.ask_proof_view(tree, required, turn),
            ProofTarget::Head(head) => self.ask_branch_view(head, required, turn),
        }
    }
}

impl ProofTools {
    fn next_call(&mut self) -> u64 {
        let call = self.next;
        self.next += 1;

        call
    }

    /// Sends the lane's next append, when one waits and none is out.
    fn pump(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(append) = self.lane.next_append() else {
            return Ok(());
        };
        turn.to(path::<Journal>(())).ask(&append, &Appending)?;

        Ok(())
    }

    fn ask_proof_view(
        &mut self,
        tree: Ref<Tree>,
        required: Vec<ProofKey>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let query_bytes = to_bare(&ProofQuery::ForTree(tree))?;
        let Ok(query) = turn.put(query_bytes) else {
            return Ok(Reply::Now(Called::Refused(Str::from_static(
                "the engine had no room to hold the ProofView query",
            ))));
        };

        let call = self.next_call();
        let (held, later) = turn.hold();
        let request = QueryView { view: ProofView::NAME, query };
        turn.to(path::<Reactors>(())).ask(&request, &Querying::Proofs { call })?;
        self.calls.insert(call, Pending::QueryingProofs { held, required });

        Ok(Reply::Later(later))
    }

    fn ask_branch_view(
        &mut self,
        head: HeadRef,
        required: Vec<ProofKey>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let query_bytes = to_bare(&BranchQuery::All)?;
        let Ok(query) = turn.put(query_bytes) else {
            return Ok(Reply::Now(Called::Refused(Str::from_static(
                "the engine had no room to hold the BranchView query",
            ))));
        };

        let call = self.next_call();
        let (held, later) = turn.hold();
        let request = QueryView { view: BranchView::NAME, query };
        turn.to(path::<Reactors>(())).ask(&request, &Querying::Branch { call })?;
        self.calls.insert(call, Pending::ResolvingHead { held, head, required });

        Ok(Reply::Later(later))
    }

    fn handle_branch_answer(
        &mut self,
        call: u64,
        answered: Answered<ViewQueried>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let (held, head, required) = match self.calls.remove(&call) {
            Some(Pending::ResolvingHead { held, head, required }) => (held, head, required),
            Some(other) => {
                self.calls.insert(call, other);
                return Ok(());
            }
            None => return Ok(()),
        };

        let snapshot = match turn.view_answer::<BranchView>(answered) {
            Ok(snapshot) => snapshot,
            Err(why) => {
                turn.answer(held, &Called::Refused(why))?;
                return Ok(());
            }
        };

        let symbol = match head.to_symbol() {
            Ok(symbol) => symbol,
            Err(error) => {
                turn.answer(held, &Called::Refused(text!("invalid branch head `{head}`: {error}")))?;
                return Ok(());
            }
        };
        let found = snapshot.heads.iter().find(|entry| entry.head == symbol);
        let Some(branch) = found else {
            turn.answer(held, &Called::Refused(text!("branch head `{head}` is not present in BranchView")))?;
            return Ok(());
        };

        let query_bytes = to_bare(&ProofQuery::ForTree(branch.tree))?;
        let Ok(query) = turn.put(query_bytes) else {
            turn.answer(
                held,
                &Called::Refused(Str::from_static("the engine had no room to hold the ProofView query")),
            )?;
            return Ok(());
        };
        let request = QueryView { view: ProofView::NAME, query };
        turn.to(path::<Reactors>(())).ask(&request, &Querying::Proofs { call })?;
        self.calls.insert(call, Pending::QueryingProofs { held, required });

        Ok(())
    }

    fn handle_proofs_answer(
        &mut self,
        call: u64,
        answered: Answered<ViewQueried>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let (held, required) = match self.calls.remove(&call) {
            Some(Pending::QueryingProofs { held, required }) => (held, required),
            Some(other) => {
                self.calls.insert(call, other);
                return Ok(());
            }
            None => return Ok(()),
        };

        let proofs = match turn.view_answer::<ProofView>(answered) {
            Ok(proofs) => proofs,
            Err(why) => {
                turn.answer(held, &Called::Refused(why))?;
                return Ok(());
            }
        };
        let check = if required.is_empty() {
            ProofRequirementCheck::NotRequested
        } else {
            ProofRequirementCheck::Checked(proofs.satisfies(&required))
        };
        let output = ProofQueryOutput { proofs, check };
        let called = Called::output(turn, to_bytes(&output)?);
        turn.answer(held, &called)?;

        Ok(())
    }
}

fn build_record_batch(input: RecordProof) -> Result<Vec<u8>, Str> {
    let event = ProofRecorded { tree: input.tree, claims: input.claims, evidence: input.evidence };
    let mut batch = Batch::new();
    batch.event(&event, Cause::Seed).map_err(|error| text!("could not stage ProofRecorded event: {error}"))?;

    to_bytes(&batch).map_err(|error| text!("could not encode ProofRecorded batch: {error}"))
}
