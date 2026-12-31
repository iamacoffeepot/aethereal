//! The root's tables: what each caller sees, what `most_tools` bounds, and what a worker's end takes with it. What
//! crosses HTTP is tested over it, in the headless chassis's tests.

use super::Mcp;
use crate::McpSettings;
use aethereal_actor::{ActorRef, Answered, Fault, ProtocolRef, Turn, actor};
use aethereal_data::{FixedStr, Plain, Schema, SchemaNodes, Str, fixed, text};
use aethereal_substrate::Engine;
use aethereal_substrate::harness::{Bench, Harness, Unheard};
use aethereal_tools::{
    Call, Called, Caller, Offer, OfferScoped, Offered, Output, ReplaceOffer, ReplaceOfferScoped, ToolScope, ToolSheet,
    Tooling, Withdraw, WithdrawScoped,
};
use std::num::NonZeroUsize;

/// What the test's tools read.
#[derive(Debug, Plain)]
#[kind(name = "aether.test.mcp.say")]
struct Say {
    text: Str,
}

/// What a worker that quits is made from: nothing.
#[derive(Debug, Plain)]
#[kind(name = "aether.test.mcp.quitter_config")]
struct QuitterConfig;

/// Asks a [`Quitter`] for its scope named `name`.
#[derive(Debug, Plain)]
#[kind(name = "aether.test.mcp.mint")]
struct Mint {
    name: FixedStr<32>,
}

/// A worker that mints scopes of its own when asked, and ends when told to.
#[derive(Debug, Plain)]
#[kind(name = "aether.test.mcp.quitter")]
struct Quitter;

/// Tells a [`Quitter`] to end.
#[derive(Debug, Plain)]
#[kind(name = "aether.test.mcp.quit")]
struct Quit;

#[actor]
impl Quitter {
    fn begin(_: QuitterConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn call(&mut self, _: Call) -> Result<Called, Fault> {
        Ok(Called::Refused(text!("never asked")))
    }

    #[request]
    fn mint(&mut self, mint: Mint, turn: &mut Turn<'_, Self>) -> Result<ToolScope, Fault> {
        Ok(ToolScope::of(turn, mint.name))
    }

    #[tell]
    fn quit(&mut self, _: Quit, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }
}

/// The sheet of a tool `name` that reads `Say` and answers `Say`.
fn sheet(name: &'static str) -> ToolSheet {
    ToolSheet::json::<Say>(Str::from_static(name), text!("Says."), Output::Value(SchemaNodes::of(&Say::SHAPE)))
}

/// A harness over an engine of `Mcp` of `settings` and a worker that quits, and the root.
fn held(settings: McpSettings) -> Result<(Harness<Bench>, ActorRef<Mcp>), Unheard> {
    let setup = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 20, 0).with_cycle::<()>();
    let engine = setup.add_root::<Mcp>(&(), settings)?.add_root::<Quitter>(&(), QuitterConfig)?.ready();
    let mut harness = Harness::bare(engine)?;
    let mcp = harness.root::<Mcp>();

    Ok((harness, mcp))
}

/// The scope named `name` of the harness's [`Quitter`], as it mints it.
fn scope(harness: &mut Harness<Bench>, name: FixedStr<32>) -> Result<ToolScope, Unheard> {
    let quitter = harness.root::<Quitter>();
    let minting = harness.ask(quitter, &Mint { name })?;
    let Answered::Yes(scope) = harness.answer(minting)? else {
        panic!("a scope is minted");
    };

    Ok(scope)
}

/// What `mcp` answered the offer of `tools` by `worker` to `scope`.
fn offer_scoped(
    harness: &mut Harness<Bench>,
    mcp: ActorRef<Mcp>,
    scope: ToolScope,
    tools: Vec<ToolSheet>,
    worker: ProtocolRef<Tooling>,
) -> Result<Answered<Offered>, Unheard> {
    let offering = harness.ask(mcp, &OfferScoped { scope, tools, worker })?;

    harness.answer(offering)
}

