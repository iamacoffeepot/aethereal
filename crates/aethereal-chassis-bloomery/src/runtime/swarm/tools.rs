//! MCP tool handlers for [`SwarmDirector`](crate::runtime::swarm::SwarmDirector) (Bloomery ADR-0006).
//!
//! Serves the six role-fenced Swarm tools (`swarm_read_board`, `swarm_post_board`, `swarm_submit_artifact`,
//! `swarm_submit_verdict`, `swarm_propose_suggestion`, and `swarm_publish_report`) backed by durable
//! `bloomery.swarm.*` journal appends.

use crate::runtime::swarm::images::{MAX_ARTIFACT_IMAGE_BYTES, validate_artifact_image};
use crate::runtime::swarm::{
    AppendAck, ArtifactReadContext, INPUT_BYTES, PendingAppend, PendingEvent, PendingImageRead, SwarmDirector,
};
use aethereal_actor::{Answered, Fault, Reply, Turn, path};
use aethereal_bloomery_journal::{ArtifactRead, Blob, Journal, ReadArtifact};
use aethereal_bloomery_program::unpack;
use aethereal_bloomery_programs::{
    ReadArtifactImage, ReadArtifactImageOutput, SwarmBoardAck, SwarmBoardSlice, SwarmPostBoard, SwarmProposeSuggestion,
    SwarmPublishReport, SwarmReadBoard, SwarmReportAck, SwarmRequestArtifact, SwarmRequestArtifactAck,
    SwarmSubmissionAck, SwarmSubmitArtifact, SwarmSubmitVerdict, SwarmSuggestionAck, SwarmVerdictAck,
};
use aethereal_bloomery_swarm::{
    NodeId, NodeKind, NodePhase, PanelVerdict, QuorumRule, SwarmArtifactRequested, SwarmBoardPosted,
    SwarmNodeTransitioned, SwarmRunCompleted, SwarmSuggestionProposed, SwarmTasteForkRaised, SwarmVerdictRecorded,
    Verdict, VerdictKind, aggregate_panel_verdicts, format_summary_with_metrics, select_gate_visual_rounds,
};
use aethereal_data::{Budget, Digest, Str, from_bytes, text, to_bytes};
use aethereal_tools::{Call, Called, ToolSpec};

/// Dispatches an incoming `Tools` [`Call`] onto the matching Swarm MCP handler.
pub fn handle_tool_call(
    director: &mut SwarmDirector,
    call: &Call,
    turn: &mut Turn<'_, SwarmDirector>,
) -> Result<Reply<Called>, Fault> {
    match call.tool.as_str() {
        name if name == <SwarmReadBoard as ToolSpec>::NAME => handle_read_board(director, call, turn),
        name if name == <SwarmPostBoard as ToolSpec>::NAME => handle_post_board(director, call, turn),
        name if name == <SwarmSubmitArtifact as ToolSpec>::NAME => handle_submit_artifact(director, call, turn),
        name if name == <SwarmSubmitVerdict as ToolSpec>::NAME => handle_submit_verdict(director, call, turn),
        name if name == <SwarmProposeSuggestion as ToolSpec>::NAME => handle_propose_suggestion(director, call, turn),
        name if name == <SwarmPublishReport as ToolSpec>::NAME => handle_publish_report(director, call, turn),
        name if name == <SwarmRequestArtifact as ToolSpec>::NAME => handle_request_artifact(director, call, turn),
        name if name == <ReadArtifactImage as ToolSpec>::NAME => handle_read_artifact_image(director, call, turn),
        _ => Ok(Reply::Now(Called::Refused(text!("SwarmDirector has no tool named `{}`", call.tool)))),
    }
}

