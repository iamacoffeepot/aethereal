//! MCP tool handlers for [`SwarmDirector`](crate::runtime::swarm::SwarmDirector) (Bloomery ADR-0006).
//!
//! Serves the six role-fenced Swarm tools (`swarm_read_board`, `swarm_post_board`, `swarm_submit_artifact`,
//! `swarm_submit_verdict`, `swarm_propose_suggestion`, and `swarm_publish_report`) backed by durable
//! `bloomery.swarm.*` journal appends.

use crate::runtime::swarm::{AppendAck, INPUT_BYTES, PendingAppend, PendingEvent, SwarmDirector};
use aethereal_actor::{Fault, Reply, Turn};
use aethereal_bloomery_programs::{
    SwarmBoardAck, SwarmBoardSlice, SwarmPostBoard, SwarmProposeSuggestion, SwarmPublishReport, SwarmReadBoard,
    SwarmReportAck, SwarmSubmissionAck, SwarmSubmitArtifact, SwarmSubmitVerdict, SwarmSuggestionAck, SwarmVerdictAck,
};
use aethereal_bloomery_swarm::{
    NodeId, NodeKind, NodePhase, QuorumRule, SwarmBoardPosted, SwarmNodeTransitioned, SwarmRunCompleted,
    SwarmSuggestionProposed, SwarmTasteForkRaised, SwarmVerdictRecorded, Verdict, VerdictKind,
    aggregate_panel_verdicts,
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

    let note = text!("Recorded artifact submission for node `{}`", request.node_id.as_str());
    let event = SwarmNodeTransitioned {
        run_id: request.run_id,
        node_id: request.node_id,
        phase: NodePhase::Done,
        branch: request.branch,
        summary: request.summary,
        artifact_digests: request.artifact_digests,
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
    let stage_digests =
        state.stage_receipts.get(&node.stage_id).map_or_else(Vec::new, |receipt| receipt.artifact_digests.clone());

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
        author: request.node_id.0,
        kind: Str::from_static("report"),
        body: text!("# {}\n\n{}", request.title.as_str(), request.body.as_str()),
        artifact_digests: Vec::new(),
    };
    let completed = SwarmRunCompleted { run_id: request.run_id, summary: request.title };
    let output_bytes = to_bytes(&SwarmReportAck { seq })?;
    let (held, later) = turn.hold();
    director.enqueue_append(
        PendingAppend {
            events: vec![PendingEvent::BoardPosted(board_post), PendingEvent::RunCompleted(completed)],
            ack: AppendAck::ToolCall { held, output_bytes },
        },
        turn,
    )?;
    Ok(Reply::Later(later))
}
