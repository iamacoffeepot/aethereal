//! Cross-project BLAKE3-pinned Merkle mounts (composing directly with `aethereal_bloomery_tree::Node::Link(BranchLink)`)
//! and federated `ArtifactRequest` inbox routing between isolated Bloomery projects (Bloomery ADR-0006 Phase 4, ADR-0068).

use crate::runtime::swarm::{
    AppendAck, PendingAppend, PendingEvent, SwarmCommandAck, SwarmDirector, SwarmNotification,
    SwarmOutboundArtifactRequest,
};
use aethereal_actor::{Fault, Held, Reply, Turn};
use aethereal_bloomery_journal::{Blob, ErasedRef, Ref, Symbol};
use aethereal_bloomery_stage::{
    StageArtifactRequest, StageArtifactRequestStatus, blueprint_display_label, build_blueprint_graph,
};
use aethereal_bloomery_swarm::{
    NodeId, OracleRef, PinnedMount, PinnedMountKind, SwarmArtifactRequested, SwarmBlueprint, SwarmBoardPosted,
    SwarmRunStarted, short_digest_hex,
};
use aethereal_bloomery_tree::{BranchLink, LinkTarget, Tree, TreeError, TreePath, TreeRead, TreeWrite, put_link};
use aethereal_data::{Digest, Kind, KindId, Plain, Str, text};
use core::fmt::Display;

/// Durable lifecycle state of one federated cross-project [`ArtifactRequest`](FederatedArtifactRecord).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.federated_artifact_status")]
pub enum FederatedArtifactStatus {
    /// Waiting in `target_project`'s durable inbox.
    Pending,
    /// `target_project` launched an isolated fulfillment swarm (`fulfillment_run_id`).
    InProgress {
        /// Isolated swarm run fulfilling this request inside `target_project`.
        fulfillment_run_id: Str,
    },
    /// Fulfilled with an immutable BLAKE3 digest and mounted read-only into the requester's branch.
    Fulfilled {
        /// Content-addressed BLAKE3 digest of the published artifact (`Tree` or `Blob`).
        digest: Digest,
        /// Optional upstream Journal head symbol where the artifact was published.
        source_head: Option<Str>,
    },
    /// Declined by `target_project`'s owner.
    Declined {
        /// Human-readable reason surfaced on the requesting swarm's board.
        reason: Str,
    },
}

/// One federated cross-project artifact request routed between two isolated projects without sharing write trees.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.federated_artifact_record")]
pub struct FederatedArtifactRecord {
    pub request_id: Str,
    pub source_run_id: Str,
    pub source_project: Str,
    pub requesting_node: NodeId,
    pub target_project: Str,
    pub specification: Str,
    pub oracle_constraints: Vec<Str>,
    pub mount_path: Option<Str>,
    pub status: FederatedArtifactStatus,
}

impl FederatedArtifactRecord {
    /// Projects this durable host record into `StageBus`'s [`StageArtifactRequest`] for Desk's inbox and badge UI.
    #[must_use]
    pub fn to_stage_request(&self) -> StageArtifactRequest {
        let (status, fulfillment_run_id, fulfilled_digest, source_head, decline_reason) = match &self.status {
            FederatedArtifactStatus::Pending => (StageArtifactRequestStatus::Pending, None, None, None, None),
            FederatedArtifactStatus::InProgress { fulfillment_run_id } => {
                (StageArtifactRequestStatus::InProgress, Some(fulfillment_run_id.clone()), None, None, None)
            }
            FederatedArtifactStatus::Fulfilled { digest, source_head } => {
                (StageArtifactRequestStatus::Fulfilled, None, Some(*digest), source_head.clone(), None)
            }
            FederatedArtifactStatus::Declined { reason } => {
                (StageArtifactRequestStatus::Declined, None, None, None, Some(reason.clone()))
            }
        };
        StageArtifactRequest {
            request_id: self.request_id.clone(),
            source_run_id: self.source_run_id.clone(),
            source_project: self.source_project.clone(),
            requesting_node: self.requesting_node.clone(),
            target_project: self.target_project.clone(),
            specification: self.specification.clone(),
            oracle_constraints: self.oracle_constraints.clone(),
            mount_path: self.mount_path.clone(),
            status,
            fulfillment_run_id,
            fulfilled_digest,
            source_head,
            decline_reason,
        }
    }
}

