//! What actors mint as scopes, and what a holder's scopes hold apart and drop.

use super::{ScopedTables, ToolScope};
use crate::{Call, Called, Offered, Output, ToolSheet, Tooling};
use aethereal_actor::{Answered, Beginning, Fault, ProtocolRef, Turn, actor};
use aethereal_data::{Budget, FixedStr, Json, Plain, Str, fixed, text};
use aethereal_substrate::Engine;
use aethereal_substrate::harness::{Askable, Bench, Harness, Unheard};
use std::num::NonZeroUsize;

/// The name every test minter mints its first scope with, as it begins.
const FIRST: FixedStr<32> = fixed!("one");
/// The name of a test minter's second scope.
const SECOND: FixedStr<32> = fixed!("two");

/// What a minter is made from: nothing.
#[derive(Debug, Plain)]
#[kind(name = "aether.test.tools.minter_config")]
struct MinterConfig;

/// Asks a minter for its scope named `name`.
#[derive(Debug, Plain)]
#[kind(name = "aether.test.tools.mint")]
struct Mint {
    name: FixedStr<32>,
}

/// An actor that mints scopes: its scope named [`FIRST`] as it begins, and any other when asked.
#[derive(Debug, Plain)]
#[kind(name = "aether.test.tools.minter")]
struct Minter {
    first: ToolScope,
}

#[actor]
impl Minter {
    fn begin(_: MinterConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self { first: ToolScope::beginning(turn, FIRST) })
    }

    #[request]
    fn mint(&mut self, mint: Mint, turn: &mut Turn<'_, Self>) -> Result<ToolScope, Fault> {
        Ok(ToolScope::of(turn, mint.name))
    }
}

/// Another actor type that mints scopes as [`Minter`] does.
#[derive(Debug, Plain)]
#[kind(name = "aether.test.tools.other_minter")]
struct OtherMinter {
    first: ToolScope,
}

#[actor]
impl OtherMinter {
    fn begin(_: MinterConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self { first: ToolScope::beginning(turn, FIRST) })
    }

    #[request]
    fn mint(&mut self, mint: Mint, turn: &mut Turn<'_, Self>) -> Result<ToolScope, Fault> {
        Ok(ToolScope::of(turn, mint.name))
    }

    #[request]
    fn call(&mut self, _: Call) -> Result<Called, Fault> {
        Ok(Called::Refused(text!("never asked")))
    }
}

/// A harness over an engine of both minters.
fn minters() -> Result<Harness<Bench>, Unheard> {
    let setup = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 20, 0).with_cycle::<()>();
    let engine = setup.add_root::<Minter>(&(), MinterConfig)?.add_root::<OtherMinter>(&(), MinterConfig)?.ready();

    Harness::bare(engine)
}

/// The scope named `name` that `minter` mints.
fn minted<R: Askable<Mint, Answer = ToolScope>>(
    harness: &mut Harness<Bench>,
    minter: R,
    name: FixedStr<32>,
) -> Result<ToolScope, Unheard> {
    let asked = harness.ask(minter, &Mint { name })?;
    let Answered::Yes(scope) = harness.answer(asked)? else {
        panic!("the minter answers");
    };

    Ok(scope)
}

/// The scopes `Minter` mints named [`FIRST`] and [`SECOND`], the one `OtherMinter` mints named [`FIRST`],
/// and two distinct workers to name in offers.
struct Minted {
    one: ToolScope,
    two: ToolScope,
    other: ToolScope,
    worker: ProtocolRef<Tooling>,
    second: ProtocolRef<Tooling>,
}

/// What [`Minted`] holds, as each minter mints it.
fn scopes() -> Result<Minted, Unheard> {
    let mut harness = minters()?;
    let (minter, other_minter) = (harness.root::<Minter>(), harness.root::<OtherMinter>());
    let one = minted(&mut harness, minter, FIRST)?;
    let two = minted(&mut harness, minter, SECOND)?;
    let other = minted(&mut harness, other_minter, FIRST)?;
    let second = other_minter.protocol::<Tooling>();

    Ok(Minted { one, two, other, worker: harness.protocol::<Tooling>(), second })
}

/// The sheet of a tool `name` that takes any object and answers JSON.
fn sheet(name: &'static str) -> ToolSheet {
    let Ok(schema) = Json::parse("{\"type\":\"object\"}", &mut Budget::new(1024)) else {
        panic!("the schema is JSON");
    };

    ToolSheet::raw_json(Str::from_static(name), text!("Takes JSON."), schema, Output::Json)
}

/// The names of the tools `scope` holds in `tables`: none when it holds none.
fn names(tables: &ScopedTables, scope: ToolScope) -> Option<Vec<Str>> {
    let table = tables.table(scope)?;

    Some(table.sheets().into_iter().map(|sheet| sheet.name).collect())
}

