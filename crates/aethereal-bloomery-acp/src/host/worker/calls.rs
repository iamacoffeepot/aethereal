//! A worker's tool calls, as `Mcp` forwards them from its agent (ADR-0037, ADR-0069 §4–5, ADR-0070): each admitted by
//! the slots it touches, its arguments encoded with the slots' references, its program requested through the journal
//! and run by the driver, its result decoded into the text the agent is shown and the slots it fills, and its
//! settlement recorded as `ToolCallSettled` before the call is answered.

use super::Commit;
use super::{AcpSession, Fetching, Toolbox, Turning};
use crate::host::locks::{Admission, Footprint};
use crate::mail::{RunEnded, RunOutcome};
use aethereal_actor::{Answered, Fault, Held, Reply, Turn, path};
use aethereal_bloomery_journal::{ArtifactRead, Batch, Blob, Cause, ErasedRef, Journal, ReadArtifact, Seq};
use aethereal_bloomery_llm::codec::{decode_tool_result, encode_tool_input};
use aethereal_bloomery_llm::{MediaRef, MediaType, SlotDecl, SlotName, ToolCallInput, ToolCallSettled, ToolName};
use aethereal_bloomery_program::{Requested, decode};
use aethereal_data::{Bound, Budget, Digest, Json, Plain, Str, read_json, text, write_json_string};
use aethereal_tools::{Call, Called, Caller};
use core::str;
use std::collections::BTreeMap;

/// The most bytes the codec writes and reads for one call or result.
const CODEC_BUDGET_BYTES: usize = 1 << 20;

/// Where a call stands.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
enum Stage {
    /// It waits for an earlier call on a slot it touches to settle.
    Waiting,
    /// Its request is being appended.
    Requesting,
    /// Its program runs, requested at `request`.
    Running { request: Seq },
    /// Its result is being read.
    Reading,
    /// Its settlement is being appended: once it commits, the agent is answered `text`, or with the PNG `image` once
    /// read from the journal.
    Settling { text: Str, is_error: bool, image: Option<Digest> },
    /// Its PNG attachment is being read from the journal before answering `Mcp` with `Called::Image`.
    ReadingImage { text: Str },
}

/// What a call settled as, ready to be recorded as [`ToolCallSettled`].
struct Settlement {
    content: Str,
    attachments: Vec<MediaRef>,
    is_error: bool,
    slot_updates: BTreeMap<SlotName, ErasedRef>,
}

impl Settlement {
    /// A call that failed with `detail`.
    fn error(detail: Str) -> Self {
        Self { content: detail, attachments: Vec::new(), is_error: true, slot_updates: BTreeMap::new() }
    }
}

/// One call of a tool the agent made, held until it settles.
#[derive(Bound)]
pub struct Pending {
    held: Held<Called>,
    tool: ToolName,
    tool_use_id: Str,
    arguments: Json,
    stage: Stage,
}

impl Pending {
    /// The answer it holds.
    pub fn into_held(self) -> Held<Called> {
        self.held
    }
}

impl AcpSession {
    /// A call of the tool `call.tool` the agent made, its arguments' JSON text the call's input: refused at once when
    /// it is not of the session's scope, no prompt runs, the name is no tool's name, or the arguments are not JSON;
    /// otherwise held, and run once the slots it touches let it.
    pub(super) fn take_call(&mut self, call: &Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        // `Mcp` forwards a call only from the scope it was offered in; one from any other caller is no agent's of this
        // session.
        if call.caller != (Caller::Scoped { scope: self.scope }) {
            return Ok(Reply::Now(Called::Refused(text!("the call is not of the session's scope"))));
        }
        if let Some(reply) = self.try_take_colony_call(call, turn)? {
            return Ok(reply);
        }
        if let Some(reply) = self.try_take_stage_call(call, turn)? {
            return Ok(reply);
        }
        let running = matches!(self.turning, Turning::Running { .. } | Turning::Finishing { .. });
        if !running {
            return Ok(Reply::Now(Called::Refused(text!("no prompt of the session runs"))));
        }
        let Ok(tool) = ToolName::parse(&call.tool) else {
            return Ok(Reply::Now(Called::Refused(text!("the session offers no tool {}", call.tool))));
        };
        let input = str::from_utf8(turn.read(&call.input)).map(|text| Json::parse(text, &mut Budget::for_json(text)));
        let Ok(Ok(arguments)) = input else {
            return Ok(Reply::Now(Called::Refused(text!("the arguments of tool {tool} are not JSON"))));
        };
        let number = self.next;
        self.next += 1;
        let trigger = self.turning.trigger().map_or(0, Seq::value);
        let footprint = self.opened.tools.iter().find(|offer| offer.tool_name == tool).map(Footprint::of);
        let (held, later) = turn.hold();
        let tool_use_id = text!("acp_{trigger}_{number}");
        self.calls.insert(number, Pending { held, tool, tool_use_id, arguments, stage: Stage::Waiting });

        let admission = self.locks.admit(number, footprint.unwrap_or_default());
        if admission == Admission::Runs {
            self.run_call(number, turn)?;
        }

        Ok(Reply::Later(later))
    }