/// Record of an immutable read-only [`BranchLink`] pinned for a requesting swarm run.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.swarm_director.pinned_branch_link")]
pub struct PinnedBranchLinkRecord {
    pub run_id: Str,
    pub mount_path: Str,
    pub link: BranchLink,
}

/// Converts a declarative [`PinnedMount`] into an immutable, read-only `#1162` [`BranchLink`] (`follow: false`)
/// citing the exact pinned `Tree` or `Blob` digest through [`ErasedRef::from_parts`].
pub fn pinned_mount_to_branch_link(mount: &PinnedMount) -> Result<(TreePath, BranchLink), Str> {
    mount.validate()?;
    let local_path = TreePath::parse(mount.mount_path.as_str())
        .map_err(|error| text!("invalid mount path `{}`: {error}", mount.mount_path.as_str()))?;
    let head = parse_project_head_symbol(mount.source_project.as_str())?;
    let source_path = match &mount.source_path {
        Some(raw) => Some(
            TreePath::parse(raw.as_str())
                .map_err(|error| text!("invalid upstream source_path `{}`: {error}", raw.as_str()))?,
        ),
        None => None,
    };
    let target = link_target_from_digest(mount.pinned_digest, mount.kind)?;
    let link = BranchLink { target, head, source_path, follow: false };
    Ok((local_path, link))
}

/// Mounts every [`PinnedMount`] as an immutable `Node::Link(BranchLink { follow: false })` inside `base_tree` without
/// mutating any upstream project's tree. Subsequent writes beneath any mounted path fail closed with
/// [`TreeError::ReadOnlyLink`].
pub fn mount_pinned_links_in_tree<S: TreeRead + TreeWrite>(
    store: &mut S,
    base_tree: Ref<Tree>,
    mounts: &[PinnedMount],
) -> Result<Ref<Tree>, Str>
where
    S::Error: Display,
{
    let mut current = base_tree;
    for mount in mounts {
        let (local_path, link) = pinned_mount_to_branch_link(mount)?;
        current = put_link(store, current, &local_path, link).map_err(|error| format_tree_error(&error))?;
    }
    Ok(current)
}

/// Mounts a fulfilled federated artifact as an immutable read-only `Node::Link(BranchLink { follow: false })` inside
/// `base_tree`, preserving `ReadOnlyLink` write-fencing on the mounted subtree or blob.
pub fn mount_fulfilled_artifact_link<S: TreeRead + TreeWrite>(
    store: &mut S,
    base_tree: Ref<Tree>,
    mount_path: &str,
    source_project: &str,
    source_path: Option<&str>,
    fulfilled_digest: Digest,
    kind: PinnedMountKind,
) -> Result<(Ref<Tree>, BranchLink), Str>
where
    S::Error: Display,
{
    let mount = PinnedMount {
        mount_path: Str::copy_str(mount_path),
        source_project: Str::copy_str(source_project),
        source_path: source_path.map(Str::copy_str),
        pinned_digest: fulfilled_digest,
        kind,
    };
    let (local_path, link) = pinned_mount_to_branch_link(&mount)?;
    let next_tree = put_link(store, base_tree, &local_path, link.clone()).map_err(|error| format_tree_error(&error))?;
    Ok((next_tree, link))
}

/// Parses a project id or Journal head symbol into a validated [`Symbol`] (normalizing bare ids such as `"proj-kits"`
/// into `"project/proj-kits"`).
pub fn parse_project_head_symbol(source_project: &str) -> Result<Symbol, Str> {
    let trimmed = source_project.trim();
    if trimmed.is_empty() {
        return Err(Str::from_static("source project head symbol must not be empty"));
    }
    if let Ok(sym) = Symbol::parse(trimmed) {
        return Ok(sym);
    }
    let normalized = text!("project/{trimmed}");
    Symbol::parse(normalized.as_str()).map_err(|error| text!("invalid upstream project symbol `{trimmed}`: {error:?}"))
}

fn link_target_from_digest(digest: Digest, kind: PinnedMountKind) -> Result<LinkTarget, Str> {
    match kind {
        PinnedMountKind::Tree => {
            let erased = ErasedRef::from_parts(Tree::KEY, KindId::of::<Tree>(), digest);
            let tree_ref = erased.typed::<Tree>().ok_or_else(|| Str::from_static("failed to type pinned tree ref"))?;
            Ok(LinkTarget::Tree(tree_ref))
        }
        PinnedMountKind::Blob => {
            let erased = ErasedRef::from_parts(Blob::KEY, KindId::of::<Blob>(), digest);
            let blob_ref = erased.typed::<Blob>().ok_or_else(|| Str::from_static("failed to type pinned blob ref"))?;
            Ok(LinkTarget::Blob(blob_ref))
        }
    }
}

