//! The tools root's tests: an engine with no link holds the tools its toolbox offers, lists them, and calls one for
//! any actor that asks; a subscriber hears the set as it stands, and again after each change; and a call of a set
//! changed since is refused.

use super::*;
use crate::{
    Caller, Output, ReplaceOffer, ToolFlag, ToolInput, ToolSheet, ToolSpec, Toolbox, ToolboxConfig, Tooling, Typed,
    tools,
};
use aethereal_actor::Anywhere;
use aethereal_data::{Budget, Schema, SchemaNodes, Str, from_bytes, text, to_bytes};
use aethereal_substrate::Engine;
use aethereal_substrate::harness::{Bench, Harness, Unheard};
use std::num::NonZeroUsize;

/// What a worker that quits is made from: nothing.
#[derive(Debug, Plain)]
#[kind(name = "aether.test.tools.quitter_config")]
struct QuitterConfig;

/// Tells a [`Quitter`] to close itself.
#[derive(Debug, Plain)]
#[kind(name = "aether.test.tools.quit")]
struct Quit;

/// A worker actor that closes on [`Quit`] so `Tools` can observe its ending.
#[derive(Debug, Plain)]
#[kind(name = "aether.test.tools.quitter")]
struct Quitter;

#[actor]
impl Quitter {
    fn begin(_: QuitterConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn call(&mut self, _: Call) -> Result<Called, Fault> {
        Ok(Called::Refused(text!("never asked")))
    }

    #[tell]
    fn quit(&mut self, _: Quit, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }
}

/// What the test's tool reads.
#[derive(Debug, Plain, ToolSpec)]
#[kind(name = "aether.test.say")]
#[tool(name = "length", output = Said, doc = "Says how long a text is")]
struct Say {
    text: String,
}

/// What the test's tool answers.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.said")]
struct Said {
    length: u32,
}

/// What the test's tool is made from: nothing.
#[derive(Default, Plain)]
#[kind(name = "aether.test.length_config")]
struct LengthConfig;

/// A tool, `length`, that answers how long the text it is given is.
#[derive(Plain)]
#[kind(name = "aether.test.length")]
struct Length;

#[tools(host)]
#[actor(parent = Anywhere)]
impl Length {
    fn begin(_: LengthConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tool(spec)]
    fn length(say: Say) -> Said {
        Said { length: u32::try_from(say.text.len()).unwrap_or(u32::MAX) }
    }
}

/// The sheet of a tool `name` from `Say` to `Said`.
fn sheet(name: &'static str) -> ToolSheet {
    ToolSheet {
        name: Str::from_static(name),
        description: text!("Says how long a text is"),
        input: ToolInput::Schema(SchemaNodes::of(&Say::SHAPE)),
        flags: Vec::new(),
        output: Output::Value(SchemaNodes::of(&Said::SHAPE)),
    }
}

/// A harness over an engine of the tools root alone.
fn held() -> Result<Harness<Bench>, Unheard> {
    let setup = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 20, 0).with_cycle::<()>();

    Harness::bare(setup.add_root::<Tools>(&(), ToolsSettings::default())?.ready())
}

/// A harness over an engine of the tools root and a toolbox of `length`, and no link, settled once the toolbox's offer
/// has been answered.
fn offered() -> Result<Harness<Bench>, Unheard> {
    let setup = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 20, 0).with_cycle::<()>();
    let engine = setup
        .add_root::<Tools>(&(), ToolsSettings::default())?
        .add_root::<Toolbox<(Length,), Tools>>(&(), ToolboxConfig::default())?
        .ready();
    let mut harness = Harness::bare(engine)?;
    harness.settle();

    Ok(harness)
}