/// What `mcp` answered the offer of `tools` by `worker` to its global table.
fn offer(
    harness: &mut Harness<Bench>,
    mcp: ActorRef<Mcp>,
    tools: Vec<ToolSheet>,
    worker: ProtocolRef<Tooling>,
) -> Result<Answered<Offered>, Unheard> {
    let offering = harness.ask(mcp, &Offer { tools, worker })?;

    harness.answer(offering)
}

/// What `mcp` answered replacing `worker`'s tools in its global table with `tools`.
fn replace_offer(
    harness: &mut Harness<Bench>,
    mcp: ActorRef<Mcp>,
    tools: Vec<ToolSheet>,
    worker: ProtocolRef<Tooling>,
) -> Result<Answered<Offered>, Unheard> {
    let replacing = harness.ask(mcp, &ReplaceOffer { tools, worker })?;

    harness.answer(replacing)
}

/// What `mcp` answered replacing `worker`'s tools in `scope` with `tools`.
fn replace_offer_scoped(
    harness: &mut Harness<Bench>,
    mcp: ActorRef<Mcp>,
    scope: ToolScope,
    tools: Vec<ToolSheet>,
    worker: ProtocolRef<Tooling>,
) -> Result<Answered<Offered>, Unheard> {
    let replacing = harness.ask(mcp, &ReplaceOfferScoped { scope, tools, worker })?;

    harness.answer(replacing)
}

/// The names of the tools `caller` sees in `mcp`.
fn seen(harness: &mut Harness<Bench>, mcp: ActorRef<Mcp>, caller: Caller) -> Result<Vec<Str>, Unheard> {
    let names = harness.state(mcp)?.table_of(caller).sheets().into_iter().map(|sheet| sheet.name).collect();

    Ok(names)
}

/// Whether `mcp` keeps a table for `scope`.
fn is_kept(harness: &mut Harness<Bench>, mcp: ActorRef<Mcp>, scope: ToolScope) -> Result<bool, Unheard> {
    Ok(harness.state(mcp)?.scoped.table(scope).is_some())
}

/// The caller of `scope`.
const fn of(scope: ToolScope) -> Caller {
    Caller::Scoped { scope }
}

const YES: Answered<Offered> = Answered::Yes(Offered::Yes);

#[test]
fn each_scope_and_the_global_table_hold_their_own_names_and_show_only_their_own() -> Result<(), Unheard> {
    // Catches a scope's offer checked against another table's names, a scoped caller shown the global table or
    // another scope's, and the owner or a session shown a scope's tools.
    let (mut harness, mcp) = held(McpSettings::default())?;
    let worker = harness.protocol::<Tooling>();
    let (one, two) = (scope(&mut harness, fixed!("one"))?, scope(&mut harness, fixed!("two"))?);

    assert_eq!(offer(&mut harness, mcp, vec![sheet("say")], worker)?, YES);
    assert_eq!(offer_scoped(&mut harness, mcp, one, vec![sheet("say"), sheet("one")], worker)?, YES);
    assert_eq!(offer_scoped(&mut harness, mcp, two, vec![sheet("say"), sheet("two")], worker)?, YES);
    assert_eq!(offer_scoped(&mut harness, mcp, one, vec![sheet("one")], worker)?, Answered::Yes(Offered::Taken));

    assert_eq!(seen(&mut harness, mcp, Caller::Owner)?, vec![text!("say")]);
    assert_eq!(seen(&mut harness, mcp, Caller::Session { session: 1 })?, vec![text!("say")]);
    assert_eq!(seen(&mut harness, mcp, of(one))?, vec![text!("one"), text!("say")]);
    assert_eq!(seen(&mut harness, mcp, of(two))?, vec![text!("say"), text!("two")]);
    Ok(())
}

#[test]
fn a_scope_that_holds_no_tool_is_the_empty_table_and_never_the_global_one() -> Result<(), Unheard> {
    // Catches a scope with no tools falling back to the global table, which would hand a scoped caller every tool,
    // and an offer of no tools leaving an empty scope kept.
    let (mut harness, mcp) = held(McpSettings::default())?;
    let worker = harness.protocol::<Tooling>();
    let scope = scope(&mut harness, fixed!("one"))?;
    assert_eq!(offer(&mut harness, mcp, vec![sheet("say")], worker)?, YES);

    assert_eq!(offer_scoped(&mut harness, mcp, scope, Vec::new(), worker)?, YES);

    assert!(!is_kept(&mut harness, mcp, scope)?);
    assert_eq!(seen(&mut harness, mcp, of(scope))?, Vec::<Str>::new());
    Ok(())
}