fn format_tree_error<E: Display>(error: &TreeError<E>) -> Str {
    text!("failed to mount read-only pinned BranchLink: {error}")
}

/// Folds a durable [`SwarmArtifactRequested`] journal event into [`SwarmDirector`]'s cross-project inbox table so
/// inbound and outbound request state survives full journal replay deterministically.
pub fn fold_artifact_requested(director: &mut SwarmDirector, event: &SwarmArtifactRequested) {
    let source_project =
        director.runs.get(&event.run_id).map_or_else(|| Str::from_static(""), |state| state.project_id.clone());

    if let Some(digest) = event.fulfilled_digest {
        let mount_path = event
            .mount_path
            .clone()
            .or_else(|| director.federated_requests.get(&event.request_id).and_then(|r| r.mount_path.clone()))
            .unwrap_or_else(|| text!("mounts/{}", event.request_id.as_str()));
        let source_head = event.source_head.clone().unwrap_or_else(|| event.target_project.clone());
        if let Ok((_, link)) =
            pinned_mount_to_branch_link(&PinnedMount::tree(mount_path.clone(), source_head, None, digest))
        {
            director.pinned_branch_links.retain(|item| !(item.run_id == event.run_id && item.mount_path == mount_path));
            director.pinned_branch_links.push(PinnedBranchLinkRecord {
                run_id: event.run_id.clone(),
                mount_path,
                link,
            });
        }
        if let Some(existing) = director.federated_requests.get_mut(&event.request_id) {
            existing.status = FederatedArtifactStatus::Fulfilled { digest, source_head: event.source_head.clone() };
            return;
        }
        director.federated_requests.insert(
            event.request_id.clone(),
            FederatedArtifactRecord {
                request_id: event.request_id.clone(),
                source_run_id: event.run_id.clone(),
                source_project,
                requesting_node: event.requesting_node.clone(),
                target_project: event.target_project.clone(),
                specification: event.specification.clone(),
                oracle_constraints: event.oracle_constraints.clone(),
                mount_path: event.mount_path.clone(),
                status: FederatedArtifactStatus::Fulfilled { digest, source_head: event.source_head.clone() },
            },
        );
        return;
    }

    director.federated_requests.entry(event.request_id.clone()).or_insert_with(|| FederatedArtifactRecord {
        request_id: event.request_id.clone(),
        source_run_id: event.run_id.clone(),
        source_project,
        requesting_node: event.requesting_node.clone(),
        target_project: event.target_project.clone(),
        specification: event.specification.clone(),
        oracle_constraints: event.oracle_constraints.clone(),
        mount_path: event.mount_path.clone(),
        status: FederatedArtifactStatus::Pending,
    });
}

/// Routes an emitted `SwarmEffect::EmitArtifactRequest` from `source_project` into `target_project`'s durable inbox.
#[allow(clippy::too_many_arguments, reason = "explicit typed fields from SwarmEffect::EmitArtifactRequest")]
pub fn route_outbound_request(
    director: &mut SwarmDirector,
    source_run_id: Str,
    source_project: Str,
    requesting_node: NodeId,
    request_id: Str,
    target_project: Str,
    specification: Str,
    oracle_constraints: Vec<Str>,
    mount_path: Option<Str>,
) {
    if !director.outbound_artifact_requests.iter().any(|item| item.request_id == request_id) {
        director.outbound_artifact_requests.push(SwarmOutboundArtifactRequest {
            run_id: source_run_id.clone(),
            source_project: source_project.clone(),
            request_id: request_id.clone(),
            target_project: target_project.clone(),
            specification: specification.clone(),
        });
    }
    director.federated_requests.entry(request_id.clone()).or_insert_with(|| FederatedArtifactRecord {
        request_id,
        source_run_id,
        source_project,
        requesting_node,
        target_project,
        specification,
        oracle_constraints,
        mount_path,
        status: FederatedArtifactStatus::Pending,
    });
}

