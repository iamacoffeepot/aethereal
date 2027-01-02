//! A worker's prompt: its attachments read, sent to the agent, what the agent says gathered and streamed, its
//! permission requests answered, and its end recorded once its calls have settled (ADR-0069 §6, ADR-0070).

use super::Commit;
use super::tools::LinkRecycle;
use super::{
    AcpSession, Attachment, CompactMode, Fetching, Link, Linking, TurnInterrupt, Turning, WorkerExternalSession,
};
use crate::Verdict;
use crate::mail::{CompactSettled, RunPrompt};
use crate::stream::{AcpStreamEvent, StreamEvent};
use crate::telemetry::TurnTarget;
use crate::telemetry::{TurnTrace, elapsed_millis};
use aethereal_acp::protocol::{
    AcpStopReason, CancelParams, PermissionRequest, PromptContent, PromptParams, Prompted, RequestFailure,
    SessionUpdate,
};
use aethereal_acp::{AcpEvent, AnswerPermission, Cancel, Prompt};
use aethereal_actor::{Answered, Fault, Level, Turn, path};
use aethereal_bloomery_journal::{ArtifactRead, Batch, Blob, Cause, Journal, ReadArtifact, Seq};
use aethereal_bloomery_llm::{
    ContentBlock, MediaType, Message, Role, SessionCompacted, SessionFaulted, TurnCompleted, TurnStopReason,
};
use aethereal_bloomery_program::decode;
use aethereal_data::{Str, base64, text};
use core::mem;
use std::collections::BTreeMap;

impl AcpSession {
    /// Takes the prompt its session took: reads its attachments and the session's tools, and starts the agent when
    /// none runs. An attachment the agent could not be sent faults the session before anything runs.
    pub(super) fn start_prompt(&mut self, run: RunPrompt, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.turning != Turning::Idle {
            return Ok(());
        }
        let RunPrompt { trigger, prompted } = run;
        let mut attachments = Vec::with_capacity(prompted.attachments.len());
        let started_at = turn.now();
        for media in &prompted.attachments {
            let Some(mime_type) = image_type(media.media_type) else {
                self.turning =
                    Turning::Starting { trigger, prompted: prompted.clone(), attachments: Vec::new(), started_at };
                let detail = text!("the agent is sent images alone, and an attachment is {:?}", media.media_type);
                return self.fault(detail, turn);
            };
            attachments.push(Attachment::Reading { mime_type: Str::from_static(mime_type) });
        }
        for (index, media) in prompted.attachments.iter().enumerate() {
            let index = u32::try_from(index).unwrap_or(u32::MAX);
            turn.to(path::<Journal>(()))
                .ask(&ReadArtifact { digest: media.data.digest() }, &Fetching::Attachment { index })?;
        }
        self.turning = Turning::Starting { trigger, prompted, attachments, started_at };
        self.read_tools(turn)?;

        self.advance(turn)
    }

    /// An attachment's blob read: kept in Base64, as the agent is sent it.
    pub(super) fn take_attachment(
        &mut self,
        index: u32,
        answered: Answered<ArtifactRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Turning::Starting { attachments, .. } = &mut self.turning else {
            return Ok(());
        };
        let Some(attachment) = attachments.get_mut(usize::try_from(index).unwrap_or(usize::MAX)) else {
            return Ok(());
        };
        let Attachment::Reading { mime_type } = attachment else {
            return Ok(());
        };
        let blob = match answered {
            Answered::Yes(ArtifactRead::Found { payload, .. }) => decode::<Blob>(turn.read(&payload)).ok(),
            Answered::Yes(_) | Answered::No(_) => None,
        };
        let Some(Blob(bytes)) = blob else {
            return self.fault(text!("an attachment of the prompt does not read from the journal"), turn);
        };
        let mut data = String::with_capacity(base64::encoded_len(bytes.len()));
        base64::encode(&bytes, &mut data);
        *attachment =
            Attachment::Read(PromptContent::Image { data_base64: Str::from_owned(data), mime_type: mime_type.clone() });

        self.advance(turn)
    }