fn handle_read_board(
    director: &SwarmDirector,
    call: &Call,
    turn: &mut Turn<'_, SwarmDirector>,
) -> Result<Reply<Called>, Fault> {
    let input = turn.read(&call.input);
    let request = match from_bytes::<SwarmReadBoard>(input, &mut Budget::new(INPUT_BYTES)) {
        Ok(request) => request,
        Err(fault) => return Ok(Reply::Now(Called::Refused(text!("invalid `swarm_read_board` input: {fault}")))),
    };

    let Some(state) = director.runs.get(&request.run_id) else {
        return Ok(Reply::Now(Called::Refused(text!("unknown swarm run `{}`", request.run_id.as_str()))));
    };

    let max_items = usize::try_from(request.limit).unwrap_or(usize::MAX);
    let posts: Vec<SwarmBoardPosted> =
        state.board.iter().filter(|post| post.seq > request.since_seq).take(max_items).cloned().collect();
    let head_seq = posts.last().map_or(request.since_seq, |post| post.seq);
    let slice = SwarmBoardSlice { posts, head_seq };
    let bytes = to_bytes(&slice)?;
    Ok(Reply::Now(Called::output(turn, bytes)))
}

fn handle_post_board(
    director: &mut SwarmDirector,
    call: &Call,
    turn: &mut Turn<'_, SwarmDirector>,
) -> Result<Reply<Called>, Fault> {
    let input = turn.read(&call.input);
    let request = match from_bytes::<SwarmPostBoard>(input, &mut Budget::new(INPUT_BYTES)) {
        Ok(request) => request,
        Err(fault) => return Ok(Reply::Now(Called::Refused(text!("invalid `swarm_post_board` input: {fault}")))),
    };

    if !director.runs.contains_key(&request.run_id) {
        return Ok(Reply::Now(Called::Refused(text!("unknown swarm run `{}`", request.run_id.as_str()))));
    }

    let seq = director.alloc_board_seq(&request.run_id);
    let author = if request.kind.as_str() == "owner" {
        Str::from_static("owner")
    } else {
        Str::from_static("worker")
    };
    let event = SwarmBoardPosted {
        run_id: request.run_id,
        seq,
        author,
        kind: request.kind,
        body: request.body,
        artifact_digests: request.artifact_digests,
    };
    let output_bytes = to_bytes(&SwarmBoardAck { seq })?;
    let (held, later) = turn.hold();
    director.enqueue_append(
        PendingAppend {
            events: vec![PendingEvent::BoardPosted(event)],
            ack: AppendAck::ToolCall { held, output_bytes },
        },
        turn,
    )?;
    Ok(Reply::Later(later))
}

fn handle_submit_artifact(
    director: &mut SwarmDirector,
    call: &Call,
    turn: &mut Turn<'_, SwarmDirector>,
) -> Result<Reply<Called>, Fault> {
    let input = turn.read(&call.input);
    let request = match from_bytes::<SwarmSubmitArtifact>(input, &mut Budget::new(INPUT_BYTES)) {
        Ok(request) => request,
        Err(fault) => {
            return Ok(Reply::Now(Called::Refused(text!("invalid `swarm_submit_artifact` input: {fault}"))));
        }
    };

    let Some(state) = director.runs.get(&request.run_id) else {
        return Ok(Reply::Now(Called::Refused(text!("unknown swarm run `{}`", request.run_id.as_str()))));
    };
    if state.graph.node(&request.node_id).is_none() {
        return Ok(Reply::Now(Called::Refused(text!(
            "unknown node `{}` in run `{}`",
            request.node_id.as_str(),
            request.run_id.as_str()
        ))));
    }

    let mut artifact_digests = request.artifact_digests;
    let slot_session =
        director.slot_sessions.get(&(request.run_id.clone(), request.node_id.clone())).map(|b| b.session.clone());
    if let Some(session) = slot_session {
        for captured in director.take_session_captured_digests(&session) {
            if !artifact_digests.contains(&captured) {
                artifact_digests.push(captured);
            }
        }
    }
    let summary = format_summary_with_metrics(request.summary.as_str(), &request.metrics);
    let note = text!("Recorded artifact submission for node `{}`", request.node_id.as_str());
    let event = SwarmNodeTransitioned {
        run_id: request.run_id,
        node_id: request.node_id,
        phase: NodePhase::Done,
        branch: request.branch,
        summary,
        artifact_digests,
    };
    let output_bytes = to_bytes(&SwarmSubmissionAck { accepted: true, note })?;
    let (held, later) = turn.hold();
    director.enqueue_append(
        PendingAppend {
            events: vec![PendingEvent::NodeTransitioned(event)],
            ack: AppendAck::ToolCall { held, output_bytes },
        },
        turn,
    )?;
    Ok(Reply::Later(later))
}