/// What calling `tool` of the tools root with `input`, read from the set of `revision`, came to: what it answered, its
/// output read out of its blob.
fn call(harness: &mut Harness<Bench>, tool: Str, revision: u64, input: &Say) -> Result<Result<Said, Str>, Unheard> {
    let input = harness.put(to_bytes(input)?)?;
    let tools = harness.root::<Tools>();
    let asked = harness.ask(tools, &CallTool { tool, revision, input, caller: Caller::Owner })?;
    let called = match harness.answer(asked)? {
        Answered::Yes(Called::Output(output)) => {
            let bytes = harness.read(&output).map(<[u8]>::to_vec).unwrap_or_default();
            Ok(from_bytes::<Said>(&bytes, &mut Budget::new(1 << 16))?)
        }
        Answered::Yes(Called::Refused(why)) => Err(why),
        Answered::Yes(Called::Image { .. }) | Answered::No(_) => Err(text!("not an answer the tool gives")),
    };

    Ok(called)
}

#[test]
fn an_engine_with_no_link_lists_its_toolbox_s_tools_and_calls_one_for_any_actor() -> Result<(), Unheard> {
    // Catches tools held only where a link runs, a list that leaves out a tool its toolbox offered, a call asked of no
    // worker or answered before the worker has, and a call of a tool not held left unanswered.
    let mut harness = offered()?;
    let tools = harness.root::<Tools>();

    let listed = harness.ask(tools, &ListTools)?;
    assert_eq!(harness.answer(listed)?, Answered::Yes(Sheets { revision: 1, tools: vec![sheet("length")] }));

    assert_eq!(call(&mut harness, text!("length"), 1, &Say { text: String::from("hello") })?, Ok(Said { length: 5 }));
    let unknown = call(&mut harness, text!("nothing"), 1, &Say { text: String::from("hello") })?;
    assert_eq!(unknown, Err(text!("the engine holds no tool named nothing")));

    Ok(())
}

#[test]
fn a_subscriber_hears_the_set_as_it_stands_and_again_after_each_change() -> Result<(), Unheard> {
    // Catches a subscriber not sent the set until it next changes, an offer or a withdrawal sent to no one, a set sent
    // as a change instead of whole, and a revision not raised, with which a hub would convert a call by a set no longer
    // held.
    let mut harness = held()?;
    let (tools, worker) = (harness.root::<Tools>(), harness.protocol::<Tooling>());

    harness.tell(tools, &Subscribe)?;
    assert_eq!(harness.heard::<Sheets>()?, Sheets { revision: 0, tools: Vec::new() });

    let offering = harness.ask(tools, &Offer { tools: vec![sheet("say")], worker })?;
    assert_eq!(harness.answer(offering)?, Answered::Yes(Offered::Yes));
    assert_eq!(harness.heard::<Sheets>()?, Sheets { revision: 1, tools: vec![sheet("say")] });

    harness.tell(tools, &Withdraw { tool: text!("say"), worker })?;
    assert_eq!(harness.heard::<Sheets>()?, Sheets { revision: 2, tools: Vec::new() });

    Ok(())
}

#[test]
fn a_call_of_a_set_changed_since_is_refused_and_one_of_the_set_held_is_served() -> Result<(), Unheard> {
    // Catches a revision checked anywhere but in the turn that looks the tool up, where a tool withdrawn and offered
    // again under its name would be called with bytes written for the schema it had before.
    let mut harness = held()?;
    let (tools, worker) = (harness.root::<Tools>(), harness.protocol::<Tooling>());
    let input = harness.put(to_bytes(&Say { text: String::from("hello") })?)?;

    let offering = harness.ask(tools, &Offer { tools: vec![sheet("say")], worker })?;
    assert_eq!(harness.answer(offering)?, Answered::Yes(Offered::Yes));
    harness.tell(tools, &Withdraw { tool: text!("say"), worker })?;
    let offering = harness.ask(tools, &Offer { tools: vec![sheet("say")], worker })?;
    assert_eq!(harness.answer(offering)?, Answered::Yes(Offered::Yes));

    let caller = Caller::Session { session: 7 };
    let stale = harness.ask(tools, &CallTool { tool: text!("say"), revision: 1, input: input.clone(), caller })?;
    let changed = text!("the engine's tools have changed since revision 1: read them again");
    assert_eq!(harness.answer(stale)?, Answered::Yes(Called::Refused(changed)));

    let current = harness.ask(tools, &CallTool { tool: text!("say"), revision: 3, input, caller })?;
    let call = harness.asked::<Call>()?;
    assert_eq!(call.request.tool, "say");
    assert_eq!(call.request.caller, caller);
    harness.reply(call, &Called::Refused(text!("served")))?;
    assert_eq!(harness.answer(current)?, Answered::Yes(Called::Refused(text!("served"))));

    Ok(())
}

