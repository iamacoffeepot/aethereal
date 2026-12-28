//! Role-fenced Swarm MCP tool programs offered to ACP swarm slots via `PermissionPolicy::OfferedToolsOnly`
//! (`swarm_read_board`, `swarm_post_board`, `swarm_submit_artifact`, `swarm_submit_verdict`,
//! `swarm_propose_suggestion`, and `swarm_publish_report`; Bloomery ADR-0006, ADR-0070).

use aethereal_bloomery_effects::tools::{CallToolEnv as _, CallToolRequest};
use aethereal_bloomery_journal::{Blob, HeadRef, ProjectId, SwarmRunId};
use aethereal_bloomery_llm::{MediaRef, MediaResult, MediaType};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Sampled};
use aethereal_bloomery_swarm::{
    ArtifactRequestId, MetricReadout, MustFixItem, NodeId, SuggestionCategory, SuggestionId, SwarmBoardPosted,
    VerdictKind,
};
use aethereal_data::{Digest, Plain, Str};
use aethereal_tools::ToolSpec;
use alloc::vec;
use alloc::vec::Vec;

/// Input for `swarm_read_board`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm.read_board")]
pub struct SwarmReadBoard {
    /// Target swarm run identifier.
    pub run_id: SwarmRunId,
    /// Return posts with sequence number strictly greater than `since_seq`.
    pub since_seq: u64,
    /// Maximum number of posts returned.
    pub limit: u32,
}

/// Output of `swarm_read_board`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm.board_slice")]
pub struct SwarmBoardSlice {
    /// Matching posts ordered oldest-first.
    pub posts: Vec<SwarmBoardPosted>,
    /// Highest sequence number observed in this slice (or `since_seq` when empty).
    pub head_seq: u64,
}

impl ToolSpec for SwarmReadBoard {
    const NAME: &'static str = "swarm_read_board";
    const DOC: &'static str =
        "Reads chronological posts from the active project's Swarm Board after `since_seq` up to `limit`.";
    type Input = Self;
    type Output = SwarmBoardSlice;
}

/// Input for `swarm_post_board`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm.post_board")]
pub struct SwarmPostBoard {
    /// Target swarm run identifier.
    pub run_id: SwarmRunId,
    /// Message kind tag (`"handoff"`, `"note"`, `"analysis"`).
    pub kind: Str,
    /// Concise board post body.
    pub body: Str,
    /// Optional artifact or render digests attached to the post.
    pub artifact_digests: Vec<Digest>,
}

/// Output of `swarm_post_board`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm.board_ack")]
pub struct SwarmBoardAck {
    /// Assigned monotonic sequence number on the Swarm Board.
    pub seq: u64,
}

impl ToolSpec for SwarmPostBoard {
    const NAME: &'static str = "swarm_post_board";
    const DOC: &'static str = "Appends a durable status note or handoff post onto the active project's Swarm Board.";
    type Input = Self;
    type Output = SwarmBoardAck;
}

/// Input for `swarm_submit_artifact`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm.submit_artifact")]
pub struct SwarmSubmitArtifact {
    /// Target swarm run identifier.
    pub run_id: SwarmRunId,
    /// Submitting worker node id.
    pub node_id: NodeId,
    /// Isolated branch containing the worker's committed changes, if any.
    pub branch: Option<HeadRef>,
    /// Short metric/outcome summary for the Stage Receipt.
    pub summary: Str,
    /// Emitted visual or build artifact digests.
    pub artifact_digests: Vec<Digest>,
    /// Optional quantitative metric readouts (for example triangles, frame millis, pixel diff).
    pub metrics: Vec<MetricReadout>,
}

/// Output of `swarm_submit_artifact`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm.submission_ack")]
pub struct SwarmSubmissionAck {
    /// Whether the submission was recorded and handed to the next graph edge.
    pub accepted: bool,
    /// Resulting routing summary.
    pub note: Str,
}

impl ToolSpec for SwarmSubmitArtifact {
    const NAME: &'static str = "swarm_submit_artifact";
    const DOC: &'static str =
        "Marks a Worker turn complete and submits its branch and artifact digests to downstream ExpertGates.";
    type Input = Self;
    type Output = SwarmSubmissionAck;
}

/// Input for `swarm_submit_verdict`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm.submit_verdict")]
pub struct SwarmSubmitVerdict {
    /// Target swarm run identifier.
    pub run_id: SwarmRunId,
    /// Evaluating `ExpertGate` node id.
    pub gate_id: NodeId,
    /// Panelist identifier (blinded to sibling panelists during evaluation).
    pub judge_id: Str,
    /// Machine-routable verdict kind (`Pass`, `Rework`, `Analysis`, or `TasteFork`).
    pub kind: VerdictKind,
    /// Concise evidence-backed summary.
    pub summary: Str,
    /// Bounded actionable defects (capped at 5 on aggregation).
    pub must_fix: Vec<MustFixItem>,
    /// Verified traits that downstream rework rounds must preserve.
    pub do_not_regress: Vec<Str>,
}