fn handle_submit_verdict(
    director: &mut SwarmDirector,
    call: &Call,
    turn: &mut Turn<'_, SwarmDirector>,
) -> Result<Reply<Called>, Fault> {
    let input = turn.read(&call.input);
    let request = match from_bytes::<SwarmSubmitVerdict>(input, &mut Budget::new(INPUT_BYTES)) {
        Ok(request) => request,
        Err(fault) => {
            return Ok(Reply::Now(Called::Refused(text!("invalid `swarm_submit_verdict` input: {fault}"))));
        }
    };

    let Some(state) = director.runs.get(&request.run_id) else {
        return Ok(Reply::Now(Called::Refused(text!("unknown swarm run `{}`", request.run_id.as_str()))));
    };
    let Some(node) = state.graph.node(&request.gate_id) else {
        return Ok(Reply::Now(Called::Refused(text!(
            "unknown gate `{}` in run `{}`",
            request.gate_id.as_str(),
            request.run_id.as_str()
        ))));
    };
    let (required_panel_size, quorum_rule) = match &node.kind {
        NodeKind::ExpertGate { card, .. } => (usize::from(card.panel_size.max(1)), card.quorum),
        NodeKind::Oracle { .. }
        | NodeKind::Worker { .. }
        | NodeKind::Watcher { .. }
        | NodeKind::OwnerGate { .. }
        | NodeKind::Board => {
            return Ok(Reply::Now(Called::Refused(text!(
                "node `{}` in run `{}` is not an ExpertGate",
                request.gate_id.as_str(),
                request.run_id.as_str()
            ))));
        }
    };
    let total_turns = state.total_turns;
    let mut stage_digests = select_gate_visual_rounds(state, &request.gate_id)
        .0
        .map_or_else(Vec::new, |round| round.artifact_digests.clone());
    if stage_digests.is_empty() {
        stage_digests =
            state.stage_receipts.get(&node.stage_id).map_or_else(Vec::new, |receipt| receipt.artifact_digests.clone());
    }

    let verdict = Verdict {
        judge_id: request.judge_id.clone(),
        kind: request.kind,
        summary: request.summary,
        must_fix: request.must_fix,
        do_not_regress: request.do_not_regress,
    };

    let panel_key = (request.run_id.clone(), request.gate_id.clone());
    let bucket = director.pending_panel_verdicts.entry(panel_key.clone()).or_default();
    if let Some(existing) = bucket.iter_mut().find(|item| item.judge_id == verdict.judge_id) {
        *existing = verdict;
    } else {
        bucket.push(verdict);
    }

    let collected_count = bucket.len();
    if collected_count < required_panel_size {
        let ack = SwarmVerdictAck {
            quorum_reached: false,
            note: text!(
                "Recorded blind panelist `{}` ({collected_count}/{required_panel_size})",
                request.judge_id.as_str()
            ),
        };
        let bytes = to_bytes(&ack)?;
        return Ok(Reply::Now(Called::output(turn, bytes)));
    }

    let verdicts = director.pending_panel_verdicts.remove(&panel_key).unwrap_or_default();
    finalize_panel_quorum(
        director,
        request.run_id,
        request.gate_id,
        quorum_rule,
        collected_count,
        required_panel_size,
        total_turns,
        stage_digests,
        &verdicts,
        turn,
    )
}