#[test]
fn most_tools_bounds_every_table_together_and_a_scope_emptied_gives_its_room_back() -> Result<(), Unheard> {
    // Catches each table bounded alone, with which a worker could hold `most_tools` in each of any number of scopes,
    // a refused offer that leaves its scope kept, and a scope emptied still counted.
    let (mut harness, mcp) = held(McpSettings { most_tools: 3, ..McpSettings::default() })?;
    let worker = harness.protocol::<Tooling>();
    let (one, two) = (scope(&mut harness, fixed!("one"))?, scope(&mut harness, fixed!("two"))?);

    assert_eq!(offer(&mut harness, mcp, vec![sheet("a")], worker)?, YES);
    assert_eq!(offer_scoped(&mut harness, mcp, one, vec![sheet("a")], worker)?, YES);
    let past = offer_scoped(&mut harness, mcp, two, vec![sheet("a"), sheet("b")], worker)?;
    assert_eq!(past, Answered::Yes(Offered::Full));
    assert!(!is_kept(&mut harness, mcp, two)?);
    assert_eq!(offer_scoped(&mut harness, mcp, one, vec![sheet("b")], worker)?, YES);
    assert_eq!(offer(&mut harness, mcp, vec![sheet("b")], worker)?, Answered::Yes(Offered::Full));

    for tool in [text!("a"), text!("b")] {
        harness.tell(mcp, &WithdrawScoped { scope: one, tool, worker })?;
    }
    harness.settle();

    assert!(!is_kept(&mut harness, mcp, one)?);
    assert_eq!(offer_scoped(&mut harness, mcp, two, vec![sheet("a"), sheet("b")], worker)?, YES);
    Ok(())
}

#[test]
fn a_withdraw_takes_from_its_own_scope_alone() -> Result<(), Unheard> {
    // Catches a scoped withdraw that takes the global tool of the name, or another scope's.
    let (mut harness, mcp) = held(McpSettings::default())?;
    let worker = harness.protocol::<Tooling>();
    let (one, two) = (scope(&mut harness, fixed!("one"))?, scope(&mut harness, fixed!("two"))?);
    assert_eq!(offer(&mut harness, mcp, vec![sheet("say")], worker)?, YES);
    assert_eq!(offer_scoped(&mut harness, mcp, one, vec![sheet("say")], worker)?, YES);
    assert_eq!(offer_scoped(&mut harness, mcp, two, vec![sheet("say")], worker)?, YES);

    harness.tell(mcp, &WithdrawScoped { scope: one, tool: text!("say"), worker })?;
    harness.settle();

    assert!(!is_kept(&mut harness, mcp, one)?);
    assert_eq!(seen(&mut harness, mcp, Caller::Owner)?, vec![text!("say")]);
    assert_eq!(seen(&mut harness, mcp, of(two))?, vec![text!("say")]);

    harness.tell(mcp, &Withdraw { tool: text!("say"), worker })?;
    harness.settle();

    assert_eq!(seen(&mut harness, mcp, Caller::Owner)?, Vec::<Str>::new());
    assert_eq!(seen(&mut harness, mcp, of(two))?, vec![text!("say")]);
    Ok(())
}