/// Spawns an isolated fulfillment swarm inside `target_project` for an inbound `Pending` artifact request.
pub fn launch_fulfillment_swarm(
    director: &mut SwarmDirector,
    request_id: &Str,
    blueprint: SwarmBlueprint,
    held: Option<Held<SwarmCommandAck>>,
    turn: &mut Turn<'_, SwarmDirector>,
) -> Result<Option<Reply<SwarmCommandAck>>, Fault> {
    let Some(record) = director.federated_requests.get(request_id).cloned() else {
        if let Some(held) = held {
            turn.answer(
                held,
                &SwarmCommandAck::Refused { reason: text!("unknown artifact request `{}`", request_id.as_str()) },
            )?;
        }
        return Ok(None);
    };
    if !matches!(record.status, FederatedArtifactStatus::Pending) {
        if let Some(held) = held {
            turn.answer(
                held,
                &SwarmCommandAck::Refused {
                    reason: text!("artifact request `{}` is no longer pending", request_id.as_str()),
                },
            )?;
        }
        return Ok(None);
    }

    let fulfillment_run_id = director.alloc_run_id();
    let title = text!("{} · Fulfill {}", blueprint_display_label(blueprint), request_id.as_str());
    director.run_titles.insert(fulfillment_run_id.clone(), title);

    let mut oracles = vec![OracleRef::labeled(text!(
        "Federated request {} from {}",
        request_id.as_str(),
        record.source_project.as_str()
    ))];
    for constraint in &record.oracle_constraints {
        if !constraint.as_str().trim().is_empty() {
            oracles.push(OracleRef::labeled(constraint.clone()));
        }
    }
    let graph = build_blueprint_graph(blueprint, record.specification.clone(), oracles);
    if let Err(error) = graph.validate() {
        if let Some(held) = held {
            turn.answer(held, &SwarmCommandAck::Refused { reason: text!("invalid fulfillment graph: {error}") })?;
        }
        return Ok(None);
    }

    if let Some(entry) = director.federated_requests.get_mut(request_id) {
        entry.status = FederatedArtifactStatus::InProgress { fulfillment_run_id: fulfillment_run_id.clone() };
    }
    director.fulfillment_run_to_request.insert(fulfillment_run_id.clone(), request_id.clone());

    let started = SwarmRunStarted {
        run_id: fulfillment_run_id.clone(),
        project_id: record.target_project,
        goal: record.specification,
        graph,
    };
    let ack = held.map_or(AppendAck::None, |h| AppendAck::Command { held: h, run_id: fulfillment_run_id });
    director.enqueue_append(PendingAppend { events: vec![PendingEvent::RunStarted(Box::new(started))], ack }, turn)?;
    Ok(None)
}

/// Fulfills an inbound `ArtifactRequest` with `digest` (and optional upstream `source_head`), journaling
/// `SwarmArtifactRequested { fulfilled_digest: Some(digest), .. }` so Project A's parked worker unparks and pins
/// the read-only `BranchLink` (`follow: false`).
pub fn fulfill_artifact_request(
    director: &mut SwarmDirector,
    request_id: &Str,
    digest: Digest,
    source_head: Option<Str>,
    held: Option<Held<SwarmCommandAck>>,
    turn: &mut Turn<'_, SwarmDirector>,
) -> Result<(), Fault> {
    let Some(record) = director.federated_requests.get(request_id).cloned() else {
        if let Some(held) = held {
            turn.answer(
                held,
                &SwarmCommandAck::Refused { reason: text!("unknown artifact request `{}`", request_id.as_str()) },
            )?;
        }
        return Ok(());
    };
    if matches!(record.status, FederatedArtifactStatus::Fulfilled { .. }) {
        if let Some(held) = held {
            turn.answer(held, &SwarmCommandAck::Accepted { run_id: record.source_run_id })?;
        }
        return Ok(());
    }

    let resolved_head = source_head.or_else(|| Some(record.target_project.clone()));
    if let Some(entry) = director.federated_requests.get_mut(request_id) {
        entry.status = FederatedArtifactStatus::Fulfilled { digest, source_head: resolved_head.clone() };
    }

    let mount_path = record.mount_path.clone().unwrap_or_else(|| text!("mounts/{}", record.request_id.as_str()));
    let short = short_digest_hex(digest);
    let seq = director.alloc_board_seq(&record.source_run_id);
    let board_post = SwarmBoardPosted {
        run_id: record.source_run_id.clone(),
        seq,
        author: Str::from_static("director"),
        kind: Str::from_static("artifact"),
        body: text!(
            "Federated artifact {} fulfilled by {} (pinned {} at {} read-only)",
            record.request_id.as_str(),
            record.target_project.as_str(),
            short.as_str(),
            mount_path.as_str()
        ),
        artifact_digests: Vec::new(),
    };
    let fulfilled_event = SwarmArtifactRequested {
        run_id: record.source_run_id.clone(),
        request_id: record.request_id,
        requesting_node: record.requesting_node,
        target_project: record.target_project,
        specification: record.specification,
        fulfilled_digest: Some(digest),
        oracle_constraints: record.oracle_constraints,
        mount_path: Some(mount_path),
        source_head: resolved_head,
    };
    let ack = held.map_or(AppendAck::None, |h| AppendAck::Command { held: h, run_id: record.source_run_id });
    director.enqueue_append(
        PendingAppend {
            events: vec![PendingEvent::BoardPosted(board_post), PendingEvent::ArtifactRequested(fulfilled_event)],
            ack,
        },
        turn,
    )
}