#[allow(clippy::too_many_arguments, reason = "panel quorum finalization bundles validated gate metadata")]
fn finalize_panel_quorum(
    director: &mut SwarmDirector,
    run_id: Str,
    gate_id: NodeId,
    quorum_rule: QuorumRule,
    collected_count: usize,
    required_panel_size: usize,
    total_turns: u32,
    stage_digests: Vec<Digest>,
    verdicts: &[Verdict],
    turn: &mut Turn<'_, SwarmDirector>,
) -> Result<Reply<Called>, Fault> {
    let aggregated = aggregate_panel_verdicts(quorum_rule, verdicts);
    let verdict_label = match aggregated.kind {
        VerdictKind::Pass => "Pass",
        VerdictKind::Rework => "Rework",
        VerdictKind::Analysis => "Analysis",
        VerdictKind::TasteFork => "TasteFork",
    };

    let mut events = Vec::new();
    let is_taste_fork = aggregated.kind == VerdictKind::TasteFork;
    let fork_summary = text!(
        "Panel split on `{}` ({} pass / {} rework / {} taste-fork)",
        gate_id.as_str(),
        aggregated.pass_votes,
        aggregated.rework_votes,
        aggregated.taste_fork_votes
    );
    let board_seq = director.alloc_board_seq(&run_id);
    let board_kind = if aggregated.kind == VerdictKind::Analysis {
        Str::from_static("analysis")
    } else {
        Str::from_static("verdict")
    };
    let board_body = format_verdict_board_body(verdict_label, &aggregated, verdicts);
    events.push(PendingEvent::BoardPosted(SwarmBoardPosted {
        run_id: run_id.clone(),
        seq: board_seq,
        author: gate_id.0.clone(),
        kind: board_kind,
        body: board_body,
        artifact_digests: stage_digests.clone(),
    }));
    events.push(PendingEvent::VerdictRecorded(SwarmVerdictRecorded {
        run_id: run_id.clone(),
        gate_id: gate_id.clone(),
        verdict: aggregated,
    }));
    if is_taste_fork {
        let fork_id = text!("fork-{}-{total_turns}", gate_id.as_str());
        events.push(PendingEvent::TasteForkRaised(SwarmTasteForkRaised {
            run_id,
            fork_id,
            gate_id,
            prompt: fork_summary,
            options: vec![Str::from_static("Approve and advance"), Str::from_static("Request rework")],
            artifact_digests: stage_digests,
        }));
    }

    let ack = SwarmVerdictAck {
        quorum_reached: true,
        note: text!("Panel quorum reached ({collected_count}/{required_panel_size}): {verdict_label}"),
    };
    let output_bytes = to_bytes(&ack)?;
    let (held, later) = turn.hold();
    director.enqueue_append(PendingAppend { events, ack: AppendAck::ToolCall { held, output_bytes } }, turn)?;
    Ok(Reply::Later(later))
}

fn format_verdict_board_body(verdict_label: &str, aggregated: &PanelVerdict, verdicts: &[Verdict]) -> Str {
    use core::fmt::Write as _;

    let mut out = String::new();
    if aggregated.kind == VerdictKind::Analysis {
        if verdicts.len() > 1 {
            let _ = write!(&mut out, "{verdict_label} verdict ({} panelists)", verdicts.len());
        } else {
            out.push_str(verdict_label);
            out.push_str(" verdict");
        }
    } else {
        let _ = write!(
            &mut out,
            "{verdict_label} verdict ({} pass / {} rework / {} taste-fork)",
            aggregated.pass_votes, aggregated.rework_votes, aggregated.taste_fork_votes
        );
    }

    let summaries: Vec<(&str, &str)> = verdicts
        .iter()
        .filter_map(|item| {
            let trimmed = item.summary.as_str().trim();
            (!trimmed.is_empty()).then_some((item.judge_id.as_str(), trimmed))
        })
        .collect();
    if summaries.len() == 1 && verdicts.len() == 1 {
        out.push_str("\n\n");
        out.push_str(summaries[0].1);
    } else if !summaries.is_empty() {
        out.push('\n');
        for (judge_id, summary) in summaries {
            let _ = write!(&mut out, "\n- {judge_id}: {summary}");
        }
    }

    if !aggregated.must_fix.is_empty() {
        if aggregated.kind == VerdictKind::Analysis {
            out.push_str("\n\nFindings:");
        } else {
            out.push_str("\n\nMust fix:");
        }
        for item in &aggregated.must_fix {
            let _ = write!(
                &mut out,
                "\n- [{}] {} -> {}",
                item.location.as_str(),
                item.observable_defect.as_str(),
                item.concrete_fix_target.as_str()
            );
        }
    }

    let keeps: Vec<&str> =
        aggregated.do_not_regress.iter().map(|item| item.as_str().trim()).filter(|item| !item.is_empty()).collect();
    if !keeps.is_empty() {
        out.push_str("\n\nDo not regress:");
        for keep in keeps {
            let _ = write!(&mut out, "\n- {keep}");
        }
    }

    Str::from_owned(out)
}