#[test]
fn a_scope_is_its_minter_s_type_and_name_and_two_types_never_share_one() -> Result<(), Unheard> {
    // Catches a scope minted from its name alone, with which two actor types that picked the same name would
    // share a table, and a scope minted as an actor begins that is not the one its turns mint.
    let mut harness = minters()?;
    let (minter, other) = (harness.root::<Minter>(), harness.root::<OtherMinter>());
    let begun = harness.state(minter)?.first;
    let other_begun = harness.state(other)?.first;

    assert_eq!(minted(&mut harness, minter, FIRST)?, begun);
    assert_eq!(minted(&mut harness, other, FIRST)?, other_begun);
    assert_ne!(begun, other_begun);
    assert_eq!((begun.name(), other_begun.name()), ("one", "one"));
    assert_ne!(minted(&mut harness, minter, SECOND)?, begun);
    Ok(())
}

#[test]
fn two_types_scopes_of_one_name_hold_their_own_tools() -> Result<(), Unheard> {
    // Catches scopes keyed by their name alone, so that one actor type's offer is listed in another's scope.
    let Minted { one, other, worker, .. } = scopes()?;
    let mut tables = ScopedTables::new();

    assert_eq!(tables.take(one, vec![sheet("say")], worker, 8), Offered::Yes);
    assert_eq!(tables.take(other, vec![sheet("say"), sheet("other")], worker, 8), Offered::Yes);

    assert_eq!(names(&tables, one), Some(vec![text!("say")]));
    assert_eq!(names(&tables, other), Some(vec![text!("other"), text!("say")]));
    assert_eq!(tables.tool_count(), 3);
    Ok(())
}

#[test]
fn a_scope_is_kept_only_while_it_holds_a_tool() -> Result<(), Unheard> {
    // Catches an entry made for an offer refused or of no tools, and one kept as its last tool is withdrawn or its
    // worker ends, with which the scopes would grow past what `most_tools` bounds.
    let Minted { one, two, worker, .. } = scopes()?;
    let mut tables = ScopedTables::new();

    assert_eq!(tables.take(one, vec![sheet("a"), sheet("b")], worker, 1), Offered::Full);
    assert_eq!(tables.take(two, Vec::new(), worker, 8), Offered::Yes);
    assert_eq!((names(&tables, one), names(&tables, two)), (None, None));

    assert_eq!(tables.take(one, vec![sheet("a"), sheet("b")], worker, 8), Offered::Yes);
    assert_eq!(tables.take(two, vec![sheet("a")], worker, 8), Offered::Yes);
    tables.withdraw(one, "a", worker);
    assert_eq!(names(&tables, one), Some(vec![text!("b")]));
    tables.withdraw(one, "b", worker);
    assert_eq!(names(&tables, one), None);
    assert_eq!(names(&tables, two), Some(vec![text!("a")]));

    tables.ended(worker.erase());

    assert_eq!(names(&tables, two), None);
    assert_eq!(tables.tool_count(), 0);
    Ok(())
}

#[test]
fn replace_updates_one_scope_atomically_and_prunes_when_emptied() -> Result<(), Unheard> {
    // Catches a scoped replacement leaking across scopes, dropping another worker's tools, failing to preserve prior
    // tools on refusal, or leaving an empty scope behind after withdrawing all tools.
    let Minted { one, two, worker, second, .. } = scopes()?;
    let mut tables = ScopedTables::new();

    assert_eq!(tables.take(one, vec![sheet("a"), sheet("b")], worker, 8), Offered::Yes);
    assert_eq!(tables.take(one, vec![sheet("peer")], second, 8), Offered::Yes);
    assert_eq!(tables.take(two, vec![sheet("stay")], worker, 8), Offered::Yes);

    assert_eq!(tables.replace(one, vec![sheet("a"), sheet("c")], worker, 3), Offered::Yes);
    assert_eq!(names(&tables, one), Some(vec![text!("a"), text!("c"), text!("peer")]));
    assert_eq!(names(&tables, two), Some(vec![text!("stay")]));

    assert_eq!(tables.replace(one, vec![sheet("peer")], worker, 8), Offered::Taken);
    assert_eq!(tables.replace(one, vec![sheet("a"), sheet("c"), sheet("d")], worker, 3), Offered::Full);
    assert_eq!(tables.replace(one, vec![sheet("bad name")], worker, 8), Offered::BadName);
    assert_eq!(names(&tables, one), Some(vec![text!("a"), text!("c"), text!("peer")]));

    assert_eq!(tables.replace(one, Vec::new(), worker, 8), Offered::Yes);
    assert_eq!(names(&tables, one), Some(vec![text!("peer")]));
    assert_eq!(tables.replace(one, Vec::new(), second, 8), Offered::Yes);
    assert_eq!(names(&tables, one), None);
    assert_eq!(names(&tables, two), Some(vec![text!("stay")]));

    assert_eq!(tables.replace(one, vec![sheet("bad name")], worker, 8), Offered::BadName);
    assert_eq!(names(&tables, one), None);

    Ok(())
}
