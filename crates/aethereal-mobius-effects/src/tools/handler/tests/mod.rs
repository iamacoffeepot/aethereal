//! The handler on a bare engine beside the tools root, the journal, and the driver, its effects asked by programs the
//! driver runs on a native executor, and its tools served by the test itself, as the worker that offered them
//! (ADR-0053, ADR-0064).

mod driving;

use super::{ToolsEffects, ToolsEffectsConfig};
use crate::tools::{CallToolRequest, ListToolsRequest, ToolDescriptor, ToolOutcome, ToolsListed};
use aethereal_actor::{ActorRef, Answered, Services, Unanswered};
use aethereal_data::{Budget, Encode, Kind, KindId, Plain, Str, from_bytes, text, to_bytes};
use aethereal_mobius_journal::memory::Memory;
use aethereal_mobius_journal::{
    Append, Appended, ArtifactRead, Batch, Cause, EntriesRead, Entry, Journal, JournalConfig, Journaled, ReadArtifact,
    ReadEntries, Seq, Vault,
};
use aethereal_mobius_program::{
    Driver, DriverSettings, EffectCall, EffectHandler, Executor, Fault, FaultReason, HandleEffect, Program, Transition,
    unpack,
};
use aethereal_substrate::harness::{Bench, Harness, Jobbed, Requested, Steps, Unheard};
use aethereal_substrate::{Engine, Inline, Jobs};
use aethereal_tools::{
    Call as ToolCall, Called, Caller, Offer, Offered, ToolSheet, Tooling, Tools, ToolsSettings, Withdraw,
};
use core::num::NonZeroUsize;
use driving::{Call, Frame, Garble, List, Measure, Mislabel, Replaying, Said, Say, Snap, Typed, bundle};
use std::sync::Arc;

/// A rig running the tools root, the journal, the driver over the [`Replaying`] executor, and the handler, recording
/// its jobs.
fn rig() -> Result<(Harness<Bench>, ActorRef<ToolsEffects>), Unheard> {
    let vault: Arc<dyn Vault> = Arc::new(Memory::default());
    let executor: Arc<dyn Executor> = Arc::new(Replaying);
    let services = Services::none().with::<dyn Vault>(vault).with::<dyn Executor>(executor);
    let jobs: Arc<dyn Jobs> = Arc::new(Inline::new(Arc::new(services)));
    let setup = Engine::new(NonZeroUsize::MIN, 1 << 20, 0, 1 << 26, 0)
        .with_jobs(jobs)
        .add_root::<Tools>(&(), ToolsSettings::default());
    let Ok(setup) = setup else {
        panic!("the tools root is made");
    };
    let mut harness = Harness::bare(setup.ready())?;
    let journal = JournalConfig { most_artifact_bytes: 1 << 16, most_batch_events: 64, most_read_entries: 64 };
    let Ok(driver) = DriverSettings::default().config() else {
        panic!("the default settings fit a driver");
    };
    harness.add_root::<Journal>(&(), journal)?;
    harness.add_root::<Driver>(&(), driver)?;
    harness.add_root::<ToolsEffects>(&(), ToolsEffectsConfig)?;
    Steps::engine(harness.host()).record_jobs();
    settle(&mut harness);
    let effects = harness.root::<ToolsEffects>();

    Ok((harness, effects))
}

/// Settles the engine until no step hands out a job: so each job run inline, and all that follows from its answer,
/// has run.
fn settle(harness: &mut Harness<Bench>) {
    loop {
        harness.settle();
        let started = Steps::engine(harness.host())
            .take_jobbed()
            .into_iter()
            .any(|jobbed| matches!(jobbed, Jobbed::Started { .. }));
        if !started {
            return;
        }
    }
}

/// Offers the tools `sheets` describe to the tools root, served by the test itself, and settles.
fn offer(harness: &mut Harness<Bench>, sheets: Vec<ToolSheet>) -> Result<(), Unheard> {
    let (tools, worker) = (harness.root::<Tools>(), harness.protocol::<Tooling>());
    let offering = harness.ask(tools, &Offer { tools: sheets, worker })?;
    assert_eq!(harness.answer(offering)?, Answered::Yes(Offered::Yes));
    settle(harness);

    Ok(())
}