    /// Runs the call `number`, which its slots let run: its arguments encoded with the slots' references, its input
    /// staged, and its program requested, caused by the prompt; or, when the session offers no such tool or the
    /// arguments do not fit, settled as an error the model may correct.
    fn run_call(&mut self, number: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(trigger) = self.turning.trigger() else {
            return Ok(());
        };
        let Some(call) = self.calls.get(&number) else {
            return Ok(());
        };
        let tool = call.tool.clone();
        let Some(offer) = self.opened.tools.iter().find(|offer| offer.tool_name == tool) else {
            return self.settle(
                number,
                Cause::Entry(trigger),
                Settlement::error(text!("the session offers no tool {tool}")),
                turn,
            );
        };
        let Toolbox::Ready { manifests, .. } = &self.toolbox else {
            return Ok(());
        };
        let Some(manifest) = manifests.get(&offer.program) else {
            return self.settle(
                number,
                Cause::Entry(trigger),
                Settlement::error(text!("no manifest of tool {tool}")),
                turn,
            );
        };
        let encoded =
            encode_tool_input(offer, manifest, &call.arguments, &self.slots, &mut Budget::new(CODEC_BUDGET_BYTES));
        let encoded = match encoded {
            Ok(encoded) => encoded,
            Err(error) => {
                let detail = text!("the arguments do not fit tool {tool}: {error}");
                return self.settle(number, Cause::Entry(trigger), Settlement::error(detail), turn);
            }
        };
        let mut batch = Batch::new();
        let program = offer.program;
        let input = match batch.stage_erased(manifest.input.clone(), encoded.payload, encoded.citations) {
            Ok(input) => input,
            Err(error) => {
                let detail = text!("the input of tool {tool} does not stage: {error:?}");
                return self.settle(number, Cause::Entry(trigger), Settlement::error(detail), turn);
            }
        };
        batch.event(&Requested { program, input }, Cause::Entry(trigger))?;
        if let Some(call) = self.calls.get_mut(&number) {
            call.stage = Stage::Requesting;
        }

        self.record(&batch, Commit::Request { call: number }, turn)
    }

    /// The call `number`'s request committed at `request`: its run is awaited, or taken at once when it was told
    /// first.
    pub(super) fn requested(&mut self, number: u64, request: Seq, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(call) = self.calls.get_mut(&number) else {
            return Ok(());
        };
        call.stage = Stage::Running { request };
        let Some(outcome) = self.early.remove(&request) else {
            return Ok(());
        };

        self.take_run_end(RunEnded { request, outcome }, turn)
    }

    /// A run a call requested ended: its result is read to be decoded, or its fault settled as the call's error.
    pub(super) fn take_run_end(&mut self, ended: RunEnded, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let RunEnded { request, outcome } = ended;
        let found = self.calls.iter().find(|(_, call)| call.stage == Stage::Running { request });
        let Some((&number, _)) = found else {
            self.early.insert(request, outcome);
            return Ok(());
        };
        match outcome {
            RunOutcome::Result { at, result } => {
                if let Some(call) = self.calls.get_mut(&number) {
                    call.stage = Stage::Reading;
                }
                let fetching = Fetching::Result { call: number, at, result };
                turn.to(path::<Journal>(())).ask(&ReadArtifact { digest: result.digest() }, &fetching)?;
                Ok(())
            }
            RunOutcome::Fault { at, detail } => self.settle(number, Cause::Entry(at), Settlement::error(detail), turn),
        }
    }

    /// The result of the call `number`, made at `at`, read: decoded into the text the agent is shown and the slots it
    /// fills, which the session takes at once, so a call admitted after it reads them; or, when it does not decode, an
    /// error the model reads.
    pub(super) fn take_result(
        &mut self,
        number: u64,
        at: Seq,
        result: ErasedRef,
        answered: Answered<ArtifactRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(call) = self.calls.get(&number) else {
            return Ok(());
        };
        let bytes = match answered {
            Answered::Yes(ArtifactRead::Found { payload, .. }) => Ok(turn.read(&payload).to_vec()),
            Answered::Yes(ArtifactRead::Missing) => Err(text!("the journal keeps no result of the tool")),
            Answered::Yes(ArtifactRead::Corrupt) => {
                Err(text!("the journal's copy of the tool's result is not the one recorded"))
            }
            Answered::Yes(ArtifactRead::Failed) => Err(text!("the journal failed to read the tool's result")),
            Answered::No(unanswered) => Err(text!("the tool's result was not read: {unanswered:?}")),
        };
        let offer = self.opened.tools.iter().find(|offer| offer.tool_name == call.tool);
        let manifest = match (&self.toolbox, offer) {
            (Toolbox::Ready { manifests, .. }, Some(offer)) => {
                manifests.get(&offer.program).map(|manifest| (offer, manifest))
            }
            _ => None,
        };
        let decoded = bytes.and_then(|bytes| {
            let (offer, manifest) = manifest.ok_or_else(|| text!("no manifest of tool {}", call.tool))?;
            decode_tool_result(
                offer,
                manifest,
                result,
                &bytes,
                &self.slots,
                self.opened.max_tool_result_bytes,
                &mut Budget::new(CODEC_BUDGET_BYTES),
            )
            .map_err(|error| text!("the tool's result does not read: {error}"))
        });
        match decoded {
            Ok(decoded) => {
                for (name, reference) in &decoded.slot_updates {
                    if let Some(slot) = self.slots.get_mut(name) {
                        *slot = SlotDecl::Filled(*reference);
                    }
                }
                let outcome = Settlement {
                    content: decoded.content,
                    attachments: decoded.attachments,
                    is_error: false,
                    slot_updates: decoded.slot_updates,
                };
                self.settle(number, Cause::Entry(at), outcome, turn)
            }
            Err(detail) => self.settle(number, Cause::Entry(at), Settlement::error(detail), turn),
        }
    }