#[test]
fn an_offer_whose_flag_names_no_field_of_its_input_is_refused() -> Result<(), Unheard> {
    // Catches a holder that takes a sheet whose command line has drifted from its input, so a line typed by its flags
    // would be read into a field the input does not have.
    let mut harness = held()?;
    let (tools, worker) = (harness.root::<Tools>(), harness.protocol::<Tooling>());
    let words = ToolFlag { field: text!("words"), typed: Typed::Position, doc: text!("The words.") };
    let drifted = ToolSheet { flags: vec![words], ..sheet("say") };

    let offering = harness.ask(tools, &Offer { tools: vec![drifted], worker })?;

    assert_eq!(harness.answer(offering)?, Answered::Yes(Offered::BadFlags));
    let listed = harness.ask(tools, &ListTools)?;
    assert_eq!(harness.answer(listed)?, Answered::Yes(Sheets { revision: 0, tools: Vec::new() }));
    Ok(())
}

#[test]
fn replace_offer_bumps_revision_once_and_routes_updated_tools() -> Result<(), Unheard> {
    // Catches a replacement that withdraws and re-offers in two steps (causing flicker or a double revision bump),
    // fails to route updated/added tools, or keeps removed tools callable.
    let mut harness = held()?;
    let (tools, worker) = (harness.root::<Tools>(), harness.protocol::<Tooling>());

    harness.tell(tools, &Subscribe)?;
    assert_eq!(harness.heard::<Sheets>()?, Sheets { revision: 0, tools: Vec::new() });

    let offering = harness.ask(tools, &Offer { tools: vec![sheet("alpha"), sheet("beta")], worker })?;
    assert_eq!(harness.answer(offering)?, Answered::Yes(Offered::Yes));
    assert_eq!(harness.heard::<Sheets>()?, Sheets { revision: 1, tools: vec![sheet("alpha"), sheet("beta")] });

    let updated_alpha = ToolSheet { description: text!("Updated alpha"), ..sheet("alpha") };
    let gamma = sheet("gamma");
    let replacing = harness.ask(tools, &ReplaceOffer { tools: vec![updated_alpha.clone(), gamma.clone()], worker })?;
    assert_eq!(harness.answer(replacing)?, Answered::Yes(Offered::Yes));
    assert_eq!(harness.heard::<Sheets>()?, Sheets { revision: 2, tools: vec![updated_alpha, gamma] });

    let input = harness.put(to_bytes(&Say { text: String::from("hi") })?)?;
    let stale = harness
        .ask(tools, &CallTool { tool: text!("alpha"), revision: 1, input: input.clone(), caller: Caller::Owner })?;
    let stale_msg = text!("the engine's tools have changed since revision 1: read them again");
    assert_eq!(harness.answer(stale)?, Answered::Yes(Called::Refused(stale_msg)));

    let removed = harness
        .ask(tools, &CallTool { tool: text!("beta"), revision: 2, input: input.clone(), caller: Caller::Owner })?;
    assert_eq!(harness.answer(removed)?, Answered::Yes(Called::Refused(text!("the engine holds no tool named beta"))));

    let current = harness.ask(tools, &CallTool { tool: text!("gamma"), revision: 2, input, caller: Caller::Owner })?;
    let call = harness.asked::<Call>()?;
    assert_eq!(call.request.tool, "gamma");
    harness.reply(call, &Called::Refused(text!("served gamma")))?;
    assert_eq!(harness.answer(current)?, Answered::Yes(Called::Refused(text!("served gamma"))));

    Ok(())
}