    /// Sends the prompt waiting, once the agent's session is open and every attachment is read: the session's system
    /// prompt ahead of the agent's first, the user's text, and each image.
    pub(super) fn send_prompt(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Link::Ready { connection, external, capabilities, fresh, .. } = &mut self.link else {
            return Ok(());
        };
        let Turning::Starting { trigger, prompted, attachments, started_at } = &self.turning else {
            return Ok(());
        };
        let images: Option<Vec<PromptContent>> = attachments
            .iter()
            .map(|attachment| match attachment {
                Attachment::Read(content) => Some(content.clone()),
                Attachment::Reading { .. } => None,
            })
            .collect();
        let Some(images) = images else {
            return Ok(());
        };
        if !images.is_empty() && !capabilities.prompt_image {
            return self
                .fault(text!("the agent {} takes no images, and the prompt attaches some", self.agent.agent), turn);
        }

        let system = &self.opened.system;
        let mut content = Vec::with_capacity(images.len() + 3);
        if *fresh && !system.is_empty() {
            content.push(PromptContent::Text(system.clone()));
        }
        if *fresh && !self.pending_compaction_summary.is_empty() {
            let summary = mem::take(&mut self.pending_compaction_summary);
            content.push(PromptContent::Text(text!(
                "[Compacted session summary]
{summary}"
            )));
        }
        content.push(PromptContent::Text(prompted.content.clone()));
        content.extend(images);
        *fresh = false;
        let (connection, trigger, started_at) = (*connection, *trigger, *started_at);
        let now = turn.now();
        let setup_millis = elapsed_millis(now, started_at);
        turn.to(connection).ask(&Prompt(PromptParams { session_id: external.clone(), content }), &Linking)?;
        self.turning = Turning::Running {
            trigger,
            chunks: Vec::new(),
            tool_names: BTreeMap::new(),
            trace: TurnTrace::start(now, setup_millis),
            interrupted: TurnInterrupt::Active,
        };

        Ok(())
    }

    /// What the agent says or asks as it runs: its message gathered, every update and stderr line streamed, its
    /// permission requests answered by the policy, and its connection's end taken.
    pub(super) fn take_event(&mut self, event: AcpEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let streamed = match event {
            AcpEvent::Update(update) => {
                let now = turn.now();
                if let SessionUpdate::CurrentModeUpdate { mode_id, .. } = &update
                    && let Link::Ready { mode, .. } = &mut self.link
                {
                    *mode = Some(mode_id.clone());
                }
                match &mut self.turning {
                    Turning::Running { chunks, tool_names, trace, .. } => match &update {
                        SessionUpdate::AgentMessageChunk { text, .. } => {
                            chunks.push(text.clone());
                            trace.record_message(now, text);
                        }
                        SessionUpdate::AgentThoughtChunk { text, .. } => {
                            trace.record_thought(now, text);
                        }
                        SessionUpdate::ToolCall { tool_call_id, name, title, status, .. } => {
                            if let Some(name) = name {
                                tool_names.insert(tool_call_id.clone(), name.clone());
                            }
                            let label = name.clone().unwrap_or_else(|| title.clone());
                            trace.record_tool_call(now, tool_call_id, label, status.as_ref());
                        }
                        SessionUpdate::ToolCallUpdate { tool_call_id, name, title, status, .. } => {
                            if let Some(name) = name {
                                tool_names.insert(tool_call_id.clone(), name.clone());
                            }
                            let label = name.clone().or_else(|| title.clone());
                            trace.record_tool_update(now, tool_call_id, label, status.as_ref());
                        }
                        _ => {}
                    },
                    Turning::Compacting { chunks, .. } => {
                        if let SessionUpdate::AgentMessageChunk { text, .. } = &update {
                            chunks.push(text.clone());
                        }
                        return Ok(());
                    }
                    _ => return Ok(()),
                }
                StreamEvent::Update(update)
            }
            AcpEvent::StderrLine(line) => StreamEvent::StderrLine(line),
            AcpEvent::PermissionRequested(request) => return self.take_permission(request, turn),
            AcpEvent::Disconnected { reason } => return self.disconnected(&reason, turn),
        };
        turn.to(self.root).send(&AcpStreamEvent { session: self.opened.session.clone(), event: streamed })?;

        Ok(())
    }

