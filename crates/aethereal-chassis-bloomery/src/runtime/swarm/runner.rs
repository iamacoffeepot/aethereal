//! Standalone headless swarm runner built directly on `aethereal-bloomery-swarm`, `SwarmDirector`, `Journal`, and
//! local or remote Streamable HTTP ACP endpoints (Bloomery ADR-0006 Phase 4).
//!
//! Compiles and executes without any desktop display, window, or GPU surface.

use crate::runtime::release::bundled_programs_wasm;
use crate::runtime::swarm::federation::pinned_mount_to_branch_link;
use crate::runtime::swarm::{
    AppendState, QuerySwarmDirector, ScanState, StartSwarmRun, StartupPhase, SwarmCommandAck, SwarmDirector,
    SwarmDirectorSnapshot,
};
use aethereal_acp::{
    Acp, AcpSettings, LoopbackRemoteAcp, LoopbackRemoteAcpStack, LoopbackRemoteConfig, QueryLoopbackRemote,
    RemoteEndpoint,
};
use aethereal_actor::Answered;
use aethereal_bloomery_acp::{AcpSessions, AcpSessionsSettings, AcpStack, PermissionPolicy};
use aethereal_bloomery_journal::{
    Append, Appended, Batch, Blob, Cause, HeadMoved, Journal, JournalSettings, ProjectId, Seq,
    StageId as WorkspaceStageId, SwarmRunId,
};
use aethereal_bloomery_program::Driver;
use aethereal_bloomery_stage::StageBus;
use aethereal_bloomery_swarm::{Node, NodeKind, RunStatus, SlotTransport, SwarmGraph, offered_tools, parse_swarm_toml};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{MAIN_SOURCE, RELEASE_HEAD, Release, ReleaseVersion, TREE_PROGRAMS_KEY};
use aethereal_chassis_headless::Headless;
use aethereal_chassis_headless::waiting::{self, BUDGET};
use aethereal_data::{FixedStr, Str, text, to_bytes};
use aethereal_http::Http;
use aethereal_mcp::Mcp;
use aethereal_process::Processes;
use aethereal_secrets::Secrets;
use aethereal_substrate::harness::Harness;
use aethereal_substrate::{EngineSettings, Host as _};
use aethereal_tcp::Tcp;
use aethereal_tls::Tls;
use aethereal_tools::Tools;
use core::fmt::Write as _;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Parsed command-line options for the standalone `bloomery-swarm` headless runner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunnerOptions {
    /// Path to the declarative `swarm.toml` manifest file.
    pub manifest_path: PathBuf,
    /// Directory holding the durable `Journal` log and content-addressed artifacts.
    pub journal_dir: PathBuf,
    /// Owning workspace stage.
    pub stage: WorkspaceStageId,
    /// Swarm run identifier.
    pub run_id: SwarmRunId,
    /// Optional goal override (defaults to the manifest target).
    pub goal: Option<Str>,
    /// Default local ACP profile name when a slot uses `LocalProfile`.
    pub profile: Str,
    /// Optional remote ACP endpoint override applied to all slots in the graph.
    pub remote_endpoint: Option<Str>,
    /// Optional secret name paired with `remote_endpoint` (never raw secret bytes).
    pub auth_secret: Option<Str>,
    /// When true, validates `swarm.toml`, resolves mounts/fences, prints topology, and exits without booting ACP.
    pub dry_run: bool,
    /// When true, boots an in-process loopback Streamable HTTP ACP server on `127.0.0.1:0` and routes slots to it.
    pub loopback_acp: bool,
    /// Maximum headless pump iterations before returning cleanly.
    pub max_steps: u32,
}

impl Default for RunnerOptions {
    fn default() -> Self {
        Self {
            manifest_path: PathBuf::from("swarm.toml"),
            journal_dir: PathBuf::from(".bloomery-swarm-journal"),
            stage: WorkspaceStageId::Project(ProjectId::new(1)),
            run_id: SwarmRunId::new(1),
            goal: None,
            profile: Str::from_static("agy"),
            remote_endpoint: None,
            auth_secret: None,
            dry_run: false,
            loopback_acp: false,
            max_steps: 512,
        }
    }
}