/// Withdraws the tool `tool` the test serves, and settles.
fn withdraw(harness: &mut Harness<Bench>, tool: Str) -> Result<(), Unheard> {
    let (tools, worker) = (harness.root::<Tools>(), harness.protocol::<Tooling>());
    harness.tell(tools, &Withdraw { tool, worker })?;
    settle(harness);

    Ok(())
}

/// The sheets of the tests' tools, `measure` and `snap`, as their workers offer them from their specs.
fn sheets() -> Vec<ToolSheet> {
    vec![ToolSheet::json_spec::<Say>(), ToolSheet::json_spec::<Frame>()]
}

/// The descriptor a program reads of the tool `sheet` describes.
fn descriptor(sheet: &ToolSheet) -> ToolDescriptor {
    let ToolSheet { name, description, input, output, .. } = sheet.clone();

    ToolDescriptor { name, description, input, output }
}

/// Every entry of the log.
fn log(harness: &mut Harness<Bench>) -> Result<Vec<Entry>, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &ReadEntries { since: Seq::ZERO, limit: 64 })?;
    let Answered::Yes(EntriesRead::Read { entries, .. }) = harness.answer(asked)? else {
        panic!("the journal reads its log");
    };
    let bytes = harness.read(&entries).map(<[u8]>::to_vec).unwrap_or_default();

    Ok(from_bytes::<Vec<Entry>>(&bytes, &mut Budget::new(1 << 20))?)
}

/// Commits a request to run `P` on `input`, beside the tests' bundle, and answers with the request's position.
fn run<P: Program<Input: Encode<Journaled>>>(harness: &mut Harness<Bench>, input: &P::Input) -> Result<Seq, Unheard> {
    let mut batch = Batch::new();
    let staged = batch.stage(&bundle()).and_then(|bundle| Ok((bundle, batch.stage(input)?)));
    let Ok((bundle, input)) = staged else {
        panic!("the bundle and the input stage");
    };
    assert_eq!(batch.event(&aethereal_mobius_program::Requested::for_program::<P>(bundle, input), Cause::Seed), Ok(()));
    let expect_head = log(harness)?.last().map_or(Seq::ZERO, |entry| entry.seq);
    let batch = harness.put(to_bytes(&batch)?)?;
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &Append { expect_head, batch })?;
    let Answered::Yes(Appended::Committed { .. }) = harness.answer(asked)? else {
        panic!("the request commits");
    };

    Ok(log(harness)?.last().map_or(Seq::ZERO, |entry| entry.seq))
}

/// The event of `K` the request at `request` caused, once every run has settled.
fn caused<K: Kind + Plain>(harness: &mut Harness<Bench>, request: Seq) -> Result<Option<K>, Unheard> {
    settle(harness);
    let caused = log(harness)?
        .into_iter()
        .find(|entry| entry.kind_key == K::KEY && entry.cause == Cause::Entry(request))
        .map(|entry| from_bytes::<K>(&entry.payload, &mut Budget::new(1 << 16)))
        .transpose()?;

    Ok(caused)
}

/// What the run the request at `request` asked for made: its result, read back from the journal.
fn result<R: Kind + Plain>(harness: &mut Harness<Bench>, request: Seq) -> Result<R, Unheard> {
    let Some(transition) = caused::<Transition>(harness, request)? else {
        panic!("the run made its result");
    };
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &ReadArtifact { digest: transition.result.digest() })?;
    let Answered::Yes(ArtifactRead::Found { kind_key, payload, .. }) = harness.answer(asked)? else {
        panic!("the journal keeps the run's result");
    };
    assert_eq!(kind_key, R::KEY);
    let bytes = harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default();

    Ok(unpack::<R>(&bytes)?)
}

/// Why the run the request at `request` asked for failed.
fn fault(harness: &mut Harness<Bench>, request: Seq) -> Result<Fault, Unheard> {
    let Some(fault) = caused::<Fault>(harness, request)? else {
        panic!("the run failed");
    };

    Ok(fault)
}

/// The set the [`List`] program reads.
fn listed(harness: &mut Harness<Bench>) -> Result<ToolsListed, Unheard> {
    let asked = run::<List>(harness, &ListToolsRequest)?;

    result(harness, asked)
}

/// A call of `tool`, of the set of `revision`, with `input`.
fn call_of<I: Plain>(tool: Str, revision: Option<u64>, input: &I) -> Result<CallToolRequest, Unheard> {
    Ok(CallToolRequest { tool, revision, input: to_bytes(input)? })
}

