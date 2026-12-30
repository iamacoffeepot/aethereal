//! Compound single-call deploy program (`deploy_crate`, ADR-0071): composes `commit_workspace`, `plan_crate_graph`,
//! `request_build`, `wait_for_build`, `publish_build`, and (optionally) `list_screens` + `pin_screen` inside one
//! program run so an agent compiles, publishes, and pins a guest crate in a single tool call instead of six sequential
//! round trips.

use crate::branch::{CommitWorkspace, WorkspaceCommitted};
use crate::build::{BuildPublished, DeployTarget, PlanCrateGraph, PublishBuild, RequestBuild, WaitForBuild};
use aethereal_bloomery_build::BuildStatus;
use aethereal_bloomery_effects::tools::{CallToolEnv as _, CallToolRequest};
use aethereal_bloomery_journal::{Ref, Seq};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Sampled};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_data::{KindName, Plain, Str, text};
use aethereal_ui::{ListScreens, PinLayer, PinName, PinScreen, PinnedScreen};
use alloc::format;
use alloc::string::String;
use alloc::vec;

/// Optional board pin to place once a deployed crate's module is published.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.deploy_pin")]
pub struct DeployPin {
    /// The screen's unique name on the board (for example `calculator`, `pong`, `notes`).
    pub name: PinName,
    /// Optional actor kind name to spawn; when omitted and the published module exports exactly one actor kind, that
    /// kind is pinned automatically.
    pub kind: Option<KindName>,
    /// Draw-order layer (`back`, `board`, or `top`; defaults to `board`).
    pub layer: Option<PinLayer>,
    /// Position within `layer` (`0` is bottom; appended to the top of the layer when omitted).
    pub at: Option<u32>,
}

/// Input of `deploy_crate`: commit the workspace onto `branch`, plan `crate_dir`, build it via Sabi, wait for the
/// build to settle, publish the linked module live, and optionally pin a screen on the board.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.deploy_crate")]
pub struct DeployCrate {
    /// The workspace tree to commit and build (bound automatically to the session's workspace slot).
    pub tree: Ref<Tree>,
    /// Feature branch to commit onto (`branch/<name>`, never `engine/main`).
    pub branch: Str,
    /// Crate directory in the tree holding its `Cargo.toml` (for example
    /// `crates/aethereal-chassis-bloomery/guests/my_screen`).
    pub crate_dir: Str,
    /// Optional commit message when the workspace differs from `branch` (defaults to `deploy <crate_dir>`).
    pub message: Option<Str>,
    /// Whether `engine/main` moves to the commit alongside `engine/deployed` (defaults to `false`).
    pub promote: Option<bool>,
    /// Optional board pin to place after publishing. If a screen with the same `name` and `kind` is already pinned on
    /// the board, its live actor upgraded in place during publish and `pin_screen` is skipped.
    pub pin: Option<DeployPin>,
    /// Maximum milliseconds to wait for Sabi (`1..=240_000`; defaults to `120_000`).
    pub timeout_millis: Option<u32>,
}

/// Outcome of `deploy_crate`: published live (and optionally pinned), failed during Sabi compilation with full
/// diagnostics, or still running when `timeout_millis` elapsed.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_tools.crate_deployed")]
pub enum CrateDeployed {
    /// The crate committed, built, published live, and (when `pin` was set) is pinned on the board.
    Published {
        commit: Ref<Commit>,
        tree: Ref<Tree>,
        changed: bool,
        build: Seq,
        cached_steps: u32,
        ran_steps: u32,
        diagnostics: Str,
        published: BuildPublished,
        pinned: Option<PinnedScreen>,
    },
    /// Sabi compilation failed; nothing was published. Fix the crate and call `deploy_crate` again.
    BuildFailed {
        commit: Ref<Commit>,
        tree: Ref<Tree>,
        changed: bool,
        build: Seq,
        failed_crate: Str,
        detail: Str,
        diagnostics: Str,
    },
    /// The build did not finish within `timeout_millis`; call `wait_for_build` with `build` to continue waiting.
    TimedOut { commit: Ref<Commit>, tree: Ref<Tree>, changed: bool, build: Seq },
}

/// `deploy_crate`, offered to an agent as a compound program composing commit, plan, build, wait, publish, and optional
/// board pinning in one tool call.
#[derive(Debug, Clone, Copy, Default)]
pub struct DeployCrateProgram;