/// Usage string printed on `--help` / `-h`.
pub const USAGE_TEXT: &str = "Usage: bloomery-swarm [--manifest <swarm.toml>] [--journal <dir>] [--project <id>] \
    [--run-id <id>] [--goal <text>] [--profile <name>] [--remote-endpoint <url>] \
    [--auth-secret <name>] [--loopback-acp] [--dry-run | --inspect] [--max-steps <n>]";

/// Parsed CLI action returned by [`parse_cli_args`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliCommand {
    /// Print [`USAGE_TEXT`] to stdout and exit with status 0.
    Help(&'static str),
    /// Execute the headless swarm runner with the parsed options.
    Run(Box<RunnerOptions>),
}

/// Structured output returned by [`run_headless`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunnerOutcome {
    /// Human-readable summary report suitable for stdout.
    pub report: String,
    /// Final run lifecycle status (`None` for `--dry-run` / `--inspect`).
    pub final_status: Option<RunStatus>,
    /// Total agent turns dispatched during live headless execution.
    pub total_turns: u32,
    /// Count of loopback remote ACP prompts handled (when `--loopback-acp` was enabled).
    pub loopback_prompts: u32,
}

/// Parses CLI arguments (excluding `argv[0]`) into [`CliCommand`].
pub fn parse_cli_args<I, S>(args: I) -> Result<CliCommand, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut opts = RunnerOptions::default();
    let mut iter = args.into_iter();
    while let Some(raw) = iter.next() {
        let arg = raw.as_ref();
        match arg {
            "--dry-run" | "--inspect" => opts.dry_run = true,
            "--loopback-acp" => opts.loopback_acp = true,
            "--manifest" => {
                let val = iter.next().ok_or_else(|| String::from("--manifest requires a path"))?;
                opts.manifest_path = PathBuf::from(val.as_ref());
            }
            "--journal" => {
                let val = iter.next().ok_or_else(|| String::from("--journal requires a directory path"))?;
                opts.journal_dir = PathBuf::from(val.as_ref());
            }
            "--project" => {
                let val = iter.next().ok_or_else(|| String::from("--project requires a project id"))?;
                opts.stage = parse_cli_stage(val.as_ref())?;
            }
            "--run-id" => {
                let val = iter.next().ok_or_else(|| String::from("--run-id requires a numeric run id"))?;
                let parsed =
                    val.as_ref().parse::<u32>().map_err(|_| format!("invalid --run-id integer: {}", val.as_ref()))?;
                if parsed == 0 {
                    return Err(String::from("--run-id must be greater than 0"));
                }
                opts.run_id = SwarmRunId::new(parsed);
            }
            "--goal" => {
                let val = iter.next().ok_or_else(|| String::from("--goal requires text"))?;
                opts.goal = Some(Str::copy_str(val.as_ref()));
            }
            "--profile" => {
                let val = iter.next().ok_or_else(|| String::from("--profile requires a profile name"))?;
                opts.profile = Str::copy_str(val.as_ref());
            }
            "--remote-endpoint" => {
                let val = iter.next().ok_or_else(|| String::from("--remote-endpoint requires a URL"))?;
                opts.remote_endpoint = Some(Str::copy_str(val.as_ref()));
            }
            "--auth-secret" => {
                let val = iter.next().ok_or_else(|| String::from("--auth-secret requires a secret name"))?;
                opts.auth_secret = Some(Str::copy_str(val.as_ref()));
            }
            "--max-steps" => {
                let val = iter.next().ok_or_else(|| String::from("--max-steps requires an integer"))?;
                opts.max_steps = val
                    .as_ref()
                    .parse::<u32>()
                    .map_err(|_| format!("invalid --max-steps integer: {}", val.as_ref()))?;
            }
            "--help" | "-h" => {
                return Ok(CliCommand::Help(USAGE_TEXT));
            }
            other if !other.starts_with('-') => opts.manifest_path = PathBuf::from(other),
            unknown => return Err(format!("unknown flag: {unknown}")),
        }
    }
    Ok(CliCommand::Run(Box::new(opts)))
}

#[allow(clippy::disallowed_methods, reason = "standalone headless CLI reads the user's swarm.toml before actor boot")]
fn read_manifest_file(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|error| format!("failed to read `{}`: {error}", path.display()))
}

#[allow(clippy::disallowed_methods, reason = "standalone headless CLI prepares the journal directory before boot")]
fn ensure_journal_dir(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path)
        .map_err(|error| format!("failed to create journal directory `{}`: {error}", path.display()))
}