/// The call a tool's worker is next asked, as the tools root forwards it.
fn served(harness: &mut Harness<Bench>) -> Result<Requested<ToolCall>, Unheard> {
    harness.asked::<ToolCall>()
}

/// The input of the call `call` asked, read as an `I`.
fn input<I: Plain>(harness: &mut Harness<Bench>, call: &Requested<ToolCall>) -> Result<I, Unheard> {
    let bytes = harness.read(&call.request.input).map(<[u8]>::to_vec).unwrap_or_default();

    Ok(from_bytes::<I>(&bytes, &mut Budget::new(1 << 16))?)
}

/// Answers `call` with the output whose plain bytes are `bytes`.
fn answer_output(harness: &mut Harness<Bench>, call: Requested<ToolCall>, bytes: Vec<u8>) -> Result<(), Unheard> {
    let output = harness.put(bytes)?;
    harness.reply(call, &Called::Output(output))?;
    settle(harness);

    Ok(())
}

/// Answers `call` with the image whose PNG is `png`, with `text` beside it.
fn answer_image(
    harness: &mut Harness<Bench>,
    call: Requested<ToolCall>,
    png: Vec<u8>,
    text: Str,
) -> Result<(), Unheard> {
    let png = harness.put(png)?;
    harness.reply(call, &Called::Image { png, text })?;
    settle(harness);

    Ok(())
}

/// Answers `call` refused, saying `why`.
fn answer_refused(harness: &mut Harness<Bench>, call: Requested<ToolCall>, why: Str) -> Result<(), Unheard> {
    harness.reply(call, &Called::Refused(why))?;
    settle(harness);

    Ok(())
}

#[test]
fn a_listing_is_the_set_as_the_tools_root_holds_it_and_its_revision_follows_each_change() -> Result<(), Unheard> {
    // Catches a listing answered from a set kept by the handler rather than asked of the root, so it misses a tool
    // offered or withdrawn since; a revision not passed on, with which a call written for the listing is refused; and a
    // descriptor whose fields are crossed with the sheet's.
    let (mut harness, _) = rig()?;
    assert_eq!(listed(&mut harness)?, ToolsListed { revision: 0, tools: Vec::new() });

    offer(&mut harness, sheets())?;
    let offered = ToolsListed { revision: 1, tools: sheets().iter().map(descriptor).collect() };
    assert_eq!(listed(&mut harness)?, offered);

    withdraw(&mut harness, text!("snap"))?;
    let withdrawn = ToolsListed { revision: 2, tools: vec![descriptor(&ToolSheet::json_spec::<Say>())] };
    assert_eq!(listed(&mut harness)?, withdrawn);

    Ok(())
}

#[test]
fn a_call_is_asked_of_its_worker_as_the_owner_s_and_answered_with_its_value_its_image_or_its_refusal()
-> Result<(), Unheard> {
    // Catches a call's input not handed to the worker whole, a call asked of another tool or as another caller, an
    // output's or an image's blob handed back unread or emptied, and a refusal answered as anything but its words.
    let (mut harness, _) = rig()?;
    offer(&mut harness, sheets())?;
    let say = Say { text: text!("hello") };
    let said = Said { length: 5 };

    let valued = run::<Call>(&mut harness, &call_of(text!("measure"), Some(1), &say)?)?;
    let call = served(&mut harness)?;
    assert_eq!((call.request.tool.clone(), call.request.caller), (text!("measure"), Caller::Owner));
    assert_eq!(input::<Say>(&mut harness, &call)?, say);
    answer_output(&mut harness, call, to_bytes(&said)?)?;
    assert_eq!(result::<ToolOutcome>(&mut harness, valued)?, ToolOutcome::Output(to_bytes(&said)?));

    let pictured = run::<Call>(&mut harness, &call_of(text!("snap"), Some(1), &Frame { number: 3 })?)?;
    let call = served(&mut harness)?;
    assert_eq!(input::<Frame>(&mut harness, &call)?, Frame { number: 3 });
    answer_image(&mut harness, call, b"\x89PNG frame".to_vec(), text!("frame 3"))?;
    let image = ToolOutcome::Image { png: b"\x89PNG frame".to_vec(), text: text!("frame 3") };
    assert_eq!(result::<ToolOutcome>(&mut harness, pictured)?, image);

    let refused = run::<Call>(&mut harness, &call_of(text!("measure"), Some(1), &say)?)?;
    let call = served(&mut harness)?;
    answer_refused(&mut harness, call, text!("too tired"))?;
    assert_eq!(result::<ToolOutcome>(&mut harness, refused)?, ToolOutcome::Refused(text!("too tired")));

    let unknown = run::<Call>(&mut harness, &call_of(text!("nothing"), Some(1), &say)?)?;
    let none = ToolOutcome::Refused(text!("the engine holds no tool named nothing"));
    assert_eq!(result::<ToolOutcome>(&mut harness, unknown)?, none);

    Ok(())
}