#[test]
fn replace_offer_refusal_and_empty_withdrawal_notify_only_when_changed() -> Result<(), Unheard> {
    // Catches a refused replacement or a no-op empty replacement bumping revision or notifying subscribers, and an
    // empty withdrawal that actually removed tools failing to bump revision once.
    let mut harness = held()?;
    let (tools, worker) = (harness.root::<Tools>(), harness.protocol::<Tooling>());

    harness.tell(tools, &Subscribe)?;
    assert_eq!(harness.heard::<Sheets>()?, Sheets { revision: 0, tools: Vec::new() });

    let offering = harness.ask(tools, &Offer { tools: vec![sheet("alpha")], worker })?;
    assert_eq!(harness.answer(offering)?, Answered::Yes(Offered::Yes));
    assert_eq!(harness.heard::<Sheets>()?, Sheets { revision: 1, tools: vec![sheet("alpha")] });

    let refused = harness.ask(tools, &ReplaceOffer { tools: vec![sheet("bad name")], worker })?;
    assert_eq!(harness.answer(refused)?, Answered::Yes(Offered::BadName));
    let listed = harness.ask(tools, &ListTools)?;
    assert_eq!(harness.answer(listed)?, Answered::Yes(Sheets { revision: 1, tools: vec![sheet("alpha")] }));

    let cleared = harness.ask(tools, &ReplaceOffer { tools: Vec::new(), worker })?;
    assert_eq!(harness.answer(cleared)?, Answered::Yes(Offered::Yes));
    assert_eq!(harness.heard::<Sheets>()?, Sheets { revision: 2, tools: Vec::new() });

    let noop = harness.ask(tools, &ReplaceOffer { tools: Vec::new(), worker })?;
    assert_eq!(harness.answer(noop)?, Answered::Yes(Offered::Yes));
    let listed = harness.ask(tools, &ListTools)?;
    assert_eq!(harness.answer(listed)?, Answered::Yes(Sheets { revision: 2, tools: Vec::new() }));

    let reoffered = harness.ask(tools, &ReplaceOffer { tools: vec![sheet("beta")], worker })?;
    assert_eq!(harness.answer(reoffered)?, Answered::Yes(Offered::Yes));
    assert_eq!(harness.heard::<Sheets>()?, Sheets { revision: 3, tools: vec![sheet("beta")] });

    Ok(())
}

#[test]
fn ending_worker_after_replace_offer_auto_withdraws_its_tools() -> Result<(), Unheard> {
    // Catches `Tools` forgetting to watch a worker whose tools arrived via `ReplaceOffer` rather than `Offer`.
    let setup = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 20, 0).with_cycle::<()>();
    let engine =
        setup.add_root::<Tools>(&(), ToolsSettings::default())?.add_root::<Quitter>(&(), QuitterConfig)?.ready();
    let mut harness = Harness::bare(engine)?;
    let (tools, quitter) = (harness.root::<Tools>(), harness.root::<Quitter>());

    harness.tell(tools, &Subscribe)?;
    assert_eq!(harness.heard::<Sheets>()?, Sheets { revision: 0, tools: Vec::new() });

    let replacing =
        harness.ask(tools, &ReplaceOffer { tools: vec![sheet("live")], worker: quitter.protocol::<Tooling>() })?;
    assert_eq!(harness.answer(replacing)?, Answered::Yes(Offered::Yes));
    assert_eq!(harness.heard::<Sheets>()?, Sheets { revision: 1, tools: vec![sheet("live")] });

    harness.tell(quitter, &Quit)?;
    assert_eq!(harness.heard::<Sheets>()?, Sheets { revision: 2, tools: Vec::new() });

    Ok(())
}