/// Loads, validates, and resolves a `swarm.toml` manifest with optional remote transport overrides into a [`SwarmGraph`].
pub fn load_and_resolve_graph(opts: &RunnerOptions) -> Result<(SwarmGraph, Str), String> {
    let raw = read_manifest_file(&opts.manifest_path)?;
    let manifest = parse_swarm_toml(&raw).map_err(|error| error.to_string())?;
    let default_goal = if manifest.target.as_str().trim().is_empty() {
        text!("Run {} blueprint", manifest.blueprint.as_str())
    } else {
        manifest.target.clone()
    };
    let mut graph = manifest.into_graph().map_err(|error| error.to_string())?;
    if let Some(endpoint) = &opts.remote_endpoint {
        RemoteEndpoint::parse(endpoint.as_str(), opts.auth_secret.as_deref()).map_err(|error| error.to_string())?;
        graph.apply_remote_transport(endpoint, opts.auth_secret.as_ref());
    }
    for mount in &graph.pinned_mounts {
        pinned_mount_to_branch_link(mount).map_err(|why| why.as_str().to_owned())?;
    }
    graph.validate().map_err(|error| error.to_string())?;
    let goal = opts.goal.clone().unwrap_or(default_goal);
    Ok((graph, goal))
}

/// Formats a concise topology, fence, transport, and pinned-mount inspection report for `--dry-run` / `--inspect`.
#[must_use]
pub fn format_inspection_report(graph: &SwarmGraph, opts: &RunnerOptions, goal: &Str) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "bloomery-swarm inspect: blueprint={} version={} project={} run_id={} goal={}",
        graph.blueprint_name.as_str(),
        graph.version,
        opts.stage,
        opts.run_id,
        goal.as_str()
    );
    let _ = writeln!(
        out,
        "limits: max_concurrent_sessions={} max_rework_rounds={} max_turns={} turn_timeout_millis={}",
        graph.limits.max_concurrent_sessions,
        graph.limits.max_rework_rounds,
        graph.limits.max_turns,
        graph.limits.turn_timeout_millis
    );
    let _ = writeln!(out, "stages ({}):", graph.stages.len());
    for stage in &graph.stages {
        let _ = writeln!(out, "  - [{}] {} ({})", stage.order, stage.id.as_str(), stage.title.as_str());
    }
    let _ = writeln!(out, "nodes ({}):", graph.nodes.len());
    for node in &graph.nodes {
        write_node_summary(&mut out, node);
    }
    let _ = writeln!(out, "edges ({}):", graph.edges.len());
    for edge in &graph.edges {
        let _ = writeln!(
            out,
            "  - {}: {} -> {} ({:?})",
            edge.id.as_str(),
            edge.from.as_str(),
            edge.to.as_str(),
            edge.condition
        );
    }
    let _ = writeln!(out, "pinned_mounts ({}):", graph.pinned_mounts.len());
    for mount in &graph.pinned_mounts {
        let _ = writeln!(
            out,
            "  - {} <- {} ({:?}, follow=false, digest={})",
            mount.mount_path.as_str(),
            mount.source_project,
            mount.kind,
            mount.pinned_digest
        );
    }
    out
}

fn write_node_summary(out: &mut String, node: &Node) {
    match &node.kind {
        NodeKind::Worker { target_slice, slot } => {
            let tools = offered_tools(slot.fence).len();
            let transport = format_slot_transport(&slot.transport);
            let _ = writeln!(
                out,
                "  - {} [Worker] stage={} slice={} fence={:?}({tools} tools) transport={transport}",
                node.id.as_str(),
                node.stage_id.as_str(),
                target_slice.as_str(),
                slot.fence
            );
        }
        NodeKind::ExpertGate { card, slot } => {
            let tools = offered_tools(slot.fence).len();
            let transport = format_slot_transport(&slot.transport);
            let _ = writeln!(
                out,
                "  - {} [ExpertGate] stage={} card={} fence={:?}({tools} tools) transport={transport}",
                node.id.as_str(),
                node.stage_id.as_str(),
                card.id.as_str(),
                slot.fence
            );
        }
        NodeKind::Watcher { card, slot } => {
            let tools = offered_tools(slot.fence).len();
            let transport = format_slot_transport(&slot.transport);
            let _ = writeln!(
                out,
                "  - {} [Watcher] stage={} card={} fence={:?}({tools} tools) transport={transport}",
                node.id.as_str(),
                node.stage_id.as_str(),
                card.id.as_str(),
                slot.fence
            );
        }
        NodeKind::Oracle { oracles } => {
            let _ = writeln!(
                out,
                "  - {} [Oracle] stage={} refs={}",
                node.id.as_str(),
                node.stage_id.as_str(),
                oracles.len()
            );
        }
        NodeKind::OwnerGate { enqueues_patch } => {
            let _ = writeln!(
                out,
                "  - {} [OwnerGate] stage={} enqueues_patch={enqueues_patch}",
                node.id.as_str(),
                node.stage_id.as_str()
            );
        }
        NodeKind::Board => {
            let _ = writeln!(out, "  - {} [Board] stage={}", node.id.as_str(), node.stage_id.as_str());
        }
    }
}