/// Declines an inbound `ArtifactRequest` with `reason`, posting a durable notice onto the requesting swarm's board.
pub fn decline_artifact_request(
    director: &mut SwarmDirector,
    request_id: &Str,
    reason: Str,
    held: Option<Held<SwarmCommandAck>>,
    turn: &mut Turn<'_, SwarmDirector>,
) -> Result<(), Fault> {
    let Some(record) = director.federated_requests.get(request_id).cloned() else {
        if let Some(held) = held {
            turn.answer(
                held,
                &SwarmCommandAck::Refused { reason: text!("unknown artifact request `{}`", request_id.as_str()) },
            )?;
        }
        return Ok(());
    };
    let resolved_reason = if reason.as_str().trim().is_empty() {
        Str::from_static("Declined by target project owner")
    } else {
        reason
    };
    if let Some(entry) = director.federated_requests.get_mut(request_id) {
        entry.status = FederatedArtifactStatus::Declined { reason: resolved_reason.clone() };
    }
    director.notifications.push(SwarmNotification {
        run_id: record.source_run_id.clone(),
        project_id: record.source_project,
        title: text!("Artifact request {} declined", record.request_id.as_str()),
        detail: resolved_reason.clone(),
    });
    let seq = director.alloc_board_seq(&record.source_run_id);
    let board_post = SwarmBoardPosted {
        run_id: record.source_run_id.clone(),
        seq,
        author: Str::from_static("director"),
        kind: Str::from_static("artifact"),
        body: text!(
            "Federated artifact {} declined by {}: {}",
            record.request_id.as_str(),
            record.target_project.as_str(),
            resolved_reason.as_str()
        ),
        artifact_digests: Vec::new(),
    };
    let ack = held.map_or(AppendAck::None, |h| AppendAck::Command { held: h, run_id: record.source_run_id });
    director.enqueue_append(PendingAppend { events: vec![PendingEvent::BoardPosted(board_post)], ack }, turn)
}

/// Automatically fulfills a linked federated `ArtifactRequest` when its isolated fulfillment swarm completes cleanly.
pub fn maybe_auto_fulfill_completed_run(
    director: &mut SwarmDirector,
    completed_run_id: &Str,
    summary: &Str,
    turn: &mut Turn<'_, SwarmDirector>,
) -> Result<(), Fault> {
    let Some(request_id) = director.fulfillment_run_to_request.remove(completed_run_id) else {
        return Ok(());
    };
    let Some(record) = director.federated_requests.get(&request_id) else {
        return Ok(());
    };
    if !matches!(record.status, FederatedArtifactStatus::InProgress { .. }) {
        return Ok(());
    }
    let (digest, source_head) = director.runs.get(completed_run_id).map_or_else(
        || (Digest::of(summary.as_bytes()), Some(record.target_project.clone())),
        |state| {
            let emitted_digest = state
                .visual_rounds
                .last()
                .and_then(|round| round.artifact_digests.first().copied())
                .or_else(|| {
                    state.stage_receipts.values().rev().find_map(|receipt| receipt.artifact_digests.first().copied())
                })
                .unwrap_or_else(|| Digest::of(summary.as_bytes()));
            let branch_head = state
                .stage_receipts
                .values()
                .rev()
                .find_map(|receipt| receipt.branch.clone())
                .or_else(|| Some(state.project_id.clone()));
            (emitted_digest, branch_head)
        },
    );
    fulfill_artifact_request(director, &request_id, digest, source_head, None, turn)
}