impl Program for DeployCrateProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.build.deploy_crate");
    const DOC: &'static str = "Commits the workspace onto `branch`, plans `crate_dir` as a guest crate graph, builds                                it through Sabi, waits for the build to settle, publishes the linked module live                                (moving `engine/deployed`, and `engine/main` when `promote` is true), and optionally                                pins a screen on the board when `pin` is set — all in one call. If `pin.kind` is                                omitted and the module exports a single actor kind, that kind is pinned automatically;                                if a screen with the same `pin.name` and kind is already pinned, its live actor                                upgraded in place during publish and `pin_screen` is skipped. When Sabi compilation                                fails, nothing is published and `BuildFailed` returns the exact `failed_crate`,                                `detail`, and compiler `diagnostics` so you can fix the code and call `deploy_crate`                                again.";

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = DeployCrate;
    type Result = CrateDeployed;

    async fn run(&self, input: &DeployCrate, env: &mut Env<Self::Mode>) -> Result<CrateDeployed, FaultError> {
        let message = input
            .message
            .clone()
            .filter(|message| !message.is_empty())
            .unwrap_or_else(|| text!("deploy {}", input.crate_dir));
        let committed: WorkspaceCommitted = env
            .call_typed(&CommitWorkspace {
                branch: input.branch.clone(),
                tree: input.tree,
                message,
                owned_branch: None,
            })
            .await?;
        let graph =
            env.call_typed(&PlanCrateGraph { tree: committed.tree, crate_dir: input.crate_dir.clone() }).await?;
        let queued = env.call_typed(&RequestBuild { tree: committed.tree, graph }).await?;
        let snapshot =
            env.call_typed(&WaitForBuild { build: queued.build, timeout_millis: input.timeout_millis }).await?;

        let status = snapshot
            .ended
            .into_iter()
            .chain(snapshot.active)
            .chain(snapshot.queued)
            .find(|entry| entry.build == queued.build)
            .map(|entry| entry.record.status);

        let (cached_steps, ran_steps, diagnostics) = match status {
            Some(BuildStatus::Completed { cached_steps, ran_steps, diagnostics, .. }) => {
                (cached_steps, ran_steps, cap_diagnostics(diagnostics))
            }
            Some(BuildStatus::Failed { failed_crate, detail, diagnostics }) => {
                return Ok(CrateDeployed::BuildFailed {
                    commit: committed.commit,
                    tree: committed.tree,
                    changed: committed.changed,
                    build: queued.build,
                    failed_crate,
                    detail,
                    diagnostics: cap_diagnostics(diagnostics),
                });
            }
            Some(BuildStatus::Running) | None => {
                return Ok(CrateDeployed::TimedOut {
                    commit: committed.commit,
                    tree: committed.tree,
                    changed: committed.changed,
                    build: queued.build,
                });
            }
        };

        let published = env
            .call_typed(&PublishBuild {
                target: DeployTarget::Commit(committed.commit),
                builds: vec![queued.build],
                promote: input.promote.unwrap_or(false),
            })
            .await?;

        let pinned = if let Some(pin) = &input.pin {
            let kind = resolve_pin_kind(pin, &published.kinds)?;
            let listed = env.call_typed(&ListScreens).await?;
            if let Some(existing) =
                listed.screens.into_iter().find(|screen| screen.name == pin.name && screen.kind == kind)
            {
                Some(existing)
            } else {
                Some(env.call_typed(&PinScreen { name: pin.name.clone(), kind, layer: pin.layer, at: pin.at }).await?)
            }
        } else {
            None
        };

        Ok(CrateDeployed::Published {
            commit: committed.commit,
            tree: committed.tree,
            changed: committed.changed,
            build: queued.build,
            cached_steps,
            ran_steps,
            diagnostics,
            published,
            pinned,
        })
    }
}

/// Resolves the actor kind to pin: `pin.kind` when supplied, or the single kind exported by the published module.
fn resolve_pin_kind(pin: &DeployPin, kinds: &[KindName]) -> Result<KindName, FaultError> {
    if let Some(kind) = &pin.kind {
        return Ok(kind.clone());
    }
    if let [only] = kinds {
        return Ok(only.clone());
    }
    Err(FaultError::new(text!(
        "pin.kind is required because the published module exports {} actor kinds: {:?}",
        kinds.len(),
        kinds
    )))
}

/// Keeps compiler diagnostics inline within `agy`'s output budget (~7 KiB) while preserving the leading errors.
const MAX_DIAGNOSTICS_BYTES: usize = 7 * 1024;

pub fn cap_diagnostics(diagnostics: Str) -> Str {
    let raw = diagnostics.as_str();
    if raw.len() <= MAX_DIAGNOSTICS_BYTES {
        return diagnostics;
    }
    let mut cut = MAX_DIAGNOSTICS_BYTES;
    while cut > 0 && !raw.is_char_boundary(cut) {
        cut -= 1;
    }
    if let Some(nl) = raw[..cut].rfind('\n') {
        cut = nl;
    }
    let omitted = raw.len().saturating_sub(cut);
    let mut out = String::with_capacity(cut + 64);
    out.push_str(&raw[..cut]);
    out.push_str(&format!("\n... ({omitted} bytes of diagnostics omitted; inspect build_status for full output)"));
    Str::from_owned(out)
}