fn format_slot_transport(transport: &SlotTransport) -> String {
    match transport {
        SlotTransport::LocalProfile { profile } => format!("local:{}", profile.as_str()),
        SlotTransport::RemoteHttp { endpoint, auth_secret } => auth_secret.as_ref().map_or_else(
            || format!("remote:{}", endpoint.as_str()),
            |secret| format!("remote:{} (secret:{})", endpoint.as_str(), secret.as_str()),
        ),
    }
}

/// Executes the standalone headless swarm runner (`--dry-run` / `--inspect` or live durable `Journal` execution).
pub fn run_headless(opts: &RunnerOptions) -> Result<RunnerOutcome, String> {
    let (mut graph, goal) = load_and_resolve_graph(opts)?;
    if opts.dry_run {
        let report = format_inspection_report(&graph, opts, &goal);
        return Ok(RunnerOutcome { report, final_status: None, total_turns: 0, loopback_prompts: 0 });
    }

    ensure_journal_dir(&opts.journal_dir)?;
    let mut harness = boot_headless_harness(opts)?;
    seed_headless_genesis(&mut harness)?;
    settle_director(&mut harness);

    if opts.loopback_acp {
        let endpoint = await_loopback_endpoint(&mut harness)?;
        graph.apply_remote_transport(&endpoint, None);
    }

    start_headless_run(&mut harness, opts, &goal, &graph)?;
    let (final_snapshot, loopback_prompts) = pump_headless_run(&mut harness, opts);

    let run_view = final_snapshot.runs.iter().find(|r| r.run_id == opts.run_id);
    let final_status = run_view.map(|r| r.status.clone());
    let total_turns = run_view.map_or(0, |r| r.total_turns);
    let mut report = format_inspection_report(&graph, opts, &goal);
    let _ = writeln!(
        report,
        "execution: journal={} status={:?} turns={} slots={} loopback_prompts={}",
        opts.journal_dir.display(),
        final_status,
        total_turns,
        final_snapshot.slots.len(),
        loopback_prompts
    );
    Ok(RunnerOutcome { report, final_status, total_turns, loopback_prompts })
}

fn boot_headless_harness(opts: &RunnerOptions) -> Result<Harness<Headless>, String> {
    let journal_settings =
        JournalSettings { root: opts.journal_dir.display().to_string(), ..JournalSettings::default() };
    let acp_sessions_settings = AcpSessionsSettings {
        working_dir: Str::from_owned(opts.journal_dir.display().to_string()),
        permission_policy: PermissionPolicy::OfferedToolsOnly,
        ..AcpSessionsSettings::default()
    };
    let engine = EngineSettings { read_limit: 4 << 20, blob_bytes: 16 << 20, ..EngineSettings::default() };

    let mut harness = if opts.loopback_acp {
        let program = Headless::program()
            .with_engine(engine)
            .root::<Tools>()
            .root::<Tcp>()
            .root::<Tls>()
            .root::<Secrets>()
            .root::<Http>()
            .root::<Processes>()
            .root_with::<Journal>(journal_settings)
            .root::<Driver>()
            .root::<Mcp>()
            .root_with::<Acp>(AcpSettings::default())
            .root_with::<AcpSessions>(acp_sessions_settings)
            .root::<AcpStack>()
            .root::<StageBus>()
            .root::<SwarmDirector>()
            .root_with::<LoopbackRemoteAcp>(LoopbackRemoteConfig::default())
            .root::<LoopbackRemoteAcpStack>();
        Harness::of(program).map_err(|error| format!("failed to boot headless harness: {error:?}"))?
    } else {
        let program = Headless::program()
            .with_engine(engine)
            .root::<Tools>()
            .root::<Tcp>()
            .root::<Tls>()
            .root::<Secrets>()
            .root::<Http>()
            .root::<Processes>()
            .root_with::<Journal>(journal_settings)
            .root::<Driver>()
            .root::<Mcp>()
            .root_with::<Acp>(AcpSettings::default())
            .root_with::<AcpSessions>(acp_sessions_settings)
            .root::<AcpStack>()
            .root::<StageBus>()
            .root::<SwarmDirector>();
        Harness::of(program).map_err(|error| format!("failed to boot headless harness: {error:?}"))?
    };
    harness.settle();
    Ok(harness)
}