/// Output of `swarm_submit_verdict`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm.verdict_ack")]
pub struct SwarmVerdictAck {
    /// Whether panel quorum has been reached and routed.
    pub quorum_reached: bool,
    /// Resulting routing summary.
    pub note: Str,
}

impl ToolSpec for SwarmSubmitVerdict {
    const NAME: &'static str = "swarm_submit_verdict";
    const DOC: &'static str =
        "Submits a structured Pass, Rework, Analysis, or TasteFork verdict from a blind or adversarial ExpertGate.";
    type Input = Self;
    type Output = SwarmVerdictAck;
}

/// Input for `swarm_propose_suggestion`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm.propose_suggestion")]
pub struct SwarmProposeSuggestion {
    /// Target swarm run identifier.
    pub run_id: SwarmRunId,
    /// Category column (`Perf`, `Boilerplate`, `Simplify`, `Consistency`).
    pub category: SuggestionCategory,
    /// Normalized deduplication key paired with `category`.
    pub dedupe_key: Str,
    /// Concise suggestion title.
    pub title: Str,
    /// File path or symbol location.
    pub location: Str,
    /// Short rationale explaining the expected improvement.
    pub rationale: Str,
}

/// Output of `swarm_propose_suggestion`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm.suggestion_ack")]
pub struct SwarmSuggestionAck {
    /// Assigned or deduplicated suggestion identifier.
    pub suggestion_id: SuggestionId,
    /// True when merged into an existing deduplicated row rather than creating a new one.
    pub deduplicated: bool,
}

impl ToolSpec for SwarmProposeSuggestion {
    const NAME: &'static str = "swarm_propose_suggestion";
    const DOC: &'static str =
        "Proposes a read-only hygiene suggestion into the project's deduplicated Advisor Table without mutating code.";
    type Input = Self;
    type Output = SwarmSuggestionAck;
}

/// Input for `swarm_publish_report`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm.publish_report")]
pub struct SwarmPublishReport {
    /// Target swarm run identifier.
    pub run_id: SwarmRunId,
    /// Synthesizing `Council` node id.
    pub node_id: NodeId,
    /// Concise report title.
    pub title: Str,
    /// Markdown report body or ranked decision table.
    pub body: Str,
}

/// Output of `swarm_publish_report`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm.report_ack")]
pub struct SwarmReportAck {
    /// Sequence number of the board entry recording the published report.
    pub seq: u64,
}

impl ToolSpec for SwarmPublishReport {
    const NAME: &'static str = "swarm_publish_report";
    const DOC: &'static str = "Publishes a synthesized read-only Council decision table or audit report to the Owner.";
    type Input = Self;
    type Output = SwarmReportAck;
}

/// Program wrapper forwarding `swarm_read_board` to the host `SwarmDirector`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SwarmReadBoardProgram;

impl Program for SwarmReadBoardProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.swarm.read_board");
    const DOC: &'static str = SwarmReadBoard::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = SwarmReadBoard;
    type Result = SwarmBoardSlice;

    async fn run(&self, input: &SwarmReadBoard, env: &mut Env<Self::Mode>) -> Result<SwarmBoardSlice, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

/// Program wrapper forwarding `swarm_post_board` to the host `SwarmDirector`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SwarmPostBoardProgram;

impl Program for SwarmPostBoardProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.swarm.post_board");
    const DOC: &'static str = SwarmPostBoard::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = SwarmPostBoard;
    type Result = SwarmBoardAck;

    async fn run(&self, input: &SwarmPostBoard, env: &mut Env<Self::Mode>) -> Result<SwarmBoardAck, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

/// Program wrapper forwarding `swarm_submit_artifact` to the host `SwarmDirector`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SwarmSubmitArtifactProgram;

impl Program for SwarmSubmitArtifactProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.swarm.submit_artifact");
    const DOC: &'static str = SwarmSubmitArtifact::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = SwarmSubmitArtifact;
    type Result = SwarmSubmissionAck;

    async fn run(
        &self,
        input: &SwarmSubmitArtifact,
        env: &mut Env<Self::Mode>,
    ) -> Result<SwarmSubmissionAck, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

/// Program wrapper forwarding `swarm_submit_verdict` to the host `SwarmDirector`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SwarmSubmitVerdictProgram;

impl Program for SwarmSubmitVerdictProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.swarm.submit_verdict");
    const DOC: &'static str = SwarmSubmitVerdict::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = SwarmSubmitVerdict;
    type Result = SwarmVerdictAck;

    async fn run(&self, input: &SwarmSubmitVerdict, env: &mut Env<Self::Mode>) -> Result<SwarmVerdictAck, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

/// Program wrapper forwarding `swarm_propose_suggestion` to the host `SwarmDirector`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SwarmProposeSuggestionProgram;

impl Program for SwarmProposeSuggestionProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.swarm.propose_suggestion");
    const DOC: &'static str = SwarmProposeSuggestion::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = SwarmProposeSuggestion;
    type Result = SwarmSuggestionAck;

    async fn run(
        &self,
        input: &SwarmProposeSuggestion,
        env: &mut Env<Self::Mode>,
    ) -> Result<SwarmSuggestionAck, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