#[test]
fn calls_at_once_are_each_answered_their_own_whatever_order_their_worker_answers_in() -> Result<(), Unheard> {
    // Catches effects served one at a time, so a second waits on the first, and two effects' answers crossed, or one
    // lost, when the worker answers them in another order than they were asked.
    let (mut harness, _) = rig()?;
    offer(&mut harness, sheets())?;
    let first = run::<Call>(&mut harness, &call_of(text!("measure"), None, &Say { text: text!("hello") })?)?;
    let first_call = served(&mut harness)?;
    let second = run::<Call>(&mut harness, &call_of(text!("measure"), None, &Say { text: text!("hi") })?)?;
    let second_call = served(&mut harness)?;
    assert_eq!(input::<Say>(&mut harness, &second_call)?, Say { text: text!("hi") });

    answer_output(&mut harness, second_call, to_bytes(&Said { length: 2 })?)?;
    answer_output(&mut harness, first_call, to_bytes(&Said { length: 5 })?)?;

    assert_eq!(result::<ToolOutcome>(&mut harness, first)?, ToolOutcome::Output(to_bytes(&Said { length: 5 })?));
    assert_eq!(result::<ToolOutcome>(&mut harness, second)?, ToolOutcome::Output(to_bytes(&Said { length: 2 })?));

    Ok(())
}

#[test]
fn a_call_of_a_set_changed_since_is_refused_and_one_naming_no_revision_calls_the_set_last_heard() -> Result<(), Unheard>
{
    // Catches a revision the program names replaced by the handler's, so bytes written for a schema withdrawn since
    // reach the tool offered again under its name; and a call naming none asked of a revision the handler never
    // heard, as its first, so every such call after the set changes is refused.
    let (mut harness, _) = rig()?;
    offer(&mut harness, sheets())?;
    withdraw(&mut harness, text!("measure"))?;
    offer(&mut harness, vec![ToolSheet::json_spec::<Say>()])?;
    let say = Say { text: text!("hello") };

    let stale = run::<Call>(&mut harness, &call_of(text!("measure"), Some(1), &say)?)?;
    let changed = ToolOutcome::Refused(text!("the engine's tools have changed since revision 1: read them again"));
    assert_eq!(result::<ToolOutcome>(&mut harness, stale)?, changed);
    assert_eq!(harness.rest(), Vec::new(), "no worker was asked");

    for revision in [Some(3), None] {
        let current = run::<Call>(&mut harness, &call_of(text!("measure"), revision, &say)?)?;
        let call = served(&mut harness)?;
        answer_output(&mut harness, call, to_bytes(&Said { length: 5 })?)?;
        let output = ToolOutcome::Output(to_bytes(&Said { length: 5 })?);
        assert_eq!(result::<ToolOutcome>(&mut harness, current)?, output, "revision {revision:?}");
    }

    Ok(())
}

#[test]
fn a_typed_call_names_its_spec_s_tool_and_reads_its_output_as_the_spec_says() -> Result<(), Unheard> {
    // Catches a typed call that names another tool than its spec, writes its input otherwise than the worker reads it,
    // or names a revision it never read; an output read as another type, or an image as a value; and a refusal lost
    // as some other failure.
    let (mut harness, _) = rig()?;
    offer(&mut harness, sheets())?;

    let measured = run::<Measure>(&mut harness, &Say { text: text!("hello") })?;
    let call = served(&mut harness)?;
    assert_eq!(call.request.tool, text!("measure"));
    assert_eq!(input::<Say>(&mut harness, &call)?, Say { text: text!("hello") });
    answer_output(&mut harness, call, to_bytes(&Said { length: 5 })?)?;
    assert_eq!(result::<Typed>(&mut harness, measured)?, Typed::Said(Said { length: 5 }));

    let snapped = run::<Snap>(&mut harness, &Frame { number: 3 })?;
    let call = served(&mut harness)?;
    assert_eq!(call.request.tool, text!("snap"));
    answer_image(&mut harness, call, b"\x89PNG frame".to_vec(), text!("frame 3"))?;
    let image = Typed::Image { png: b"\x89PNG frame".to_vec(), text: text!("frame 3") };
    assert_eq!(result::<Typed>(&mut harness, snapped)?, image);

    let refused = run::<Measure>(&mut harness, &Say { text: text!("hello") })?;
    let call = served(&mut harness)?;
    answer_refused(&mut harness, call, text!("too tired"))?;
    assert_eq!(result::<Typed>(&mut harness, refused)?, Typed::Refused(text!("too tired")));

    Ok(())
}

