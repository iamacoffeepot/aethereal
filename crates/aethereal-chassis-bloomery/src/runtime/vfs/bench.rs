//! What the tests that read a branch through its mount share: `BranchView` deployed, a batch appended, and an answer
//! waited for.

use crate::runtime::ACTIVE_REACTORS;
use crate::runtime::release::bundled_views_wasm;
use crate::tests::Bench;
use aethereal_actor::{Actors, Answered};
use aethereal_bloomery_journal::harness::commit;
use aethereal_bloomery_journal::{Batch, Blob, Cause};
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
    commit(harness, &batch)?;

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