/// Program wrapper forwarding `swarm_publish_report` to the host `SwarmDirector`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SwarmPublishReportProgram;

impl Program for SwarmPublishReportProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.swarm.publish_report");
    const DOC: &'static str = SwarmPublishReport::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = SwarmPublishReport;
    type Result = SwarmReportAck;

    async fn run(&self, input: &SwarmPublishReport, env: &mut Env<Self::Mode>) -> Result<SwarmReportAck, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

/// Input for `read_artifact_image`: fetches a single content-addressed image `Blob` by `Digest` from the project
/// `Journal` (strictly never accepting file paths or source text).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm.read_artifact_image")]
pub struct ReadArtifactImage {
    /// Content-addressed BLAKE3 digest of the PNG, JPEG, or WebP `Blob` in `Journal`.
    pub digest: Digest,
}

/// Output of `read_artifact_image` carrying validated image metadata and raw encoded image bytes.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm.read_artifact_image_output")]
pub struct ReadArtifactImageOutput {
    /// Validated image MIME media type (`ImagePng`, `ImageJpeg`, or `ImageWebp`).
    pub media_type: MediaType,
    /// Validated image width in pixels.
    pub width_pixels: u32,
    /// Validated image height in pixels.
    pub height_pixels: u32,
    /// Validated image byte size.
    pub bytes_length: u64,
    /// Concise caption describing the image format, dimensions, and digest prefix.
    pub text: Str,
    /// Validated encoded image bytes (PNG, JPEG, or WebP) staged into a `MediaResult` attachment.
    pub bytes: Vec<u8>,
}

impl ToolSpec for ReadArtifactImage {
    const NAME: &'static str = "read_artifact_image";
    const DOC: &'static str = "Reads a validated PNG, JPEG, or WebP visual artifact blob by BLAKE3 digest from the                                project Journal for blind visual evaluation (never reads file paths or source text).";
    type Input = Self;
    type Output = ReadArtifactImageOutput;
}

/// Program wrapper forwarding `read_artifact_image` to the host `SwarmDirector` and staging the validated image into a
/// [`MediaResult`] for ACP/MCP visual evaluators.
#[derive(Debug, Clone, Copy, Default)]
pub struct ReadArtifactImageProgram;

impl Program for ReadArtifactImageProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.swarm.read_artifact_image");
    const DOC: &'static str = ReadArtifactImage::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = ReadArtifactImage;
    type Result = MediaResult;

    async fn run(&self, input: &ReadArtifactImage, env: &mut Env<Self::Mode>) -> Result<MediaResult, FaultError> {
        let image = env.call_typed(input).await?;
        let data = env.stage(&Blob(image.bytes))?;

        Ok(MediaResult { text: image.text, attachments: vec![MediaRef { media_type: image.media_type, data }] })
    }
}

/// Input for `swarm_request_artifact`: emits a typed federated cross-project artifact request without touching the
/// target project's Merkle tree (Bloomery ADR-0006 Phase 4).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm.request_artifact")]
pub struct SwarmRequestArtifact {
    /// Requesting swarm run identifier.
    pub run_id: SwarmRunId,
    /// Requesting worker node id parked on this dependency.
    pub node_id: NodeId,
    /// Target isolated project identifier whose inbox receives this request (never mutated directly).
    pub target_project: ProjectId,
    /// Human-readable specification of the requested artifact.
    pub specification: Str,
    /// Structured oracle constraints (budgets, schemas, visual anchors) forwarded to the target project.
    pub oracle_constraints: Vec<Str>,
    /// Optional relative mount path inside this worker's isolated branch where the fulfilled read-only `BranchLink`
    /// will be pinned (`follow: false`).
    pub mount_path: Option<Str>,
}

/// Output of `swarm_request_artifact`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm.request_artifact_ack")]
pub struct SwarmRequestArtifactAck {
    /// Assigned unique federated request identifier.
    pub request_id: ArtifactRequestId,
    /// Whether the requesting worker is now parked waiting on the target project's fulfillment digest.
    pub parked: bool,
    /// Short status summary.
    pub note: Str,
}

impl ToolSpec for SwarmRequestArtifact {
    const NAME: &'static str = "swarm_request_artifact";
    const DOC: &'static str = "Emits a typed cross-project ArtifactRequest into another isolated project's inbox and \
                               parks this worker until a read-only BLAKE3-pinned BranchLink is fulfilled.";
    type Input = Self;
    type Output = SwarmRequestArtifactAck;
}

/// Program wrapper forwarding `swarm_request_artifact` to the host `SwarmDirector`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SwarmRequestArtifactProgram;

impl Program for SwarmRequestArtifactProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.swarm.request_artifact");
    const DOC: &'static str = SwarmRequestArtifact::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = SwarmRequestArtifact;
    type Result = SwarmRequestArtifactAck;

    async fn run(
        &self,
        input: &SwarmRequestArtifact,
        env: &mut Env<Self::Mode>,
    ) -> Result<SwarmRequestArtifactAck, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}