fn await_loopback_endpoint(harness: &mut Harness<Headless>) -> Result<Str, String> {
    let loopback = harness.root::<LoopbackRemoteAcp>();
    let mut endpoint = Str::empty();
    waiting::until(BUDGET, || {
        harness.settle_blocking();
        if let Ok(asked) = harness.ask(loopback, &QueryLoopbackRemote) {
            harness.settle_blocking();
            if let Ok(Answered::Yes(snap)) = harness.answer(asked) {
                if !snap.endpoint_url.is_empty() {
                    endpoint = snap.endpoint_url;
                    return true;
                }
            }
        }
        false
    });
    if endpoint.is_empty() {
        Err(String::from("loopback remote ACP server failed to bind a TCP port"))
    } else {
        Ok(endpoint)
    }
}

fn start_headless_run(
    harness: &mut Harness<Headless>,
    opts: &RunnerOptions,
    goal: &Str,
    graph: &SwarmGraph,
) -> Result<(), String> {
    let director = harness.root::<SwarmDirector>();
    let asked = harness
        .ask(
            director,
            &StartSwarmRun { run_id: opts.run_id, stage: opts.stage, goal: goal.clone(), graph: graph.clone() },
        )
        .map_err(|error| format!("failed to start swarm run: {error:?}"))?;
    settle_director(harness);
    match harness.answer(asked) {
        Ok(Answered::Yes(SwarmCommandAck::Accepted { .. })) => Ok(()),
        Ok(Answered::Yes(SwarmCommandAck::Refused { reason })) => {
            Err(format!("swarm run refused: {}", reason.as_str()))
        }
        Ok(Answered::No(unanswered)) => Err(format!("swarm run start unanswered: {unanswered:?}")),
        Err(error) => Err(format!("swarm run start failed: {error:?}")),
    }
}

fn pump_headless_run(harness: &mut Harness<Headless>, opts: &RunnerOptions) -> (SwarmDirectorSnapshot, u32) {
    let director = harness.root::<SwarmDirector>();
    let mut final_snapshot = SwarmDirectorSnapshot::default();
    let mut loopback_prompts = 0u32;
    let mut iterations = 0u32;
    let max_pumps = opts.max_steps.max(1);

    waiting::until(BUDGET, || {
        iterations = iterations.saturating_add(1);
        harness.settle_blocking();
        if let Ok(q) = harness.ask(director, &QuerySwarmDirector) {
            harness.settle_blocking();
            if let Ok(Answered::Yes(snap)) = harness.answer(q) {
                final_snapshot = snap.clone();
                if let Some(run) = snap.runs.iter().find(|r| r.run_id == opts.run_id) {
                    if matches!(run.status, RunStatus::Completed | RunStatus::Paused(_)) {
                        return true;
                    }
                    if opts.loopback_acp && run.total_turns > 0 {
                        let loopback = harness.root::<LoopbackRemoteAcp>();
                        if let Ok(lq) = harness.ask(loopback, &QueryLoopbackRemote) {
                            harness.settle_blocking();
                            if let Ok(Answered::Yes(lsnap)) = harness.answer(lq) {
                                loopback_prompts = lsnap.prompts_received;
                                if loopback_prompts > 0 {
                                    return true;
                                }
                            }
                        }
                    }
                }
            }
        }
        iterations >= max_pumps
    });

    if opts.loopback_acp {
        let loopback = harness.root::<LoopbackRemoteAcp>();
        if let Ok(lq) = harness.ask(loopback, &QueryLoopbackRemote) {
            harness.settle_blocking();
            if let Ok(Answered::Yes(lsnap)) = harness.answer(lq) {
                loopback_prompts = lsnap.prompts_received;
            }
        }
    }
    (final_snapshot, loopback_prompts)
}