#[test]
fn a_typed_call_answered_otherwise_than_its_spec_says_is_an_error_and_not_a_wrong_output() -> Result<(), Unheard> {
    // Catches an image read as a value's bytes, a value's bytes handed back as an image, and bytes that do not read as
    // the output, or read with bytes over, taken as an output anyway.
    let (mut harness, _) = rig()?;
    offer(&mut harness, sheets())?;

    let pictured = run::<Measure>(&mut harness, &Say { text: text!("hello") })?;
    let call = served(&mut harness)?;
    answer_image(&mut harness, call, b"\x89PNG".to_vec(), text!("not a length"))?;
    assert_eq!(result::<Typed>(&mut harness, pictured)?, Typed::UnexpectedImage);

    let valued = run::<Snap>(&mut harness, &Frame { number: 3 })?;
    let call = served(&mut harness)?;
    answer_output(&mut harness, call, to_bytes(&Said { length: 5 })?)?;
    assert_eq!(result::<Typed>(&mut harness, valued)?, Typed::UnexpectedValue);

    for unreadable in [vec![5], [to_bytes(&Said { length: 5 })?, vec![0]].concat()] {
        let garbled = run::<Measure>(&mut harness, &Say { text: text!("hello") })?;
        let call = served(&mut harness)?;
        answer_output(&mut harness, call, unreadable)?;
        assert_eq!(result::<Typed>(&mut harness, garbled)?, Typed::Undecodable);
    }

    Ok(())
}

#[test]
fn an_effect_of_another_kind_is_denied_and_one_that_does_not_read_is_failed() -> Result<(), Unheard> {
    // Catches a call of another kind's key, relayed for the call's id, served as a call; bytes that do not read taken
    // as a listing, or as another kind; and either left unanswered, so its run waits for good.
    let (mut harness, _) = rig()?;
    offer(&mut harness, sheets())?;
    let request = call_of(text!("measure"), None, &Say { text: text!("hello") })?;

    let mislabeled = run::<Mislabel>(&mut harness, &request)?;
    let denied = fault(&mut harness, mislabeled)?;
    assert_eq!(denied.reason, FaultReason::DisallowedEffect, "{}", denied.detail);

    let garbled = run::<Garble>(&mut harness, &request)?;
    let failed = fault(&mut harness, garbled)?;
    assert_eq!(failed.reason, FaultReason::Failed, "{}", failed.detail);
    assert_eq!(harness.rest(), Vec::new(), "no worker was asked");

    Ok(())
}

#[test]
fn an_effect_mailed_by_any_but_the_driver_is_refused_and_no_tool_is_called() -> Result<(), Unheard> {
    // Catches a handler that serves whoever mails it an effect, so an actor that is not the driver, or a guest that
    // names its type, calls the engine's tools as their owner without any program asking.
    let (mut harness, effects) = rig()?;
    offer(&mut harness, sheets())?;
    let request = call_of(text!("measure"), None, &Say { text: text!("hello") })?;
    let call = EffectCall {
        kind_key: CallToolRequest::KEY,
        kind_id: KindId::of::<CallToolRequest>(),
        payload: to_bytes(&request)?,
    };
    let effect = HandleEffect { call: harness.put(to_bytes(&call)?)? };

    // The handler as the driver holds it, by the protocol it registered: an `ActorRef` of its type does not build.
    let asked = harness.ask(effects.protocol::<EffectHandler>(), &effect)?;

    assert_eq!(harness.answer(asked)?, Answered::No(Unanswered::Unreadable));
    settle(&mut harness);
    assert_eq!(harness.rest(), Vec::new(), "no worker was asked");

    Ok(())
}