#[test]
fn toolbox_gathers_nested_capability_needs_from_earlier_roots() -> Result<(), Unheard> {
    // Catches `Toolbox::bootstrap` failing to gather a non-`Default` tool's `Needs` through nested `ToolList`
    // tuples or failing to forward that capability into the spawned tool's `begin`.
    use crate::Tool;
    use aethereal_actor::{ActorRef, NoConfig, ProtocolRef};
    use aethereal_substrate::harness::desk;
    use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};

    desk!(
        struct TestDesk(());
    );

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct ScaleFactor(u32);

    #[derive(Plain)]
    #[kind(name = "aether.test.tools.scale_provider")]
    struct ScaleProvider;

    #[actor]
    impl ScaleProvider {
        fn begin(_: NoConfig) -> Result<Self, Fault> {
            Ok(Self)
        }
    }

    impl<H: Host> Bootstrap<H> for ScaleProvider {
        const SECTION: &'static str = "scale_provider";
        type Settings = ();
        type Needs = ();
        type Provides = (ScaleFactor,);

        async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<Self::Provides, Unbuilt> {
            cx.begin(&(), NoConfig)?;

            Ok((ScaleFactor(3),))
        }
    }

    #[derive(Debug, Plain, ToolSpec)]
    #[kind(name = "aether.test.tools.scale_input")]
    #[tool(name = "scaled_length", output = Said, doc = "Says the scaled length of text")]
    struct ScaleInput {
        text: String,
    }

    #[derive(Plain)]
    #[kind(name = "aether.test.tools.scaled_config")]
    struct ScaledConfig {
        factor: u32,
    }

    #[derive(Plain)]
    #[kind(name = "aether.test.tools.scaled")]
    struct Scaled {
        factor: u32,
    }

    #[tools]
    #[actor(parent = Anywhere)]
    impl Scaled {
        fn begin(config: ScaledConfig) -> Result<Self, Fault> {
            Ok(Self { factor: config.factor })
        }

        #[tool(spec)]
        fn scaled_length(&self, input: ScaleInput) -> Said {
            let len = u32::try_from(input.text.len()).unwrap_or(u32::MAX);
            Said { length: len.saturating_mul(self.factor) }
        }
    }

    impl Tool for Scaled {
        type Needs = (ScaleFactor,);

        fn config((ScaleFactor(factor),): Self::Needs) -> ScaledConfig {
            ScaledConfig { factor }
        }

        fn sheets() -> Vec<ToolSheet> {
            Self::tool_sheets()
        }

        fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
            me.protocol()
        }
    }

    let program =
        TestDesk::program().root::<ScaleProvider>().root::<Tools>().root::<Toolbox<((Length,), (Scaled,)), Tools>>();
    let mut harness = Harness::of(program)?;
    harness.settle();

    let tools = harness.root::<Tools>();
    let listed = harness.ask(tools, &ListTools)?;
    let Answered::Yes(sheets) = harness.answer(listed)? else {
        panic!("Tools answered ListTools");
    };
    let names: Vec<&str> = sheets.tools.iter().map(|sheet| sheet.name.as_str()).collect();
    assert_eq!(names, ["length", "scaled_length"]);

    let input = harness.put(to_bytes(&ScaleInput { text: String::from("abcd") })?)?;
    let asked = harness.ask(
        tools,
        &CallTool { tool: text!("scaled_length"), revision: sheets.revision, input, caller: Caller::Owner },
    )?;
    let Answered::Yes(Called::Output(output)) = harness.answer(asked)? else {
        panic!("scaled_length answered with output");
    };
    let bytes = harness.read(&output).map(<[u8]>::to_vec).unwrap_or_default();
    let said = from_bytes::<Said>(&bytes, &mut Budget::new(1 << 16))?;
    assert_eq!(said, Said { length: 12 });

    Ok(())
}