fn handle_propose_suggestion(
    director: &mut SwarmDirector,
    call: &Call,
    turn: &mut Turn<'_, SwarmDirector>,
) -> Result<Reply<Called>, Fault> {
    let input = turn.read(&call.input);
    let request = match from_bytes::<SwarmProposeSuggestion>(input, &mut Budget::new(INPUT_BYTES)) {
        Ok(request) => request,
        Err(fault) => {
            return Ok(Reply::Now(Called::Refused(text!("invalid `swarm_propose_suggestion` input: {fault}"))));
        }
    };

    let Some(state) = director.runs.get(&request.run_id) else {
        return Ok(Reply::Now(Called::Refused(text!("unknown swarm run `{}`", request.run_id.as_str()))));
    };

    let normalized_key = request.dedupe_key.as_str().trim().to_ascii_lowercase();
    let existing_folded = state
        .suggestions
        .iter()
        .find(|item| item.category == request.category && item.dedupe_key.as_str() == normalized_key)
        .map(|item| item.suggestion_id.clone());
    let existing_pending = director.find_pending_suggestion_id(&request.run_id, request.category, &normalized_key);
    let existing_id = existing_folded.or(existing_pending);

    let (suggestion_id, deduplicated) = match existing_id {
        Some(id) => (id, true),
        None => (director.alloc_suggestion_id(&request.run_id), false),
    };

    let event = SwarmSuggestionProposed {
        run_id: request.run_id,
        suggestion_id: suggestion_id.clone(),
        category: request.category,
        dedupe_key: request.dedupe_key,
        title: request.title,
        location: request.location,
        rationale: request.rationale,
    };
    let output_bytes = to_bytes(&SwarmSuggestionAck { suggestion_id, deduplicated })?;
    let (held, later) = turn.hold();
    director.enqueue_append(
        PendingAppend {
            events: vec![PendingEvent::SuggestionProposed(event)],
            ack: AppendAck::ToolCall { held, output_bytes },
        },
        turn,
    )?;
    Ok(Reply::Later(later))
}