    /// The agent asks permission to run a tool: answered by the policy, and a refusal told to the session's
    /// subscribers at once, so whoever watches knows why the call did not run, whatever the agent says of it after.
    fn take_permission(&mut self, request: PermissionRequest, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let tracked_name = match (&self.turning, &request.tool_call_id) {
            (Turning::Running { tool_names, .. }, Some(id)) => tool_names.get(id).cloned(),
            _ => None,
        };
        let resolved_name = request.name.clone().or(tracked_name);
        let verdict = self.settings.permission_policy.verdict(&request, resolved_name.as_deref(), &self.offered());
        if let Some(connection) = self.link.connection() {
            let decision = verdict.answer(&request);
            turn.to(connection).send(&AnswerPermission { request_id: request.request_id.clone(), decision })?;
        }
        let is_denied = matches!(verdict, Verdict::Refused(_));
        if let Turning::Running { trace, .. } = &mut self.turning {
            trace.record_permission(turn.now(), request.tool_call_id.as_ref(), is_denied);
        }
        let Verdict::Refused(refusal) = verdict else {
            return Ok(());
        };
        let tool = resolved_name.or(request.title).unwrap_or_else(|| text!("a tool"));
        let event = StreamEvent::PermissionDenied { tool_call_id: request.tool_call_id, tool, refusal };
        turn.to(self.root).send(&AcpStreamEvent { session: self.opened.session.clone(), event })?;

        Ok(())
    }

    /// The agent's connection ended: a prompt it was running is faulted; between prompts the worker ends, and the
    /// next prompt starts the agent again.
    fn disconnected(
        &mut self,
        reason: &aethereal_acp::DisconnectReason,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if *reason == aethereal_acp::DisconnectReason::Closed && self.closing_links > 0 {
            self.closing_links -= 1;
            return Ok(());
        }
        self.link = Link::Closed;
        match self.turning {
            Turning::Ending => Ok(()),
            Turning::Idle => {
                self.turning = Turning::Ending;
                self.pump(turn)
            }
            Turning::Compacting { .. } => {
                self.turning = Turning::Idle;
                turn.to(self.root).send(&CompactSettled { session: self.opened.session.clone() })?;
                Ok(())
            }
            Turning::Starting { .. } | Turning::Running { .. } | Turning::Finishing { .. } => {
                self.fault(text!("the agent's connection ended: {reason:?}"), turn)
            }
        }
    }

    /// Runs summary-preserving compaction on this idle worker's live ACP connection.
    pub fn start_compact(&mut self, through_seq: Seq, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.turning != Turning::Idle {
            turn.to(self.root).send(&CompactSettled { session: self.opened.session.clone() })?;
            return Ok(());
        }
        let Link::Ready { connection, external, .. } = &self.link else {
            turn.to(self.root).send(&CompactSettled { session: self.opened.session.clone() })?;
            return Ok(());
        };
        let (mode, prompt_text) = if self.agent.agent.as_str() == "claude" {
            (CompactMode::NativeInPlace, Str::from_static("/compact"))
        } else {
            (
                CompactMode::SummarizeAndReset,
                Str::from_static(
                    "Summarize our conversation concisely for context compaction, preserving active goals, decisions,                      modified files, and next steps.",
                ),
            )
        };
        turn.to(*connection).ask(
            &Prompt(PromptParams { session_id: external.clone(), content: vec![PromptContent::Text(prompt_text)] }),
            &Linking,
        )?;
        self.turning = Turning::Compacting { through_seq, mode, chunks: Vec::new() };
        Ok(())
    }

    /// Finalizes a summary-preserving compaction turn, committing `SessionCompacted` only on success without
    /// cold-wiping context.
    fn finish_compact(&mut self, answered: Answered<Prompted>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let prev = mem::replace(&mut self.turning, Turning::Idle);
        let Turning::Compacting { through_seq, mode, chunks } = prev else {
            return Ok(());
        };
        let succeeded = matches!(
            answered,
            Answered::Yes(Prompted::Done(outcome)) if outcome.stop_reason != AcpStopReason::Cancelled
        );
        if !succeeded {
            turn.log(
                Level::Warn,
                format_args!("compaction for session {} did not complete: {answered:?}", self.opened.session),
            );
            turn.to(self.root).send(&CompactSettled { session: self.opened.session.clone() })?;
            return Ok(());
        }
        let summary_text = Str::from_owned(chunks.iter().map(Str::as_str).collect());
        let summary = match mode {
            CompactMode::NativeInPlace => {
                if summary_text.as_str().trim().is_empty() {
                    Str::from_static("Compacted in-session via /compact")
                } else {
                    summary_text
                }
            }
            CompactMode::SummarizeAndReset => {
                if summary_text.as_str().trim().is_empty() {
                    turn.log(
                        Level::Warn,
                        format_args!(
                            "compaction summary for session {} was empty; preserving live session",
                            self.opened.session
                        ),
                    );
                    turn.to(self.root).send(&CompactSettled { session: self.opened.session.clone() })?;
                    return Ok(());
                }
                self.pending_compaction_summary = summary_text.clone();
                self.bound_external_session = WorkerExternalSession::Unbound;
                self.close_link(turn)?;
                summary_text
            }
        };
        let summary_messages = vec![Message { role: Role::Assistant, content: vec![ContentBlock::Text(summary)] }];
        let mut batch = Batch::new();
        batch.event(
            &SessionCompacted { session: self.opened.session.clone(), summary_messages, through_seq },
            Cause::Seed,
        )?;
        self.record(&batch, Commit::Recorded, turn)
    }