fn seed_headless_genesis(harness: &mut Harness<Headless>) -> Result<(), String> {
    let journal = harness.root::<Journal>();
    let mut batch = Batch::new();
    let empty_tree = batch.stage(&Tree::empty()).map_err(|error| format!("failed to stage empty tree: {error}"))?;
    let commit = batch
        .stage(&Commit {
            parents: Vec::new(),
            tree: empty_tree,
            message: Str::from_static("headless swarm seed"),
            author: None,
        })
        .map_err(|error| format!("failed to stage commit: {error}"))?;
    let programs_bytes = bundled_programs_wasm().map_or_else(|| b"swarm-programs".to_vec(), <[u8]>::to_vec);
    let programs_blob =
        batch.stage(&Blob(programs_bytes)).map_err(|error| format!("failed to stage programs bundle: {error}"))?;
    let reactors_ref = batch
        .stage(&aethereal_bloomery_reactor::ReactorSet {
            views: BTreeMap::new(),
            reactors: BTreeMap::new(),
            loop_budgets: BTreeMap::new(),
        })
        .map_err(|error| format!("failed to stage reactor set: {error}"))?;
    let mut programs = BTreeMap::new();
    let key = FixedStr::<64>::try_from_str(TREE_PROGRAMS_KEY)
        .map_err(|error| format!("invalid tree programs key: {error:?}"))?;
    programs.insert(key, programs_blob);
    let release = Release {
        version: ReleaseVersion::new(0, 1, 0),
        source: commit,
        programs,
        screens: BTreeMap::new(),
        reactors: reactors_ref,
    };
    let release_ref = batch.stage(&release).map_err(|error| format!("failed to stage release: {error}"))?;
    batch
        .event(&HeadMoved { symbol: RELEASE_HEAD.symbol(), to: release_ref.erase() }, Cause::Seed)
        .map_err(|error| format!("failed to stage release head: {error}"))?;
    batch
        .event(&HeadMoved { symbol: MAIN_SOURCE.symbol(), to: commit.erase() }, Cause::Seed)
        .map_err(|error| format!("failed to stage main head: {error}"))?;

    let bytes = to_bytes(&batch).map_err(|error| format!("failed to encode genesis batch: {error}"))?;
    let handle = harness.put(bytes).map_err(|error| format!("failed to put genesis batch: {error:?}"))?;
    let asked = harness
        .ask(journal, &Append { expect_head: Seq::ZERO, batch: handle })
        .map_err(|error| format!("failed to append genesis batch: {error:?}"))?;
    settle_director(harness);
    match harness.answer(asked) {
        Ok(Answered::Yes(Appended::Committed { .. } | Appended::HeadMoved { .. })) => Ok(()),
        other => Err(format!("genesis append refused: {other:?}")),
    }
}

fn settle_director(harness: &mut Harness<Headless>) {
    let director = harness.root::<SwarmDirector>();
    waiting::until(BUDGET, || {
        harness.settle_blocking();
        if let Ok(state) = harness.state(director) {
            return state.pending_appends.is_empty()
                && state.append_state == AppendState::Idle
                && state.scan_state == ScanState::Idle
                && state.deferred_effects.is_empty()
                && !state.genesis_loading()
                && state.waiting_acks.is_empty()
                && !matches!(state.startup_phase, StartupPhase::ReadingHead);
        }
        false
    });
}

fn parse_cli_stage(raw: &str) -> Result<WorkspaceStageId, String> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("void") {
        return Ok(WorkspaceStageId::Void);
    }
    if trimmed.eq_ignore_ascii_case("pong") {
        return Ok(WorkspaceStageId::Project(ProjectId::PONG));
    }
    if trimmed.eq_ignore_ascii_case("sandbox") {
        return Ok(WorkspaceStageId::Project(ProjectId::SANDBOX));
    }
    let number = trimmed.parse::<u32>().map_err(|_| {
        format!("invalid --project id `{trimmed}` (expected positive integer, `void`, `pong`, or `sandbox`)")
    })?;
    if number == 0 {
        return Err(String::from("--project id must be greater than 0"));
    }
    Ok(WorkspaceStageId::Project(ProjectId::new(number)))
}
