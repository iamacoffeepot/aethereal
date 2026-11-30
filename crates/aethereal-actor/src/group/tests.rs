//! The group's tests: what a group drops of a type it replaces.

use super::*;
use crate::{AnsweredWith, Handler, Spawner, StateSchema};
use aethereal_data::{Keyed, Kind, Plain};

/// Mail both versions handle, answering it with the same kind.
#[derive(Plain)]
#[kind(name = "aether.test.kept")]
struct Kept;

/// Mail the first version handles and the second does not.
#[derive(Plain)]
#[kind(name = "aether.test.gone")]
struct Gone;

/// Mail both versions handle, the second answering it with another kind.
#[derive(Plain)]
#[kind(name = "aether.test.reanswered")]
struct Reanswered;

/// Mail the first version is told and the second answers.
#[derive(Plain)]
#[kind(name = "aether.test.now_answered")]
struct NowAnswered;

/// Mail the first version answers and the second is told.
#[derive(Plain)]
#[kind(name = "aether.test.now_told")]
struct NowTold;

/// Mail only the second version handles.
#[derive(Plain)]
#[kind(name = "aether.test.fresh")]
struct Fresh;

/// One answer.
#[derive(Plain)]
#[kind(name = "aether.test.first_answer")]
struct FirstAnswer;

/// Another answer.
#[derive(Plain)]
#[kind(name = "aether.test.second_answer")]
struct SecondAnswer;

/// The first answer, as a handler answers with it.
const FIRST: AnsweredWith = AnsweredWith::kind(KindId::of::<FirstAnswer>());

/// The second answer, as a handler answers with it.
const SECOND: AnsweredWith = AnsweredWith::kind(KindId::of::<SecondAnswer>());

/// Nothing, as a tell's handler answers with it.
const TOLD: AnsweredWith = AnsweredWith::NOTHING;

/// A type's first version, in the order its handlers are declared.
static OLD: Declared = declared(&[
    Handler::answering(KindId::of::<Kept>(), FIRST),
    Handler::answering(KindId::of::<Gone>(), TOLD),
    Handler::answering(KindId::of::<Reanswered>(), FIRST),
    Handler::answering(KindId::of::<NowAnswered>(), TOLD),
    Handler::answering(KindId::of::<NowTold>(), FIRST),
    Handler::new(Role::Ended),
]);

/// The same type's second version.
static NEW: Declared = declared(&[
    Handler::answering(KindId::of::<Kept>(), FIRST),
    Handler::answering(KindId::of::<Reanswered>(), SECOND),
    Handler::answering(KindId::of::<NowAnswered>(), FIRST),
    Handler::answering(KindId::of::<NowTold>(), TOLD),
    Handler::answering(KindId::of::<Fresh>(), TOLD),
    Handler::new(Role::Others),
]);

/// A declaration of the kept kind's type that handles `handlers`.
const fn declared(handlers: &'static [Handler]) -> Declared {
    let id = KindId::of::<Kept>();

    Declared::new(Kept::NAME, id, StateSchema::of::<Kept>(), id, Keyed::Singleton, Spawner::Anyone, &[], &[], handlers)
}

#[test]
fn a_group_drops_each_kind_its_new_code_no_longer_handles_or_answers_with_a_kind_the_old_did_not() {
    // Catches a kind the new code no longer handles kept, as a fallback that takes it would make it look; a kind the
    // new code answers with another kind, or answers where the old was told, kept, so a reference proven for the old
    // answer would be handed another; a kind the new code is told where the old answered dropped, though it answers
    // with nothing the old did not; and what is not mail of a kind, as an ending, read as a kind dropped.
    let dropped: Vec<KindId> = drops(&OLD, &NEW).collect();

    let expected = [KindId::of::<Gone>(), KindId::of::<Reanswered>(), KindId::of::<NowAnswered>()];
    assert_eq!(dropped, expected);
}
