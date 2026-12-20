//! Live `sabi-attention` Per-Edit steering wrapper around `EditFile`, plus the host `QueueBridge` tool specs that
//! check the active steering cadence and evaluate a compiled build's `sabi-attention` outputs without queuing a patch.

use crate::build::{PlanCrateGraph, RequestBuild, WaitForBuild};
use aethereal_bloomery_build::BuildStatus;
use aethereal_bloomery_effects::tools::{CallToolEnv as _, CallToolRequest};
use aethereal_bloomery_journal::{Ref, Seq};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Sampled};
use aethereal_bloomery_tree::Tree;
use aethereal_bloomery_tree::programs::{EditFileInput, edit_file_in, find_enclosing_crate_dir};
use aethereal_data::{Plain, Str, text};
use aethereal_tools::ToolSpec;

/// Timeout budget (in milliseconds) for opportunistic Per-Edit Sabi steering checks after `edit_file`.
const PER_EDIT_STEER_TIMEOUT_MILLIS: u32 = 15_000;

/// Queries the host `QueueBridge` for Bloomery's active `sabi-attention` steering cadence.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue.check_steering_cadence")]
pub struct CheckSteeringCadence;

/// Active `sabi-attention` steering cadence returned by [`CheckSteeringCadence`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue.steering_cadence_checked")]
pub struct SteeringCadenceChecked {
    /// Canonical cadence identifier (`per-edit`, `per-compile`, `pre-pr`).
    pub cadence: Str,
    /// Whether individual Rust file edits should trigger automatic Sabi steering checks.
    pub per_edit: bool,
}

impl ToolSpec for CheckSteeringCadence {
    const NAME: &'static str = "check_steering_cadence";
    const DOC: &'static str =
        "Reads Bloomery's active Sabi Attention steering cadence (`per-edit`, `per-compile`, or `pre-pr`).";
    type Input = Self;
    type Output = SteeringCadenceChecked;
}

/// Evaluates `sabi-cost` and `sabi-attention` artifacts emitted by one completed Sabi build without queuing a patch.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue.evaluate_build_steering")]
pub struct EvaluateBuildSteering {
    /// Completed Sabi build sequence number whose `AnalyseResult.outputs` hold Sabi artifacts.
    pub build: Seq,
    /// Stage name used to resolve the stage's baseline `sabi-attention.json` snapshot.
    pub stage: Str,
}

/// Concise steering feedback returned by [`EvaluateBuildSteering`] for Per-Edit agent guidance.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.queue.edit_steering_outcome")]
pub struct EditSteeringOutcome {
    /// Number of open `FrameRole::Defect` findings in the build.
    pub open_defects: u32,
    /// Number of open `FrameRole::Hotspot` findings in the build.
    pub open_hotspots: u32,
    /// Compact `sabi-attention` findings card when open defects or hotspots need attention.
    pub findings_card: Option<Str>,
}

impl ToolSpec for EvaluateBuildSteering {
    const NAME: &'static str = "evaluate_build_steering";
    const DOC: &'static str = "Evaluates Sabi Cost and Attention outputs from a completed build and returns any concise steering card without queuing a patch.";
    type Input = Self;
    type Output = EditSteeringOutcome;
}

/// Result of [`SteeredEditFileProgram`]: identical fields to `EditFileOutput`, plus optional Per-Edit Sabi steering.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.steered_edit_file_output")]
pub struct SteeredEditFileOutput {
    /// The root of the tree as edited: every subtree off the file's path keeps its reference.
    pub new_tree: Ref<Tree>,
    /// How many bytes the file holds as edited (`0` for `Delete` and zero-read `Move`).
    pub bytes_written: u64,
    /// Total number of lines in the file as edited (`0` for `Delete` and zero-read `Move`).
    pub total_lines: u32,
    /// Optional concise `sabi-attention` steering card emitted immediately when `SteeringCadence::PerEdit` is active.
    pub steering_card: Option<Str>,
}

/// Composite `edit_file` program that applies the Merkle tree edit identically to `EditFile` and, when Workspace
/// Preferences selects `Per-Edit` Sabi steering, runs an opportunistic Sabi check on the enclosing Rust crate.
#[derive(Debug, Clone, Copy, Default)]
pub struct SteeredEditFileProgram;

impl Program for SteeredEditFileProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.tree.steered_edit_file");
    const DOC: &'static str = "Edits a file of the tree, by its path from the tree's root: `Write` writes it whole \
                               (making missing directories); `Replace` replaces unique `old` text (or all occurrences \
                               with `replace_all`); `ReplaceLines` replaces 1-indexed inclusive `start_line..=end_line` \
                               (pass `end_line = start_line - 1` to insert before `start_line`, or empty `content` to \
                               delete lines); `Batch` applies multiple `ReplaceLines`/`Replace` edits in one call \
                               (non-overlapping `ReplaceLines` use original line numbers); `Move` renames a file or \
                               symlink to `to` without reading its contents; `Delete` removes it and prunes empty \
                               directories. When Workspace Preferences sets Sabi Steering Cadence to `Per-Edit`, \
                               editing a `.rs` file also returns an inline `steering_card` if Sabi Attention flags \
                               open findings.";

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = EditFileInput;
    type Result = SteeredEditFileOutput;

    async fn run(&self, input: &EditFileInput, env: &mut Env<Self::Mode>) -> Result<SteeredEditFileOutput, FaultError> {
        let edited = edit_file_in(env, input).await?;
        let steering_card = maybe_steer_rust_edit(env, edited.new_tree, input.path.as_str()).await;

        Ok(SteeredEditFileOutput {
            new_tree: edited.new_tree,
            bytes_written: edited.bytes_written,
            total_lines: edited.total_lines,
            steering_card,
        })
    }
}

async fn maybe_steer_rust_edit(
    env: &mut Env<Sampled<(CallToolRequest,)>>,
    new_tree: Ref<Tree>,
    path_str: &str,
) -> Option<Str> {
    if !path_str.ends_with(".rs") {
        return None;
    }

    let cadence = env.call_typed(&CheckSteeringCadence).await.ok()?;
    if !cadence.per_edit {
        return None;
    }

    let tree_path = aethereal_bloomery_tree::TreePath::parse(path_str).ok()?;
    let crate_dir = find_enclosing_crate_dir(env, new_tree, &tree_path).await.ok()??;
    let plan_req = PlanCrateGraph { tree: new_tree, crate_dir: crate_dir.clone() };
    let graph = env.call_typed(&plan_req).await.ok()?;
    let build_req = RequestBuild { tree: new_tree, graph };
    let queued = env.call_typed(&build_req).await.ok()?;
    let wait_req = WaitForBuild { build: queued.build, timeout_millis: Some(PER_EDIT_STEER_TIMEOUT_MILLIS) };
    let snapshot = env.call_typed(&wait_req).await.ok()?;

    let completed = snapshot
        .ended
        .into_iter()
        .find(|entry| entry.build == queued.build)
        .is_some_and(|entry| matches!(entry.record.status, BuildStatus::Completed { .. }));
    if !completed {
        return None;
    }

    let stage = infer_stage_from_crate_dir(crate_dir.as_str());
    let steer_req = EvaluateBuildSteering { build: queued.build, stage };
    let outcome = env.call_typed(&steer_req).await.ok()?;
    outcome.findings_card
}

fn infer_stage_from_crate_dir(crate_dir: &str) -> Str {
    let trimmed = crate_dir.trim_end_matches('/');
    let leaf = trimmed.rsplit('/').next().unwrap_or("workspace");
    if leaf.is_empty() {
        Str::from_static("workspace")
    } else {
        text!("{leaf}")
    }
}