#[test]
fn a_worker_that_ends_takes_its_tools_from_every_table_and_its_emptied_scopes_with_it() -> Result<(), Unheard> {
    // Catches an end that drops a worker's global tools and leaves its scoped ones listed, calls of which would go
    // nowhere, a scope it leaves empty kept, and another worker's tools taken with it.
    let (mut harness, mcp) = held(McpSettings::default())?;
    let (quitter, stays) = (harness.root::<Quitter>(), harness.protocol::<Tooling>());
    let quits = quitter.protocol::<Tooling>();
    let (one, two) = (scope(&mut harness, fixed!("one"))?, scope(&mut harness, fixed!("two"))?);
    assert_eq!(offer(&mut harness, mcp, vec![sheet("gone")], quits)?, YES);
    assert_eq!(offer(&mut harness, mcp, vec![sheet("kept")], stays)?, YES);
    assert_eq!(offer_scoped(&mut harness, mcp, one, vec![sheet("gone")], quits)?, YES);
    assert_eq!(offer_scoped(&mut harness, mcp, two, vec![sheet("gone")], quits)?, YES);
    assert_eq!(offer_scoped(&mut harness, mcp, two, vec![sheet("kept")], stays)?, YES);

    harness.tell(quitter, &Quit)?;
    harness.settle();

    assert!(!is_kept(&mut harness, mcp, one)?);
    assert_eq!(seen(&mut harness, mcp, Caller::Owner)?, vec![text!("kept")]);
    assert_eq!(seen(&mut harness, mcp, of(two))?, vec![text!("kept")]);
    Ok(())
}

#[test]
fn replace_offer_and_replace_offer_scoped_swap_within_shared_room_and_prune_when_empty() -> Result<(), Unheard> {
    // Catches `Mcp` failing to account for net room across global and scoped tables during replacement, corrupting
    // existing tools on refusal, or retaining an emptied scope after `ReplaceOfferScoped` with no tools.
    let (mut harness, mcp) = held(McpSettings { most_tools: 3, ..McpSettings::default() })?;
    let worker = harness.protocol::<Tooling>();
    let one = scope(&mut harness, fixed!("one"))?;

    assert_eq!(replace_offer(&mut harness, mcp, vec![sheet("g1"), sheet("g2")], worker)?, YES);
    assert_eq!(replace_offer_scoped(&mut harness, mcp, one, vec![sheet("s1")], worker)?, YES);

    assert_eq!(replace_offer(&mut harness, mcp, vec![sheet("g1"), sheet("g3")], worker)?, YES);
    assert_eq!(seen(&mut harness, mcp, Caller::Owner)?, vec![text!("g1"), text!("g3")]);

    assert_eq!(
        replace_offer_scoped(&mut harness, mcp, one, vec![sheet("s1"), sheet("s2")], worker)?,
        Answered::Yes(Offered::Full)
    );
    assert_eq!(seen(&mut harness, mcp, of(one))?, vec![text!("s1")]);

    assert_eq!(replace_offer_scoped(&mut harness, mcp, one, Vec::new(), worker)?, YES);
    assert!(!is_kept(&mut harness, mcp, one)?);
    assert_eq!(seen(&mut harness, mcp, of(one))?, Vec::<Str>::new());
    assert_eq!(replace_offer(&mut harness, mcp, vec![sheet("g1"), sheet("g3"), sheet("g4")], worker)?, YES);
    assert_eq!(seen(&mut harness, mcp, Caller::Owner)?, vec![text!("g1"), text!("g3"), text!("g4")]);

    Ok(())
}

#[test]
fn ending_worker_after_replace_offer_and_replace_offer_scoped_drops_its_tools() -> Result<(), Unheard> {
    // Catches `Mcp` forgetting to watch a worker whose global or scoped tools arrived via `ReplaceOffer` or
    // `ReplaceOfferScoped`.
    let (mut harness, mcp) = held(McpSettings::default())?;
    let (quitter, stays) = (harness.root::<Quitter>(), harness.protocol::<Tooling>());
    let quits = quitter.protocol::<Tooling>();
    let one = scope(&mut harness, fixed!("one"))?;

    assert_eq!(replace_offer(&mut harness, mcp, vec![sheet("gone")], quits)?, YES);
    assert_eq!(replace_offer(&mut harness, mcp, vec![sheet("kept")], stays)?, YES);
    assert_eq!(replace_offer_scoped(&mut harness, mcp, one, vec![sheet("gone")], quits)?, YES);

    harness.tell(quitter, &Quit)?;
    harness.settle();

    assert!(!is_kept(&mut harness, mcp, one)?);
    assert_eq!(seen(&mut harness, mcp, Caller::Owner)?, vec![text!("kept")]);
    assert_eq!(seen(&mut harness, mcp, of(one))?, Vec::<Str>::new());

    Ok(())
}