    /// Records the call `number`'s settlement, caused by `cause`: the agent is answered once it commits.
    fn settle(
        &mut self,
        number: u64,
        cause: Cause,
        outcome: Settlement,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(call) = self.calls.get_mut(&number) else {
            return Ok(());
        };
        let image = outcome
            .attachments
            .iter()
            .rfind(|media| media.media_type == MediaType::ImagePng)
            .map(|media| media.data.digest());
        let settled = ToolCallSettled {
            session: self.opened.session.clone(),
            tool_use_id: call.tool_use_id.clone(),
            tool_name: call.tool.clone(),
            input: ToolCallInput::from_json(&call.arguments),
            content: outcome.content.clone(),
            attachments: outcome.attachments,
            is_error: outcome.is_error,
            slot_updates: outcome.slot_updates,
        };
        call.stage = Stage::Settling { text: outcome.content, is_error: outcome.is_error, image };
        let mut batch = Batch::new();
        batch.event(&settled, cause)?;

        self.record(&batch, Commit::Settled { call: number }, turn)
    }

    /// The call `number`'s settlement committed: when it carries a PNG attachment, its blob is read before answering
    /// `Mcp` with an image; otherwise the agent is answered at once, the calls its slots held back run, and the
    /// prompt's end is recorded once it was the last.
    pub(super) fn settled(&mut self, number: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(Stage::Settling { text, is_error, image }) = self.calls.get(&number).map(|call| call.stage.clone())
        else {
            return Ok(());
        };
        if !is_error
            && let Some(digest) = image
            && let Some(call) = self.calls.get_mut(&number)
        {
            call.stage = Stage::ReadingImage { text };
            turn.to(path::<Journal>(())).ask(&ReadArtifact { digest }, &Fetching::ResultImage { call: number })?;
            return Ok(());
        }

        self.answer_call(number, text, is_error, turn)
    }

    /// The PNG attachment of settled call `number` was read from the journal: answers `Mcp` with `Called::Image`, or
    /// refuses the call when the blob cannot be read.
    pub(super) fn take_result_image(
        &mut self,
        number: u64,
        answered: Answered<ArtifactRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(Stage::ReadingImage { text }) = self.calls.get(&number).map(|call| call.stage.clone()) else {
            return Ok(());
        };
        let blob = match answered {
            Answered::Yes(ArtifactRead::Found { payload, .. }) => decode::<Blob>(turn.read(&payload)).ok(),
            Answered::Yes(_) | Answered::No(_) => None,
        };
        let Some(Blob(png)) = blob else {
            return self.answer_call(
                number,
                text!("the tool's image attachment does not read from the journal"),
                true,
                turn,
            );
        };
        let Some(call) = self.calls.remove(&number) else {
            return Ok(());
        };
        let called = Called::image(turn, png, text);
        turn.answer(call.held, &called)?;
        for started in self.locks.release(number) {
            self.run_call(started, turn)?;
        }

        self.finish(turn)
    }

    /// Answers the call `number` with `text`, an error when `is_error`, forgets it, runs each call it held back, and
    /// records the prompt's end once it was the last.
    pub(super) fn answer_call(
        &mut self,
        number: u64,
        text: Str,
        is_error: bool,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(call) = self.calls.remove(&number) else {
            return Ok(());
        };
        let called = if is_error {
            Called::Refused(text)
        } else {
            Called::output(turn, json_of(&text))
        };
        turn.answer(call.held, &called)?;
        for started in self.locks.release(number) {
            self.run_call(started, turn)?;
        }

        self.finish(turn)
    }
}

/// The JSON a call answers `Mcp` with, whose text the agent is shown as the model of an API session is shown `text`:
/// `text` itself when it is one JSON value, as a result shown whole is; otherwise `text` as a JSON string, as `ok`, or
/// a result cut short, is not one.
fn json_of(text: &str) -> Vec<u8> {
    if read_json(text, &mut Budget::for_json(text)).is_ok() {
        return text.as_bytes().to_vec();
    }
    let mut written = String::with_capacity(text.len() + 2);
    write_json_string(text, &mut written);

    written.into_bytes()
}