fn handle_publish_report(
    director: &mut SwarmDirector,
    call: &Call,
    turn: &mut Turn<'_, SwarmDirector>,
) -> Result<Reply<Called>, Fault> {
    let input = turn.read(&call.input);
    let request = match from_bytes::<SwarmPublishReport>(input, &mut Budget::new(INPUT_BYTES)) {
        Ok(request) => request,
        Err(fault) => {
            return Ok(Reply::Now(Called::Refused(text!("invalid `swarm_publish_report` input: {fault}"))));
        }
    };

    let Some(state) = director.runs.get(&request.run_id) else {
        return Ok(Reply::Now(Called::Refused(text!("unknown swarm run `{}`", request.run_id.as_str()))));
    };
    if state.graph.node(&request.node_id).is_none() {
        return Ok(Reply::Now(Called::Refused(text!(
            "unknown node `{}` in run `{}`",
            request.node_id.as_str(),
            request.run_id.as_str()
        ))));
    }

    let seq = director.alloc_board_seq(&request.run_id);
    let board_post = SwarmBoardPosted {
        run_id: request.run_id.clone(),
        seq,
        author: request.node_id.0.clone(),
        kind: Str::from_static("report"),
        body: text!("# {}\n\n{}", request.title.as_str(), request.body.as_str()),
        artifact_digests: Vec::new(),
    };
    let node_done = SwarmNodeTransitioned {
        run_id: request.run_id.clone(),
        node_id: request.node_id,
        phase: NodePhase::Done,
        branch: None,
        summary: request.title.clone(),
        artifact_digests: Vec::new(),
    };
    let completed = SwarmRunCompleted { run_id: request.run_id, summary: request.title };
    let output_bytes = to_bytes(&SwarmReportAck { seq })?;
    let (held, later) = turn.hold();
    director.enqueue_append(
        PendingAppend {
            events: vec![
                PendingEvent::BoardPosted(board_post),
                PendingEvent::NodeTransitioned(node_done),
                PendingEvent::RunCompleted(completed),
            ],
            ack: AppendAck::ToolCall { held, output_bytes },
        },
        turn,
    )?;
    Ok(Reply::Later(later))
}

fn handle_read_artifact_image(
    director: &mut SwarmDirector,
    call: &Call,
    turn: &mut Turn<'_, SwarmDirector>,
) -> Result<Reply<Called>, Fault> {
    let input = turn.read(&call.input);
    let request = match from_bytes::<ReadArtifactImage>(input, &mut Budget::new(INPUT_BYTES)) {
        Ok(request) => request,
        Err(fault) => {
            return Ok(Reply::Now(Called::Refused(text!("invalid `read_artifact_image` input: {fault}"))));
        }
    };

    let read_id = director.alloc_image_read_id();
    let (held, later) = turn.hold();
    director.pending_image_reads.insert(read_id, PendingImageRead { held, digest: request.digest });
    turn.to(path::<Journal>(())).ask(
        &ReadArtifact { digest: request.digest },
        &ArtifactReadContext::ImageTool { read_id, digest: request.digest },
    )?;
    Ok(Reply::Later(later))
}

/// Resolves a pending `read_artifact_image` tool call once `Journal` returns the content-addressed blob.
pub fn finish_read_artifact_image(
    director: &mut SwarmDirector,
    read_id: u64,
    digest: Digest,
    answered: Answered<ArtifactRead>,
    turn: &mut Turn<'_, SwarmDirector>,
) -> Result<(), Fault> {
    let Some(pending) = director.pending_image_reads.remove(&read_id) else {
        return Ok(());
    };

    let payload = match answered {
        Answered::Yes(ArtifactRead::Found { payload, .. }) => payload,
        Answered::Yes(ArtifactRead::Missing) => {
            turn.answer(
                pending.held,
                &Called::Refused(text!("artifact image digest `{digest}` not found in Journal")),
            )?;
            return Ok(());
        }
        Answered::Yes(ArtifactRead::Corrupt | ArtifactRead::Failed) => {
            turn.answer(
                pending.held,
                &Called::Refused(text!("artifact image digest `{digest}` could not be read cleanly from Journal")),
            )?;
            return Ok(());
        }
        Answered::No(why) => {
            turn.answer(
                pending.held,
                &Called::Refused(text!("Journal did not answer ReadArtifact for `{digest}`: {why:?}")),
            )?;
            return Ok(());
        }
    };

    let raw_payload = turn.read(&payload);
    if raw_payload.len() > MAX_ARTIFACT_IMAGE_BYTES.saturating_add(4096) {
        turn.answer(
            pending.held,
            &Called::Refused(text!("artifact image blob exceeds maximum cap of {} bytes", MAX_ARTIFACT_IMAGE_BYTES)),
        )?;
        return Ok(());
    }

    let Ok(Blob(image_bytes)) = unpack::<Blob>(raw_payload) else {
        turn.answer(
            pending.held,
            &Called::Refused(text!(
                "artifact `{digest}` is not a binary image Blob (source/event artifacts are blocked)"
            )),
        )?;
        return Ok(());
    };

    let validated = match validate_artifact_image(&image_bytes) {
        Ok(validated) => validated,
        Err(reason) => {
            turn.answer(pending.held, &Called::Refused(reason))?;
            return Ok(());
        }
    };

    let bytes_length = u64::try_from(image_bytes.len()).unwrap_or(u64::MAX);
    let digest_text = text!("{digest}");
    let short_digest = &digest_text.as_str()[..digest_text.len().min(12)];
    let caption = text!(
        "Visual artifact {short_digest} ({}, {}x{} pixels, {bytes_length} bytes)",
        validated.media_type.mime_str(),
        validated.width_pixels,
        validated.height_pixels
    );
    let output = ReadArtifactImageOutput {
        media_type: validated.media_type,
        width_pixels: validated.width_pixels,
        height_pixels: validated.height_pixels,
        bytes_length,
        text: caption,
        bytes: image_bytes,
    };
    let encoded = to_bytes(&output)?;
    let called = Called::output(turn, encoded);
    turn.answer(pending.held, &called)?;
    Ok(())
}

