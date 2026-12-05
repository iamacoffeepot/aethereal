//! A view's runner as it folds the log: only what its view subscribes to, in batches, reading what an entry cites, and
//! answering queries asked of it directly or through the root.

use super::*;

/// The settings of a root whose views fold at most `batch` entries at once.
fn batched(batch: u32) -> ReactorSettings {
    ReactorSettings { view_catchup_batch_size: batch, ..ReactorSettings::default() }
}

#[test]
fn a_view_folds_only_what_it_subscribes_to_in_batches_and_answers_directly_and_through_the_root() -> Result<(), Unheard>
{
    // Catches a runner that hands its view entries of kinds it does not fold, crosses into the view for a page with
    // nothing to fold, folds a page larger than its batch at once, or answers from another state than it folded.
    let mut harness = over(&Arc::new(Memory::default()), batched(2))?;
    let views = views_one();
    deploy(&mut harness, &Deployment::default().view(SUM, &views))?;

    seed(&mut harness, &[Ping { value: 1 }, Ping { value: 2 }, Ping { value: 3 }])?;
    assert_eq!(total(&mut harness)?, Some(0));
    let mut batch = Batch::new();
    for by in 1..=5 {
        assert_eq!(batch.event(&Bump { by }, Cause::Seed), Ok(()));
    }
    commit(&mut harness, &batch)?;
    let jobs = settle(&mut harness);

    assert!(!jobs.contains(&KindId::of::<CompileViewBundle>()), "{jobs:?}");
    assert_eq!(total(&mut harness)?, Some(15));
    assert_eq!(ask_direct::<Total, Totalled>(&mut harness, SUM, &Total)?.map(|totalled| totalled.total), Some(15));

    Ok(())
}

#[test]
fn a_fold_that_reads_what_an_entry_cites_is_resumed_with_it() -> Result<(), Unheard> {
    // Catches a fold suspended at its read that is never resumed, resumed without what it read, or let go.
    let mut harness = fresh()?;
    let views = views_one();
    deploy(&mut harness, &Deployment::default().view(Tally::NAME, &views))?;

    commit(&mut harness, &posting(&[2, 3]))?;
    let jobs = settle(&mut harness);

    assert!(!jobs.contains(&KindId::of::<CompileViewBundle>()), "{jobs:?}");
    assert_eq!(ask::<Totals, Totaled>(&mut harness, Tally::NAME, &Totals)?, Some(Totaled { total: 5, posts: 1 }));

    Ok(())
}

#[test]
fn a_view_not_deployed_answers_not_deployed() -> Result<(), Unheard> {
    // Catches a root that holds a query for a view no deployment names, which nothing would ever answer, once its
    // replay of an empty log is done, or that answers it as a view that failed.
    let mut harness = fresh()?;

    let asked = asking(&mut harness, SUM, &Total)?;

    assert_eq!(queried(&mut harness, asked)?, ViewQueried::NotDeployed);

    Ok(())
}
