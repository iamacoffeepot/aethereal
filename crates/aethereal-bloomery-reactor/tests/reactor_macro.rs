//! Integration tests for `#[view]` and `#[reactor]` doc extraction, tuple normalization, and `crate = ...` overrides.

use aethereal_bloomery_journal::{Cause, Citations, Entry, Journaled, Seq};
use aethereal_bloomery_reactor::{
    Event, Reactor, ReactorManifest, ReactorRun, ReactorStep, View, ViewFoldStep, ViewManifest, ViewQueryReply,
    ViewRun, from_bare, reactor, reactors, to_bare, view, views,
};
use aethereal_data::{Encode, Kind, KindId, Migrate, Plain, Writer};

/// Sample domain event incremented by the view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "test.reactor_macro.ping")]
struct Ping {
    amount: u32,
}

/// Sample domain event emitted by the reactors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.reactor_macro.pong")]
struct Pong {
    total: u32,
}

/// Query asking for the accumulated count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.reactor_macro.ask_count")]
struct AskCount;

/// Answer carrying the accumulated count.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "test.reactor_macro.count_answer")]
struct CountAnswer {
    total: u32,
}

const VIEW_CONST_DOC: &str = "View documentation from a constant expression.";
const REACTOR_CONST_DOC: &str = "Reactor documentation from a constant expression.";

mod custom_reactor_crate {
    pub use aethereal_bloomery_reactor::*;
}

#[derive(Default)]
struct CounterView {
    total: u32,
}

/// Counts incoming ping amounts
/// across folded entries.
///
/// Answers with the running sum.
#[view(name = "counter", query = AskCount, answer = CountAnswer)]
impl CounterView {
    #[on]
    fn on_ping(&mut self, ping: Ping) -> Result<(), FaultError> {
        self.total = self.total.saturating_add(ping.amount);

        Ok(())
    }

    #[query]
    fn answer(&self, _: &AskCount) -> Result<CountAnswer, FaultError> {
        Ok(CountAnswer { total: self.total })
    }
}

#[derive(Default)]
struct ConstDocView;

#[view(
    name = "const-doc-view",
    query = AskCount,
    answer = CountAnswer,
    doc = VIEW_CONST_DOC,
    crate = custom_reactor_crate,
)]
impl ConstDocView {
    #[query]
    fn answer(&self, _: &AskCount) -> Result<CountAnswer, FaultError> {
        Ok(CountAnswer { total: 0 })
    }
}

#[derive(Default)]
struct BareSingleReactor;

/// Reacts to pings by querying a single view
/// and emitting one event.
#[reactor(name = "bare-single", reads = CounterView, emits = Event<Pong>)]
impl BareSingleReactor {
    #[on]
    async fn on_ping(
        &self,
        ping: Ping,
        env: &mut ReactorEnv<<Self as Reactor>::Reads, <Self as Reactor>::Emits>,
    ) -> Result<(), FaultError> {
        env.emit(&Pong { total: ping.amount })?;

        Ok(())
    }
}

#[derive(Default)]
struct ParenSingleReactor;

#[reactor(
    name = "paren-single",
    reads = (CounterView),
    emits = (Event<Pong>),
    doc = REACTOR_CONST_DOC,
    crate = custom_reactor_crate,
)]
impl ParenSingleReactor {
    #[on]
    async fn on_ping(
        &self,
        ping: Ping,
        env: &mut ReactorEnv<<Self as Reactor>::Reads, <Self as Reactor>::Emits>,
    ) -> Result<(), FaultError> {
        env.emit(&Pong { total: ping.amount })?;

        Ok(())
    }
}

views!(CounterView, ConstDocView);
reactors!(BareSingleReactor, ParenSingleReactor);

fn ping_entry(amount: u32) -> Entry {
    let ping = Ping { amount };
    let mut citations = Vec::new();
    let mut out = Writer::<Journaled>::new(Citations::new(&mut citations));
    let Ok(()) = ping.encode(&mut out) else {
        panic!("ping encodes");
    };

    Entry {
        seq: Seq::new(1),
        kind_key: Ping::KEY,
        kind_id: KindId::of::<Ping>(),
        cause: Cause::Seed,
        recorded_at_millis: 0,
        payload: out.into_bytes(),
        citations,
    }
}

#[test]
fn view_macro_extracts_doc_comments_and_supports_const_doc_and_crate_override() {
    // Catches missing `///` fallback on `#[view]`, doc normalization drift, or `doc = CONST` / `crate = ...` failures.
    assert_eq!(
        CounterView::DOC,
        "Counts incoming ping amounts across folded entries.\n\nAnswers with the running sum."
    );
    assert_eq!(ConstDocView::DOC, VIEW_CONST_DOC);

    let manifest = ViewManifest::of::<CounterView>();
    assert_eq!(manifest.doc.as_str(), CounterView::DOC);

    let mut run = ViewRun::new::<CounterView>();
    let step = run.fold_batch(vec![ping_entry(7)]);
    assert!(matches!(step, ViewFoldStep::Done));

    let Ok(query_bytes) = to_bare(&AskCount) else {
        panic!("query encodes");
    };
    let ViewQueryReply::Answer { payload: answer_bytes, .. } = run.query(&query_bytes) else {
        panic!("view answers query");
    };
    let Ok(answer) = from_bare::<CountAnswer>(&answer_bytes) else {
        panic!("answer decodes");
    };
    assert_eq!(answer, CountAnswer { total: 7 });
}

#[test]
fn reactor_macro_extracts_docs_and_normalizes_single_reads_and_emits() {
    // Catches the 1-tuple trailing-comma trap on `reads` and `emits`, plus `///` and const `doc` extraction.
    assert_eq!(BareSingleReactor::DOC, "Reacts to pings by querying a single view and emitting one event.");
    assert_eq!(ParenSingleReactor::DOC, REACTOR_CONST_DOC);

    let bare_manifest = ReactorManifest::of::<BareSingleReactor>();
    assert_eq!(bare_manifest.reads, vec![CounterView::NAME]);
    assert_eq!(bare_manifest.emits.len(), 1);
    assert_eq!(bare_manifest.doc.as_str(), BareSingleReactor::DOC);

    let paren_manifest = ReactorManifest::of::<ParenSingleReactor>();
    assert_eq!(paren_manifest.reads, vec![CounterView::NAME]);
    assert_eq!(paren_manifest.emits.len(), 1);
    assert_eq!(paren_manifest.doc.as_str(), REACTOR_CONST_DOC);

    let mut run = ReactorRun::new();
    let ReactorStep::Done { batch } = run.start::<BareSingleReactor>(ping_entry(9)) else {
        panic!("reactor finishes without suspending");
    };
    assert_eq!(batch.events().len(), 1);
    assert_eq!(batch.events()[0].kind_key(), Pong::KEY);
}