    /// The agent ended the prompt: its end is recorded once the calls it made have settled.
    pub(super) fn take_prompted(
        &mut self,
        answered: Answered<Prompted>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if matches!(self.turning, Turning::Compacting { .. }) {
            return self.finish_compact(answered, turn);
        }
        if !matches!(self.turning, Turning::Running { .. }) {
            return Ok(());
        }
        let outcome = match answered {
            Answered::Yes(Prompted::Done(outcome)) => outcome,
            // A login that expired since the session opened. The prompt is not sent again, as the agent may have acted
            // on part of it: it stays in the journal, and whoever wrote it sends it again once logged in.
            Answered::Yes(Prompted::Failed(RequestFailure::Rpc(error))) if error.is_auth_required() => {
                return self.require_sign_in(&error, turn);
            }
            Answered::Yes(Prompted::Failed(failure)) => {
                return self.fault(text!("the prompt failed: {failure}"), turn);
            }
            Answered::No(unanswered) => return self.fault(text!("the prompt was not answered: {unanswered:?}"), turn),
        };
        let was_interrupted = matches!(self.turning, Turning::Running { interrupted: TurnInterrupt::Interrupted, .. });
        // A turn cancelled without an explicit client interrupt was cancelled by the agent itself, and nothing says
        // what it left done.
        if outcome.stop_reason == AcpStopReason::Cancelled && !was_interrupted {
            return self.fault(text!("the agent cancelled the prompt itself"), turn);
        }
        let Turning::Running { trigger, chunks, trace, .. } = mem::replace(&mut self.turning, Turning::Idle) else {
            return Ok(());
        };
        let (model, mode) = match &self.link {
            Link::Ready { model, mode, .. } => (model.clone(), mode.clone()),
            _ => (None, None),
        };
        let target = TurnTarget {
            agent: Str::copy_str(self.agent.agent.as_str()),
            model,
            mode,
            thought_level: self.desired_thought_level,
        };
        let telemetry = trace.finish(
            self.opened.session.clone(),
            target,
            turn.now(),
            outcome.usage,
            outcome.context_tokens,
            outcome.context_limit_tokens,
        );
        self.turning = Turning::Finishing { trigger, stop: outcome.stop_reason, chunks, telemetry };

        self.finish(turn)
    }

    /// Records the prompt's end and its turn telemetry once the agent has ended it and every call it made has settled.
    pub(super) fn finish(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !matches!(self.turning, Turning::Finishing { .. })
            || !self.calls.is_empty()
            || !self.stage_calls.is_empty()
            || !self.colony_calls.is_empty()
        {
            return Ok(());
        }
        let Turning::Finishing { trigger, stop, chunks, telemetry } = mem::replace(&mut self.turning, Turning::Idle)
        else {
            return Ok(());
        };
        if self.link_recycle == LinkRecycle::PendingOnIdle {
            self.recycle_idle_link_for_tool_change(turn)?;
        }
        let stop_reason = match stop {
            AcpStopReason::MaxTokens => TurnStopReason::MaxTokens,
            AcpStopReason::MaxTurnRequests => TurnStopReason::MaxTurns,
            AcpStopReason::Refusal => TurnStopReason::Refusal,
            AcpStopReason::EndTurn | AcpStopReason::Cancelled => TurnStopReason::EndTurn,
        };
        let assistant_text = Str::from_owned(chunks.iter().map(Str::as_str).collect());
        let slots = self.slots.iter().filter_map(|(name, slot)| Some((name.clone(), slot.erased_ref()?))).collect();
        let completed = TurnCompleted { session: self.opened.session.clone(), stop_reason, assistant_text, slots };
        turn.log(
            Level::Info,
            format_args!(
                "acp turn finished agent={} model={} setup_millis={} prompt_millis={} first_event_millis={:?}                  thought_bytes={} message_bytes={} observed_tools={} usage={:?}",
                telemetry.agent,
                telemetry.model.as_deref().unwrap_or("unknown"),
                telemetry.setup_millis,
                telemetry.prompt_millis,
                telemetry.first_event_millis,
                telemetry.thought_bytes,
                telemetry.message_bytes,
                telemetry.observed_tools.len(),
                telemetry.usage,
            ),
        );
        let mut batch = Batch::new();
        batch.event(&completed, Cause::Entry(trigger))?;
        batch.event(&telemetry, Cause::Entry(trigger))?;

        self.record(&batch, Commit::Recorded, turn)
    }

