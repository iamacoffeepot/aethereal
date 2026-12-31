//! What the tests that read a branch through its mount share: `BranchView` deployed, a batch appended, and an answer
//! waited for.

use crate::runtime::ACTIVE_REACTORS;
use crate::runtime::release::bundled_views_wasm;
use crate::tests::Bench;
use aethereal_actor::{Actors, Answered};
use aethereal_bloomery_journal::{Append, Appended, Batch, Blob, Cause, GetHead, HeadIs, Journal, Seq};
use aethereal_bloomery_reactor::{QueryView, ReactorSet, Reactors, View, ViewQueried, ViewRef};
use aethereal_bloomery_views::{BranchQuery, BranchView};
use aethereal_data::{Decode, Kind, to_bytes};
use aethereal_substrate::harness::{Asked, Harness, Unheard};

/// Deploys the bundled `BranchView`, which the mount places a branch's head by, and waits until it answers.
pub fn deploy_branch_view(harness: &mut Harness<Bench>) -> Result<(), Unheard> {
    let mut batch = Batch::new();
    let bundle = batch.stage(&Blob(bundled_views_wasm().expect("the views are bundled").to_vec()))?;
    let mut reactors = ReactorSet::default();
    reactors.views.insert(BranchView::NAME, ViewRef { bundle, name: BranchView::NAME });
    let reactors = batch.stage(&reactors)?;
    batch.event(&ACTIVE_REACTORS.move_to(reactors).into_event(), Cause::Seed)?;
    append(harness, &batch)?;

    harness.wait_until(|harness| {
        harness.settle_blocking();
        let reactors = harness.root::<Reactors>();
        let query = harness.put(to_bytes(&BranchQuery::All)?)?;
        let asked = harness.ask(reactors, &QueryView { view: BranchView::NAME, query })?;
        let is_deployed = matches!(harness.answer(asked)?, Answered::Yes(ViewQueried::Answer { .. }));

        Ok(is_deployed.then_some(()))
    })
}

/// What `asked` is answered, every blocking turn it waits on run between the steps.
pub fn answer<K: Kind + Decode<Actors>>(harness: &mut Harness<Bench>, asked: Asked<K>) -> Result<K, Unheard> {
    harness.wait_until(|harness| {
        harness.settle_blocking();

        Ok(harness.is_answered(&asked).then_some(()))
    })?;
    let Answered::Yes(answer) = harness.answer(asked)? else {
        panic!("{} is answered", K::NAME);
    };

    Ok(answer)
}

/// The log's head.
pub fn head(harness: &mut Harness<Bench>) -> Result<Seq, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &GetHead)?;

    Ok(answer::<HeadIs>(harness, asked)?.head)
}

/// Appends `batch` at the log's head.
pub fn append(harness: &mut Harness<Bench>, batch: &Batch) -> Result<(), Unheard> {
    let journal = harness.root::<Journal>();
    let expect_head = head(harness)?;
    let batch = harness.put(to_bytes(batch)?)?;
    let asked = harness.ask(journal, &Append { expect_head, batch })?;
    let appended = answer::<Appended>(harness, asked)?;
    assert!(matches!(appended, Appended::Committed { .. }), "the test's batch is appended: {appended:?}");

    Ok(())
}