fn handle_request_artifact(
    director: &mut SwarmDirector,
    call: &Call,
    turn: &mut Turn<'_, SwarmDirector>,
) -> Result<Reply<Called>, Fault> {
    let input = turn.read(&call.input);
    let request = match from_bytes::<SwarmRequestArtifact>(input, &mut Budget::new(INPUT_BYTES)) {
        Ok(request) => request,
        Err(fault) => {
            return Ok(Reply::Now(Called::Refused(text!("invalid `swarm_request_artifact` input: {fault}"))));
        }
    };
    let Some(state) = director.runs.get(&request.run_id) else {
        return Ok(Reply::Now(Called::Refused(text!("unknown swarm run `{}`", request.run_id.as_str()))));
    };
    if request.target_project.as_str().trim().is_empty() {
        return Ok(Reply::Now(Called::Refused(Str::from_static("`target_project` must not be empty"))));
    }
    if request.specification.as_str().trim().is_empty() {
        return Ok(Reply::Now(Called::Refused(Str::from_static("`specification` must not be empty"))));
    }
    if state.graph.node(&request.node_id).is_none() {
        return Ok(Reply::Now(Called::Refused(text!(
            "unknown node `{}` in run `{}`",
            request.node_id.as_str(),
            request.run_id.as_str()
        ))));
    }
    if let Some(mount_path) = &request.mount_path {
        if let Err(why) = aethereal_bloomery_swarm::validate_relative_mount_path(mount_path.as_str(), "mount_path") {
            return Ok(Reply::Now(Called::Refused(why)));
        }
    }

    let request_id = director.alloc_request_id(&request.run_id);
    let event = SwarmArtifactRequested {
        run_id: request.run_id,
        request_id: request_id.clone(),
        requesting_node: request.node_id,
        target_project: request.target_project.clone(),
        specification: request.specification,
        fulfilled_digest: None,
        oracle_constraints: request.oracle_constraints,
        mount_path: request.mount_path,
        source_head: None,
    };
    let ack = SwarmRequestArtifactAck {
        request_id: request_id.clone(),
        parked: true,
        note: text!(
            "Routed federated request `{}` to `{}` inbox",
            request_id.as_str(),
            request.target_project.as_str()
        ),
    };
    let output_bytes = to_bytes(&ack)?;
    let (held, later) = turn.hold();
    director.enqueue_append(
        PendingAppend {
            events: vec![PendingEvent::ArtifactRequested(event)],
            ack: AppendAck::ToolCall { held, output_bytes },
        },
        turn,
    )?;
    Ok(Reply::Later(later))
}