    /// Interrupts the active turn without ending the durable session, sending `session/cancel` when running.
    pub fn interrupt(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match &mut self.turning {
            Turning::Running { interrupted, .. } => {
                *interrupted = TurnInterrupt::Interrupted;
                if let Link::Ready { connection, external, .. } = &self.link {
                    turn.to(*connection).send(&Cancel(CancelParams { session_id: external.clone() }))?;
                }
                Ok(())
            }
            Turning::Starting { .. } => {
                let prev = mem::replace(&mut self.turning, Turning::Idle);
                let Turning::Starting { trigger, started_at, .. } = prev else {
                    return Ok(());
                };
                let (model, mode) = match &self.link {
                    Link::Ready { model, mode, .. } => (model.clone(), mode.clone()),
                    _ => (None, None),
                };
                let target = TurnTarget {
                    agent: Str::copy_str(self.agent.agent.as_str()),
                    model,
                    mode,
                    thought_level: self.desired_thought_level,
                };
                let now = turn.now();
                let telemetry = TurnTrace::start(now, elapsed_millis(now, started_at)).finish(
                    self.opened.session.clone(),
                    target,
                    now,
                    None,
                    0,
                    0,
                );
                self.turning =
                    Turning::Finishing { trigger, stop: AcpStopReason::Cancelled, chunks: Vec::new(), telemetry };
                self.finish(turn)
            }
            Turning::Idle | Turning::Compacting { .. } | Turning::Finishing { .. } | Turning::Ending => Ok(()),
        }
    }

    /// The session was cancelled: the agent's turn is cancelled, its connection closed, every call answered, and the
    /// worker ends.
    pub(super) fn stop(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let (Some(_), Link::Ready { connection, external, .. }) = (self.turning.trigger(), &self.link) {
            turn.to(*connection).send(&Cancel(CancelParams { session_id: external.clone() }))?;
        }
        self.close_link(turn)?;
        self.drop_calls(&text!("the session was cancelled"), turn)?;
        self.turning = Turning::Ending;

        self.pump(turn)
    }

    /// Ends the session on `detail`: recorded as `SessionFaulted`, caused by the prompt that was running, and the
    /// agent's connection closed.
    pub(super) fn fault(&mut self, detail: Str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.turning == Turning::Ending {
            return Ok(());
        }
        if self.turning == Turning::Idle {
            turn.log(Level::Warn, format_args!("prewarm for session {} did not finish: {detail}", self.opened.session));
            self.prewarming = false;
            return self.close_link(turn);
        }
        turn.log(Level::Warn, format_args!("the session {} faults: {detail}", self.opened.session));
        let cause = self.turning.trigger().map_or(Cause::Seed, Cause::Entry);
        self.close_link(turn)?;
        self.drop_calls(&text!("the session faulted: {detail}"), turn)?;
        self.turning = Turning::Ending;
        let mut batch = Batch::new();
        batch.event(&SessionFaulted { session: self.opened.session.clone(), detail }, cause)?;

        self.record(&batch, Commit::Recorded, turn)
    }
}

/// The MIME type an image of `media_type` is sent as: none for media the agent is not sent.
const fn image_type(media_type: MediaType) -> Option<&'static str> {
    match media_type {
        MediaType::ImagePng => Some("image/png"),
        MediaType::ImageJpeg => Some("image/jpeg"),
        MediaType::ImageWebp => Some("image/webp"),
        MediaType::ImageGif => Some("image/gif"),
        MediaType::ApplicationPdf
        | MediaType::AudioWav
        | MediaType::AudioMp3
        | MediaType::AudioOgg
        | MediaType::VideoMp4
        | MediaType::VideoWebm => None,
    }
}
